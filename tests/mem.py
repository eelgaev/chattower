"""Load test behind `make mem`: full app, HTTPS to a fake LLM and fake tools, under its memory limit.

Fails if the process ever goes more than 10% above that limit (8 MB unless told otherwise; this
counts everything, program code included), if it dies, which Linux makes sure of when it can't do with the limit itself, or if a single chat is lost or wrong.
"""
import argparse, asyncio, base64, hashlib, json, os, random, re, shutil, ssl, subprocess, sys, tempfile, time
import resource
from urllib.parse import quote

if not sys.platform.startswith("linux"): sys.exit("make mem measures with /proc and cgroups, so it needs Linux")

options = argparse.ArgumentParser()
options.add_argument("bin")
options.add_argument("--people", type=int, default=1000)
options.add_argument("--memory", help="passed on to the app; without it, this tests the default of 8 MB")
options.add_argument("--database", help="passed on to the app: a file with the address of a MySQL database")
options.add_argument("--no-kernel-limit", action="store_true", help="only the app itself limits its memory, as when people simply start it. Linux then delivers everything faster, and more arrives at once")
options.add_argument("--cpus", type=int, help="let the app use only this many processor cores, like a small computer")
options = options.parse_args()
BIN, PEOPLE, LIMIT = os.path.abspath(options.bin), options.people, options.memory or "8M"
LIMIT_KB = float("inf") if LIMIT == "unlimited" else int(LIMIT.rstrip("M")) * 1024
problems = []


def check(ok, text):
    print(("ok    " if ok else "FAIL  ") + text, flush=True)
    if not ok: problems.append(text)


def free_port():
    import socket
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0)); return s.getsockname()[1]


sha = lambda b: hashlib.sha256(b).hexdigest()[:16]
short = lambda t: sha(t.encode()) if len(t) > 1000 else t

def seen(part):
    """What the fake LLM found in one part of a message."""
    if part["type"] == "text": return short(part["text"])
    if part["type"] in ("image_url", "video_url"): kind, data = part[part["type"]]["url"].removeprefix("data:").split(";base64,")
    elif part["type"] == "input_audio": kind, data = part["input_audio"]["format"], part["input_audio"]["data"]
    elif part["type"] in ("image", "document"): kind, data = part["source"]["media_type"], part["source"]["data"]
    else: return part["type"]
    return f"{kind} {sha(base64.b64decode(data, validate=True))}"


# What a text means for the fake embedding model: pets, or one of many other things.
VECTORS = [json.dumps([random.Random(i * 5000 + j).uniform(-.1, .1) for j in range(1024)]).encode() for i in range(40)]
def vector(text): return VECTORS[0 if re.search("cats|feline", text) else 1 + len(text) % 39]


# The fake LLM repeats the last message back, word by word. To "use tools" it calls some first.
async def llm(r, w):
    try:
        head = (await r.readuntil(b"\r\n\r\n")).decode()
        if head.split()[1].startswith(("/new", "/old", "/heavy", "/search")): return await tools(head, r, w)
        if head.split()[1].startswith("/studio"): return await studio(head, r, w)
        if head.split()[1].startswith("/ears/"): return await listen(head, r, w)
        if head.split()[1].startswith("/idp"): return await identity(head, r, w)
        if " /cal" in head.split("\r\n")[0]: return await dates(head, r, w)
        if head.split()[1] == "/hook":
            n = int(next(l for l in head.lower().split("\r\n") if l.startswith("content-length:")).split(":")[1])
            HOOKED.append(json.loads(await r.readexactly(n)))
            w.write(b"HTTP/1.1 204 No Content\r\n\r\n"); await w.drain(); return
        stubborn, head = "/notools/" in head, head.replace("/notools/", "/")
        if head.startswith("GET /v1/models"):
            b = b'{"data":[{"id":"some/random-name"}]}'
            w.write(b"HTTP/1.1 200 OK\r\ncontent-length: %d\r\n\r\n%s" % (len(b), b)); await w.drain(); return
        if not head.startswith("POST /v1/"): w.write(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n"); await w.drain(); return
        n = int(next(l for l in head.lower().split("\r\n") if l.startswith("content-length:")).split(":")[1])
        q = json.loads(await r.readexactly(n))
        if head.startswith("POST /v1/embeddings "):
            good = q["model"] == "some/random-name" and not any("picky" in t and len(t) > 600 for t in q["input"])
            b = b'{"data":[' + b",".join(b'{"object":"embedding","index":%d,"embedding":%s}' % (i, vector(t)) for i, t in enumerate(q["input"])) + b'],"usage":{"total_tokens":1}}' if good else b'{"error":"too long"}'
            w.write(b"HTTP/1.1 %s\r\ncontent-length: %d\r\n\r\n%s" % (b"200 OK" if good else b"400 Bad Request", len(b), b)); await w.drain(); return
        assert q["model"] == "some/random-name" and q["stream"] is True
        if head.startswith("POST /v1/messages "):  # the same thing in Anthropic's format
            assert "x-api-key: secret" in head and q["max_tokens"] > 0 and all(isinstance(m["content"], list) for m in q["messages"])
            uses = [b for m in q["messages"] for b in m["content"] if b["type"] == "tool_use"]
            assert all(isinstance(b["input"], dict) and re.fullmatch(r"[\w-]+", b["id"] + b["name"]) for b in uses) and len({b["id"] for b in uses}) == len(uses)
            assert sorted(b["id"] for b in uses) == sorted(b["tool_use_id"] for m in q["messages"] for b in m["content"] if b["type"] == "tool_result")
            text = " | ".join(seen(b) for m in q["messages"] for b in m["content"] if b["type"] in ("text", "image", "document"))
            ev = [{"type": "message_start", "message": {"usage": {"input_tokens": 3, "output_tokens": 1}}}, {"type": "content_block_delta", "delta": {"type": "thinking_delta", "thinking": "hm"}},
                  {"type": "content_block_delta", "delta": {"type": "signature_delta", "signature": "S" * 20000}}, {"type": "content_block_delta", "delta": {"type": "text_delta", "text": text}},
                  {"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 4}}, {"type": "message_stop"}]
            w.write(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n" + b"".join(f"event: x\ndata: {json.dumps(e)}\n\n".encode() for e in ev)); await w.drain(); return
        if stubborn and "tools" in q:
            b = b'{"error":{"message":"\\"auto\\" tool choice requires --enable-auto-tool-choice"}}'
            w.write(b"HTTP/1.1 400 Bad Request\r\ncontent-length: %d\r\n\r\n%s" % (len(b), b)); await w.drain(); return
        if stubborn and '"input_audio"' in json.dumps(q["messages"][-1]["content"])[:100]:
            b = b'{"error":{"message":"At most 0 audio(s) may be provided in one prompt."}}'
            w.write(b"HTTP/1.1 400 Bad Request\r\ncontent-length: %d\r\n\r\n%s" % (len(b), b)); await w.drain(); return
        if stubborn and "reasoning_effort" in q:
            b = b'{"error":{"message":"Unsupported parameter: reasoning_effort"}}'
            w.write(b"HTTP/1.1 400 Bad Request\r\ncontent-length: %d\r\n\r\n%s" % (len(b), b)); await w.drain(); return
        asked = max(i for i, m in enumerate(q["messages"]) if m["role"] == "user")
        if q["messages"][asked]["content"] in ("ask me", "echo it", "find tools"):
            w.write(b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-type: text/event-stream\r\n\r\n")
            for d in ask_more(q, asked): w.write(b"data: " + json.dumps({"choices": [{"delta": d}]}).encode() + b"\n\n"); await w.drain()
            w.write(b'data: {"choices":[{"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n'); await w.drain(); return
        if q["messages"][asked]["content"] in ("use tools", "be slow", "read the files", "look into the base"):
            w.write(b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-type: text/event-stream\r\n\r\n")
            for d in {"read the files": read_files, "look into the base": use_base}.get(q["messages"][asked]["content"], use_tools)(q, asked): w.write(b"data: " + json.dumps({"choices": [{"delta": d}]}).encode() + b"\n\n"); await w.drain()
            w.write(b'data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":10,"completion_tokens":5}}\n\ndata: [DONE]\n\n'); await w.drain(); return
        if re.fullmatch(r"(mine|look up) \d+", str(q["messages"][asked]["content"])):
            w.write(b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-type: text/event-stream\r\n\r\n")
            for d in use_own(q, asked): w.write(b"data: " + json.dumps({"choices": [{"delta": d}]}).encode() + b"\n\n"); await w.drain(); await asyncio.sleep(.02)
            w.write(b"data: [DONE]\n\n"); await w.drain(); return
        if re.fullmatch(r"(paint|change) \d+( \d+)?", str(q["messages"][asked]["content"])):
            what, n, *number = q["messages"][asked]["content"].split()
            got = [m["content"] for m in q["messages"][asked + 1:] if m["role"] == "tool"]
            args = {"title": f"Picture {n}", "prompt": f"{what} {n}"} | ({"images": [int(number[0])]} if number else {})
            d = {"content": got[0]} if got else {"tool_calls": [{"index": 0, "id": f"paint_{n}", "function": {"name": "edit_image" if number else "make_video" if int(n) % 10 == 5 else "make_image", "arguments": json.dumps(args)}}]}
            b = b"data: " + json.dumps({"choices": [{"delta": d}]}).encode() + b"\n\ndata: [DONE]\n\n"
            w.write(b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-type: text/event-stream\r\n\r\n" + b); await w.drain(); return
        text = q["messages"][-1]["content"]
        if isinstance(text, list): text = "saw " + " | ".join(map(seen, text))
        if "reasoning_effort" in q: text += " " + q["reasoning_effort"]
        words = [text] if text.startswith("saw ") else ["x" * 6000] * int(text[5:]) if text.startswith("long ") else [f"{text}:{i} " for i in range(100)]
        w.write(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n")
        for t in [*words, None]:
            b = b"data: [DONE]\n\n" if t is None else b"data: " + json.dumps({"choices": [{"delta": {"content": t}}]}).encode() + b"\n\n"
            w.write(b"%x\r\n%s\r\n" % (len(b), b)); await w.drain(); await asyncio.sleep(.01)
        w.write(b"0\r\n\r\n"); await w.drain()
    except (ConnectionError, asyncio.IncompleteReadError, ssl.SSLError): pass
    finally: w.close()


jobs, full = {}, set()

def made(kind, prompt):
    """A picture of 1 MB or a video of 6 MB."""
    n = int(prompt.split()[1])
    return random.Random(prompt).randbytes((6 << 20 if kind == "vid_gen" else 1 << 20) + n)

async def studio(head, r, w):
    """The fake stable-diffusion.cpp server. Each job gets further whenever somebody asks about it."""
    path = head.split()[1].removeprefix("/studio/sdcpp/v1/")
    assert "authorization: Bearer secret" in head
    n = next((int(l.split(":")[1]) for l in head.lower().split("\r\n") if l.startswith("content-length:")), 0)
    status, o, cut = 200, {}, False
    if path == "capabilities":
        o = {"defaults_by_mode": {m: {"width": 512, "height": 512} for m in ("img_gen", "vid_gen")}, "features_by_mode": {"img_gen": {"init_image": True, "ref_images": True}, "vid_gen": {"init_image": True}}, "limits": {"min_width": 64, "max_width": 4096},
             "output_formats_by_mode": {"img_gen": ["png"], "vid_gen": ["webm"]}, "supported_modes": ["img_gen", "vid_gen"]}
    elif path in ("img_gen", "vid_gen"):
        q = json.loads(await r.readexactly(n)); prompt = q["prompt"]
        if int(prompt.split()[1]) % 7 == 3 and prompt not in full: full.add(prompt); status, o = 429, {"error": "job queue is full"}
        else:
            # The picture to change has to be exactly what was made before.
            good = [sha(base64.b64decode(x, validate=True)) for x in q.get("ref_images", [])] == ([sha(made("img_gen", prompt.replace("change", "paint")))] if prompt.startswith("change") else [])
            i = f"job-{len(jobs)}"; jobs[i] = {"kind": path, "prompt": prompt, "asked": 0, "good": good}; status, o = 202, {"id": i, "status": "queued"}
    else:
        j = jobs[path.split("/")[1]]; j["asked"] += 1
        o = {"error": None, "kind": j["kind"], "progress": {"completed": 5, "stage": "sampling", "total": 20}, "queue_position": 0, "result": None, "status": "generating"}
        if j["asked"] == 1: o |= {"queue_position": 3, "status": "queued"}
        elif not j["good"]: o |= {"error": {"code": "x", "message": "this is another picture"}, "status": "failed"}
        elif j["asked"] > 2:
            data = base64.b64encode(made(j["kind"], j["prompt"])).decode()
            o |= {"result": {"b64_json": data, "mime_type": "video/webm", "output_format": "webm"} if j["kind"] == "vid_gen" else {"images": [{"b64_json": data, "index": 0}], "output_format": "png"}, "status": "completed"}
            cut = int(j["prompt"].split()[1]) % 11 == 2 and j["asked"] == 3
    b = json.dumps(o, sort_keys=True).encode()
    w.write(b"HTTP/1.1 %d x\r\ncontent-length: %d\r\n\r\n" % (status, len(b)) + (b[:len(b) // 2] if cut else b)); await w.drain()


heard = {}

HOOKED = []

def url64(b): return base64.urlsafe_b64encode(b).decode().rstrip("=")

async def identity(head, r, w):
    """A service to sign in with. Its codes contain what the test wants it to say."""
    path, host = head.split()[1], next(l for l in head.lower().split("\r\n") if l.startswith("host:"))[5:].strip()
    me = f"https://{host}/idp"
    if path == "/idp/.well-known/openid-configuration": out = {"issuer": me, "authorization_endpoint": me + "/begin", "token_endpoint": me + "/token", "userinfo_endpoint": me + "/about", "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic"], "more": ["x" * 3000] * 10}
    elif path == "/idp/token":
        n = int(next(l for l in head.lower().split("\r\n") if l.startswith("content-length:")).split(":")[1])
        q = dict(x.split("=", 1) for x in (await r.readexactly(n)).decode().split("&"))
        code = json.loads(base64.urlsafe_b64decode(q["code"] + "=" * (-len(q["code"]) % 4)))
        good = url64(hashlib.sha256(q["code_verifier"].encode()).digest()) == code["challenge"] and "Basic " + base64.b64encode(b"chat%2Btower:s%2Fecret").decode() in head
        claims = {"iss": me, "aud": "chat+tower", "exp": time.time() + 60, "nonce": code["nonce"], "sub": code["sub"], "groups": ["g" * 50] * 200}
        out = {"access_token": code["sub"], "id_token": f"e30.{url64(json.dumps(claims).encode())}.sig"} if good else {"error": "invalid_grant"}
    else:
        sub = next(l for l in head.split("\r\n") if l.lower().startswith("authorization: bearer ")).split()[-1]
        out = {"sub": sub, "email": f"{sub}@one.example", "email_verified": True}
    b = json.dumps(out).encode()
    w.write(b"HTTP/1.1 200 OK\r\ncontent-length: %d\r\n\r\n" % len(b) + b); await w.drain()

MEETINGS = 1500

async def dates(head, r, w):
    """A calendar server. Everybody has one calendar there with many events, and what the test puts into it."""
    method, path = head.split()[:2]
    lower = head.lower().split("\r\n")
    n = next((int(l.split(":")[1]) for l in lower if l.startswith("content-length:")), 0)
    body = (await r.readexactly(n)).decode()
    who = base64.b64decode(next(l for l in head.split("\r\n") if l.lower().startswith("authorization: basic ")).split()[-1]).decode().split(":")[0]
    mine = PUT.setdefault(who, {})
    status, extra, parts = "207 x", "", []
    one = lambda href, props: f"<d:response><d:href>{href}</d:href><d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    if method == "PUT": mine[path.rsplit("/", 1)[1]] = body; status, extra = "201 x", f'etag: "{len(mine)}-mine"\r\n'
    elif method == "DELETE": del mine[path.rsplit("/", 1)[1]]; status = "204 x"
    elif "calendar-multiget" in body:
        for href in re.findall(r"href>([^<]+)</", body):
            name = href.rsplit("/", 1)[1]
            i = int(name[1:-4]) if name[0] == "e" and name[1:-4].isdigit() else 0
            text = mine.get(name) or f"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{name}\r\nDTSTART:2030{1 + i % 12:02}{1 + i % 28:02}T{i % 24:02}0000Z\r\nDURATION:PT1H\r\nSUMMARY:{who} meets {i}\r\nDESCRIPTION:{'words ' * 100}\r\n{'RRULE:FREQ=WEEKLY;COUNT=20' + chr(13) + chr(10) if i % 50 == 0 else ''}END:VEVENT\r\nEND:VCALENDAR\r\n"
            parts.append(one(href, f'<d:getetag>"{name}"</d:getetag><c:calendar-data>{text}</c:calendar-data>'))
    elif "calendar-query" in body: parts = [one(f"/cal/all/e{i}.ics", f'<d:getetag>"e{i}.ics"</d:getetag>') for i in range(MEETINGS)] + [one(f"/cal/all/{k}", '<d:getetag>"1-mine"</d:getetag>') for k in mine]
    else: parts = [one("/cal/", "<d:current-user-principal><d:href>/cal/</d:href></d:current-user-principal><c:calendar-home-set><d:href>/cal/</d:href></c:calendar-home-set>"),
        one("/cal/all/", f"<d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>All of {who}</d:displayname><s:getctag>{len(mine)}</s:getctag>")]
    b = ('<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:s="http://calendarserver.org/ns/">' + "".join(parts) + "</d:multistatus>").encode() if parts else b""
    w.write(f"HTTP/1.1 {status}\r\n{extra}content-length: {len(b)}\r\n\r\n".encode() + b); await w.drain()

PUT = {}

async def listen(head, r, w):
    """The fake speech server. It says which recording it got, after a while."""
    assert "authorization: Bearer secret" in head
    n = int(next(l for l in head.lower().split("\r\n") if l.startswith("content-length:")).split(":")[1])
    body, mark = await r.readexactly(n), re.search(r"content-type: multipart/form-data; boundary=(\S+)", head).group(1).encode()
    first, sound = body.split(b"\r\ncontent-type: audio/wav\r\n\r\n", 1)
    assert b'name="model"\r\n\r\nsome model\r\n' in first and sound.endswith(b"\r\n--" + mark + b"--\r\n")
    sound = sound[:-len(mark) - 8]; number = int.from_bytes(sound[44:48], "little")
    heard[number] = heard.get(number, 0) + 1
    await asyncio.sleep(random.uniform(.2, 1))
    b = json.dumps({"text": f" heard {number}\n {sha(sound)}", "words": [{"text": "x", "start": i} for i in range(5000)]}).encode()
    w.write(b"HTTP/1.1 200 x\r\ncontent-length: %d\r\n\r\n" % len(b) + b); await w.drain()


ECHO = "שלום " * 1800  # 45 KB in the arguments, where json.dumps writes \u05e9
BIG = "0123456789" * 6000

def same(a, b):
    at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    return a == b or f"differs at {at}: {a[max(0, at - 9):at + 70]!r} ({len(a)}) instead of {b[max(0, at - 9):at + 9]!r} ({len(b)})"

def use_tools(q, asked):
    """What the LLM writes next, depending on the results it has so far."""
    names = [t["function"]["name"] for t in q["tools"]]
    assert {"web_search", "my_files__echo", "old__big"} <= set(names) and len(set(names)) == len(names), names
    assert all(t["function"]["parameters"]["type"] == "object" and "properties" in t["function"]["parameters"] for t in q["tools"])
    news = q["messages"][asked + 1:]
    calls = [c for m in news for c in m.get("tool_calls") or []]
    results = {m["tool_call_id"]: m["content"] for m in news if m["role"] == "tool"}
    assert len(results) == len(calls) and all(isinstance(json.loads(c["function"]["arguments"]), dict) for c in calls)
    # Like many servers, this one uses the same ids again and again.
    call = lambda i, name, args: [{"tool_calls": [{"index": i, "id": f"call_{i}_{len(calls)}", "function": {"name": name, "arguments": ""}}]}, *({"tool_calls": [{"index": i, "function": {"arguments": args[n:n + 3000]}}]} for n in range(0, len(args), 3000))]
    if q["messages"][asked]["content"] == "be slow": return call(0, "my_files__slow", "{}")
    if not calls: return [{"reasoning_content": "hm"}, {"content": "Let me look."}, *call(0, "web_search", '{"query": "rust שלום"}'), *call(1, "my_files__echo", json.dumps({"text": ECHO}))]
    if len(calls) == 2: return [*call(0, "old__big", ""), *call(1, "no_such_tool", "{}"), *call(2, "my_files__echo", '{"text": "a'), *call(3, "my_files__fail", "{}")]
    found, echo, big, none, bad, fail = results.values()
    assert "Today is 20" in q["messages"][0]["content"] and "https://example.com/3" in found, found[:200]
    return [{"content": f"As found {re.findall(r'^\[\d+\]', found, re.M)[2]}. {same(echo, ECHO)} {BIG[:30000] == big[:30000] and 'left out' in big} {none} {bad[:13]} {fail}"}]


def ask_more(q, asked):
    """Questions for the user, a tool that the user may allow for good, and a tool that has to be found first."""
    names, what = [t["function"]["name"] for t in q.get("tools", [])], q["messages"][asked]["content"]
    got = [m["content"] for m in q["messages"][asked + 1:] if m["role"] == "tool"]
    call = lambda name, **args: [{"tool_calls": [{"index": 0, "id": f"call_{len(got)}", "function": {"name": name, "arguments": json.dumps(args)}}]}]
    if what == "ask me":
        assert "ask_user" in names, names
        if got: return [{"content": got[0]}]
        return call("ask_user", questions=[{"question": "Which color?", "header": "Color", "options": [{"label": "Red"}, {"label": "Blue", "description": "Like the sea"}]},
                                           {"question": "Which sizes?", "options": [{"label": "S"}, {"label": "M"}], "multiple": True}])
    if what == "echo it": return [{"content": got[0]}] if got else call("my_files__echo", text="hello")
    if not got:
        assert "tool_search" in names and "my_files__echo" not in names and "- my_files__echo: Says it back." in q["messages"][0]["content"], names
        return call("tool_search", query="says back")
    if len(got) == 1:
        assert "my_files__echo" in names, names
        return call("my_files__echo", text="found")
    return [{"content": " | ".join(got)}]


def read_files(q, asked):
    """Reads a file of the project in two parts, looks for a word in all files, and says what it got."""
    names, system = [t["function"]["name"] for t in q["tools"]], q["messages"][0]["content"]
    assert {"read_file", "search_files"} <= set(names) and "Always rhyme." in system and "harbor harbor" in system and "- long.txt (" in system and "- paper.pdf (" in system, system
    got = [m["content"] for m in q["messages"][asked + 1:] if m["role"] == "tool"]
    call = lambda i, name, **args: {"tool_calls": [{"index": i, "id": f"call_{i}_{len(got)}", "function": {"name": name, "arguments": json.dumps(args)}}]}
    if not got: return [call(0, "read_file", file="long.txt"), call(1, "search_files", query="Needle מחט 7777"), call(2, "read_file", file="../../etc/passwd")]
    if len(got) == 3: return [call(0, "read_file", file="long.txt", **{"from": int(re.search(r"read from (\d+)", got[0])[1])})]
    part = lambda t: t.split("\n", 1)[1].split("\n[There is more")[0]
    out = json.dumps([part(got[0]) + part(got[3]), got[1], got[2]])
    return [{"content": out[i:i + 4000]} for i in range(0, len(out), 4000)]


def use_base(q, asked):
    """Looks for something in a knowledge base that is written there with other words, and reads that file."""
    system = q["messages"][0]["content"]
    assert "- Animals: About pets" in system and "Files of the project" not in system, system
    got = [m["content"] for m in q["messages"][asked + 1:] if m["role"] == "tool"]
    call = lambda name, **args: [{"tool_calls": [{"index": 0, "id": f"call_{len(got)}", "function": {"name": name, "arguments": json.dumps(args)}}]}]
    if not got: return call("search_files", query="feline")
    if len(got) == 1: return call("read_file", file=re.search(r"\] (Animals/.+?), from byte", got[0])[1])
    return [{"content": json.dumps([t[:600] for t in got])}]


def use_own(q, asked):
    """Uses the memory, the tasks and a skill, then a helper. This is also the helper, who searches the web."""
    names, what = {t["function"]["name"] for t in q["tools"]}, q["messages"][asked]["content"]
    got = [m["content"] for m in q["messages"][asked + 1:] if m["role"] == "tool"]
    call = lambda i, name, /, **args: {"tool_calls": [{"index": i, "id": f"call_{i}_{len(got)}", "function": {"name": name, "arguments": json.dumps(args)}}]}
    n = what.split()[-1]
    if what.startswith("look up"):
        assert "web_search" in names and not names & {"agent", "plan", "remember", "forget", "tasks", "save_task"}, names
        if not got: return [call(0, "web_search", query="weather")]
        cite = re.findall(r"^\[\d+\]", got[0], re.M)[2]
        return [{"content": f"Report {n} {cite} "}, *[{"content": "report " * 100}] * 8]
    assert {"agent", "remember", "tasks", "save_task", "skill"} <= names and "\n- How to: For every job" in q["messages"][0]["content"], names
    if not got: return [call(0, "remember", text=f"Fact {n}"), call(1, "save_task", title=f"Job {n}", due="2030-01-31"), call(2, "skill", name="How to")]
    if len(got) == 3: return [call(0, "tasks"), call(1, "agent", title="Looking", task=f"look up {n}")]
    fine = re.fullmatch(r"Saved as #\d+\.", got[0]) and re.fullmatch(r"Saved as #\d+\.", got[1]) and got[2] == "Do it well. " * 300 + "End." and f"Job {n}, due 2030-01-31\n" in got[3] and re.fullmatch(rf"Report {n} \[\d+\] (report ?){{800}}", got[4])
    return [{"content": f"fine {n}" if fine else "wrong " + json.dumps([g[:150] for g in got])}]


sessions, opened = set(), [0]

async def tools(head, r, w):
    """Two tool servers, one for each protocol, one with far too many tools, and a SearXNG."""
    path, low = head.split()[1], head.lower()
    async def send(body, status="200 OK", more=""): w.write(f"HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{more}content-length: {len(body)}\r\n\r\n".encode() + body); await w.drain()
    if path.startswith("/search"):
        assert "format=json&q=rust%20%D7%A9" in path or "q=weather" in path
        return await send(json.dumps({"query": "q", "results": [{"title": f"Page {i}", "url": f"https://example.com/{i}", "content": "words " * 600} for i in range(1, 13)]}).encode())
    get = lambda n: next((l.split(": ", 1)[1] for l in low.split("\r\n") if l.startswith(n + ": ")), None)
    if head.startswith("DELETE"): sessions.remove(get("mcp-session-id")); return await send(b"")
    q = json.loads(await r.readexactly(int(get("content-length"))))
    what, params = q["method"], q.get("params", {})
    tool = lambda name, text="Does it.", schema={}: {"name": name, "description": text, "inputSchema": schema}
    if path == "/old":
        assert get("authorization") == "bearer old-secret"
        if what == "initialize":
            assert params["protocolVersion"] == "2025-11-25"
            opened[0] += 1; sid = f"s{opened[0]}"; sessions.add(sid)
            return await send(json.dumps({"jsonrpc": "2.0", "id": q["id"], "result": {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "x", "version": "1"}}}).encode(), more=f"Mcp-Session-Id: {sid}\r\n")
        if get("mcp-session-id") not in sessions: return await send(b'{"jsonrpc":"2.0","error":{"code":-32000,"message":"Bad Request: No valid session ID"},"id":null}', "400 Bad Request")
        assert get("mcp-protocol-version") == "2025-06-18"
        if "id" not in q: return await send(b"", "202 Accepted")
        result = {"tools": [tool("big")]} if what == "tools/list" else {"content": [{"type": "text", "text": BIG}]}
        w.write(b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-type: text/event-stream\r\n\r\n: hi\n\nid: 1\ndata: \n\n")
        w.write(b'event: message\ndata: {"jsonrpc":"2.0","method":"notifications/message","params":{"data":"x"}}\n\n')
        w.write(b"event: message\ndata: " + json.dumps({"result": result, "jsonrpc": "2.0", "id": q["id"]}).encode() + b"\n\n"); await w.drain(); return
    assert get("mcp-protocol-version") == "2026-07-28" and get("mcp-method") == what and params["_meta"]["io.modelcontextprotocol/protocolVersion"] == "2026-07-28", head
    if what == "tools/list":
        if path == "/heavy":
            n = int(params.get("cursor", 0))
            result = {"tools": [tool(f"t{n + i}", "long text " * 2000, {"type": "object", "properties": {f"p{k}": {"type": "string"} for k in range(400)}}) for i in range(20)], "nextCursor": str(n + 20)}
        else: result = {"tools": [tool("echo", "Says it back.", {"type": "object", "properties": {"text": {"type": "string"}}}), tool("fail"), tool("slow"), tool("secret", schema={"properties": {"a": {"x-mcp-header": "A"}}})]}
    else:
        assert what == "tools/call" and get("mcp-name") == params["name"]
        if params["name"] == "slow": await asyncio.sleep(30)
        result = {"content": [{"type": "text", "text": "it broke"}], "isError": True} if params["name"] == "fail" else {"content": [{"type": "text", "text": params["arguments"]["text"]}], "structuredContent": {"content": [{"text": "no"}]}}
    await send(json.dumps({"jsonrpc": "2.0", "id": q["id"], "result": {"resultType": "complete", **result}}).encode())


def flat(messages): return [(m["role"], m["model"], "".join(b["body"] for b in m["blocks"] if b["kind"] == "text")) for m in messages]


class Client:
    def __init__(self, port): self.port, self.cookie = port, ""; self.server = None

    async def call(self, method, path, body=None, raw=None):
        r, w = await asyncio.open_connection("127.0.0.1", self.port)
        try:
            b = b"" if body is None else json.dumps(body).encode()
            w.write(raw if raw is not None else f"{method} {path} HTTP/1.1\r\nhost: x\r\ncookie: {self.cookie}\r\ncontent-type: application/json\r\ncontent-length: {len(b)}\r\n\r\n".encode() + b)
            await w.drain()
            data = b""
            while (x := await r.read(65536)): data += x
        finally: w.close()
        head, _, out = data.partition(b"\r\n\r\n")
        for l in head.decode(errors="replace").split("\r\n"):
            if l.lower().startswith("set-cookie: "): self.cookie = l[12:].split(";")[0]
        return int(head.split()[1]) if head else 0, out

    async def ok(self, *a):
        s, b = await self.call(*a)
        if s != 200: raise RuntimeError(f"{a[:2]} -> {s} {b[:200]}")
        return json.loads(b)

    def feed(self, name, size): return f"POST /api/files/{name} HTTP/1.1\r\nhost: x\r\ncookie: {self.cookie}\r\ncontent-type: application/octet-stream\r\ncontent-length: {size}\r\n\r\n".encode()

    async def give(self, name, body): return await self.call("", "", raw=self.feed(name, len(body)) + body)

    async def reply(self, chat, files, how=None):
        """Reads a reply like a browser that has these files, and sends them when they are asked for."""
        return await self.stream(f"/api/chats/{chat}/reply", {"has": [f[0]["id"] for f in files]}, files, how)

    async def stream(self, path, ask, files, how=None):
        ask = json.dumps(ask).encode()
        while True:
            r, w = await asyncio.open_connection("127.0.0.1", self.port)
            jobs, text, events = [], "", []
            try:
                w.write(f"POST {path} HTTP/1.1\r\nhost: x\r\ncookie: {self.cookie}\r\ncontent-type: application/json\r\ncontent-length: {len(ask)}\r\n\r\n".encode() + ask); await w.drain()
                if b" 202 " in (await r.readuntil(b"\r\n\r\n")).split(b"\r\n")[0]: await asyncio.sleep(random.uniform(1, 2)); continue
                while line := await r.readline():
                    if not line.startswith(b"data: "): continue
                    e = json.loads(line[6:]); events.append(e); text += e.get("text", "")
                    if n := e.get("need"):
                        have = {f[0]["id"]: f for f in files}
                        jobs.append(asyncio.create_task((how or self.give)(n["name"], b"".join(have[i][2 if words else 1] for i, words in n["files"]))))
                done = await asyncio.gather(*jobs)
                # After an error, nobody reads the rest of the files.
                if any("error" in e for e in events): raise RuntimeError(f"{events[-1]}")
                for a in done:
                    if a and a[0] != 200: raise RuntimeError(f"files: {a}")
                return text, events
            finally: w.close()

    async def talk(self, text, expect):
        """One person: new chat, one message, the reply, and the saved history."""
        try:
            chat = (await self.ok("POST", "/api/chats", {"server_id": self.server, "model": "a-name-that-is-gone"}))["id"]
            await self.ok("POST", f"/api/chats/{chat}/messages", {"text": text})
            asked = 1
            while True:
                s, b = await self.call("POST", f"/api/chats/{chat}/reply")
                if s != 202: break
                asked += 1; await asyncio.sleep(random.uniform(1, 2))
            ev = [json.loads(l[6:]) for l in b.decode().split("\n") if l.startswith("data: ")]
            got = "".join(e.get("text", "") for e in ev)
            saved = await self.ok("GET", f"/api/chats/{chat}/messages")
            good = s == 200 and ev[-1:] == [{"done": True}] and got == expect and flat(saved) == [("user", None, text), ("assistant", "some/random-name", expect)]
            return good, asked, None if good else f"status {s}, {ev[-1:]}, {len(got)} of {len(expect)} characters, {len(saved)} saved"
        except Exception as e: return False, 0, f"{type(e).__name__}: {e}"


WATCH = """
import os, sys, time
pid, out, most = sys.argv[1], os.open(sys.argv[2], os.O_CREAT | os.O_WRONLY), 0
try:
    while True:
        now = max(int(l.split()[1]) for l in open(f"/proc/{pid}/status") if l.startswith(("VmRSS", "VmHWM")))
        if now > most: most = now; os.pwrite(out, b"%09d" % most, 0)
        time.sleep(.002)
except (OSError, ValueError): pass
"""

async def main(tmp):
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "2", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost", "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", f"{tmp}/key.pem", "-out", f"{tmp}/cert.pem"], check=True, capture_output=True)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); ctx.load_cert_chain(f"{tmp}/cert.pem", f"{tmp}/key.pem")
    up, port = free_port(), free_port()
    fake = await asyncio.start_server(llm, "127.0.0.1", up, ssl=ctx, backlog=1024)
    cmd = app = [BIN, "--listen", f"127.0.0.1:{port}", "--data", f"{tmp}/data", "--trust-cert", f"{tmp}/cert.pem", *(["--memory", options.memory] if options.memory else []), *(["--database", options.database] if options.database else [])]
    if options.cpus: cmd = app = ["taskset", "-c", f"0-{options.cpus - 1}", *app]
    limited = LIMIT != "unlimited" and not options.no_kernel_limit and shutil.which("systemd-run") and subprocess.run(["systemd-run", "--user", "--scope", "--quiet", "true"], capture_output=True).returncode == 0
    if limited: cmd = ["systemd-run", "--user", "--scope", "--quiet", "-p", f"MemoryMax={LIMIT}", "-p", "MemorySwapMax=0", *app]
    print(f"kernel limit of {LIMIT}: " + ("on" if limited else "not available here, only measuring"))
    log = open(f"{tmp}/log", "w+")
    p = subprocess.Popen(cmd, stdout=log, stderr=log)
    c = Client(port)
    # Linux keeps a record of the peak too, but misses some of it when the app gives pages back. So a process of its own looks every 2 ms.
    subprocess.Popen([sys.executable, "-c", WATCH, str(p.pid), f"{tmp}/peak"])
    peak = lambda: int(open(f"{tmp}/peak").read())
    most, fixed = {"total": 0}, [0]  # `fixed` is what Linux can't take back; with all of it used, it kills the app
    async def watch():
        """Remembers what Linux counted for the app, buffers of connections and files included, when it was highest."""
        g = "/sys/fs/cgroup" + open(f"/proc/{p.pid}/cgroup").read().strip().split("::")[-1]
        while p.poll() is None:
            try:
                st = {k: int(v) for k, v in (l.split() for l in open(g + "/memory.stat"))}
                fixed[0] = max(fixed[0], st["anon"] + st["shmem"] + st["sock"] + st["kernel"] - st["slab_reclaimable"])
                now = int(open(g + "/memory.current").read())
                if now > most["total"]:
                    most.update(total=now, **{k: st.get(k, 0) for k in ("anon", "file", "file_mapped", "file_dirty", "file_writeback", "shmem", "sock", "kernel", "slab_unreclaimable", "slab_reclaimable", "kernel_stack", "pagetables")})
            except OSError: return
            await asyncio.sleep(.02)
    async def stage(name):
        if p.poll() is not None: raise RuntimeError(f"the server died (code {p.returncode}) during: {name}")
        m = await c.ok("GET", "/api/memory") if c.cookie else {}
        sqlite = f", pool {m['pool_peak_kb']} KB, SQLite {m['sqlite_peak_kb']} KB" if m else ""
        rss = {l.split(":")[0]: int(l.split()[1]) for l in open(f"/proc/{p.pid}/status") if l.startswith("Rss")}
        check(peak() <= LIMIT_KB * 1.1, f"{name}: peak so far {peak() / 1024:.2f} MB (now {rss['RssAnon'] / 1024:.2f} own, {rss['RssFile'] / 1024:.2f} of the program file){sqlite}" + (f", {fixed[0] / (1 << 20):.2f} MB that Linux can't take back" if limited else "") + "")
    try:
        for _ in range(3000):  # creating the tables in MariaDB can take seconds on a slow disk
            if p.poll() is not None: break
            try: await c.call("GET", "/api/status"); break
            except OSError: await asyncio.sleep(.02)
        await stage("started")
        if limited: watcher = asyncio.create_task(watch())
        await c.ok("POST", "/api/setup", {"email": "a@example.com", "password": "correct horse"})
        await c.ok("POST", "/api/servers", {"name": "fake", "kind": "other", "base_url": f"https://localhost:{up}"})
        s, page = await c.call("GET", "/")
        check(s == 200 and page[:2] == b"\x1f\x8b", "the embedded frontend is served")
        await stage("signed in, one server")

        # SD cards wear out from writing, so this should stay small.
        written = lambda: next(int(l.split()[1]) for l in open(f"/proc/{p.pid}/io") if l.startswith("write_bytes"))
        before = written()
        res = [await c.talk(f"disk {i}", "".join(f"disk {i}:{n} " for n in range(100))) for i in range(50)]
        check(all(r[0] for r in res), f"50 replies one after another: {(written() - before) / 50 / 1024:.0f} KB written to disk for each")

        t0 = time.time()
        res = await asyncio.gather(*[c.talk(f"שלום {i}", "".join(f"שלום {i}:{n} " for n in range(100))) for i in range(PEOPLE)])
        bad = [r[2] for r in res if not r[0]]
        check(not bad, f"{PEOPLE} people at once: {PEOPLE - len(bad)} full replies, {sum(r[1] > 1 for r in res)} had to ask again, {time.time() - t0:.0f} s {bad[:3] or ''}")
        await stage("after the crowd")

        res = await asyncio.gather(*[c.talk("long 50", "x" * 300000) for _ in range(48)])
        bad = [r[2] for r in res if not r[0]]
        check(not bad, f"48 replies of 300 KB: {48 - len(bad)} complete {bad[:3] or ''}")
        await stage("after long replies")

        # Try to overfill the pool: far more and far larger messages than fit at once.
        chat = (await c.ok("POST", "/api/chats", {}))["id"]
        big = {"text": "ש" * 19000}  # 114 KB as JSON
        res = await asyncio.gather(*[c.call("POST", f"/api/chats/{chat}/messages", big) for _ in range(600)], return_exceptions=True)
        check(all(isinstance(r, tuple) and r[0] == 200 for r in res), f"600 messages of 114 KB at once: {sum(isinstance(r, tuple) and r[0] == 200 for r in res)} saved")
        saved = await c.ok("GET", f"/api/chats/{chat}/messages")
        check(len(saved) == 600 and all(m[2] == big["text"] for m in flat(saved)), "a 22 MB chat history is read back correctly")
        await stage("after large messages")

        t0 = time.time()
        hits = [await c.ok("GET", "/api/search?q=" + q) for q in ("still", "x", "%D7%A9", "nothing-like-this")]
        check([len(h) for h in hits] == [0, 20, 20, 0] and hits[2][0]["chat_id"] == chat, f"search through all of it: {[len(h) for h in hits]} hits, {time.time() - t0:.1f} s")
        await stage("after searching")

        # Switch a running chat to another provider and back.
        first, other = (await c.ok("GET", "/api/servers"))[0]["id"], (await c.ok("POST", "/api/servers", {"name": "claude", "kind": "anthropic", "base_url": f"https://localhost:{up}", "api_key": "secret"}))["id"]
        chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
        for server, text in [(first, "one"), (other, "two"), (first, "three")]:
            await c.ok("POST", f"/api/chats/{chat}/model", {"server_id": server})
            await c.ok("POST", f"/api/chats/{chat}/messages", {"text": text})
            await c.call("POST", f"/api/chats/{chat}/reply")
        got = [m[2] for m in flat(await c.ok("GET", f"/api/chats/{chat}/messages"))]
        one, three = ("".join(f"{t}:{n} " for n in range(100)) for t in ("one", "three"))
        check(got == ["one", one, "two", f"one | {one} | two", "three", three], "a chat moves to another provider and back")

        # Tools: web search and MCP servers.
        # All tools are sent at first; models search for them further below.
        await c.ok("POST", "/api/settings", {"search_kind": "searxng", "search_url": f"https://localhost:{up}/", "tool_search": "0"})
        check((await c.ok("POST", "/api/search-test"))["titles"][:1] == ["Page 1"], "web search works")
        new = await c.ok("POST", "/api/tool-servers", {"name": "My files", "url": f"https://localhost:{up}/new", "ask": "never"})
        old = await c.ok("POST", "/api/tool-servers", {"name": "old", "url": f"https://localhost:{up}/old", "api_key": "old-secret", "ask": "never"})
        check((new.get("count"), old.get("count")) == (3, 1), f"tool servers of both protocols are read {new} {old}")
        heavy = await c.ok("POST", "/api/tool-servers", {"name": "heavy", "url": f"https://localhost:{up}/heavy"})
        res = await asyncio.gather(*[c.ok("POST", f"/api/tool-servers/{heavy['id']}/refresh") for _ in range(10)])
        check(heavy.get("count") == 100 and all(r.get("count") == 100 for r in res), f"a server with far too many tools is read, ten times at once {heavy}")
        down = await c.ok("POST", "/api/tool-servers", {"name": "down", "url": "http://127.0.0.1:9/mcp"})
        check(down.get("problem") == "server_unreachable", f"a tool server that is down is reported {down}")
        await stage("after reading tools")

        async def use_all(n):
            """One person whose reply needs six tool calls in three rounds."""
            try:
                chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
                await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "use tools"})
                while True:
                    s, b = await c.call("POST", f"/api/chats/{chat}/reply")
                    if s != 202: break
                    await asyncio.sleep(random.uniform(1, 2))
                ev = [json.loads(l[6:]) for l in b.decode().split("\n") if l.startswith("data: ")]
                got = "".join(e.get("text", "") for e in ev)
                want = "Let me look.As found [3]. True True There is no tool with this name. The arguments it broke"
                saved = (await c.ok("GET", f"/api/chats/{chat}/messages"))[1]["blocks"]
                kinds = [b["kind"] for b in saved]
                sources = saved[kinds.index("result")]["meta"]["sources"] if "result" in kinds else []
                fine = got == want and ev[-1] == {"done": True} and any(e.get("tools_cut") for e in ev) and kinds == ["think", "text", "call", "call", "result", "result", *["call"] * 4, *["result"] * 4, "text"] and [s["n"] for s in sources] == list(range(1, 11))
                return chat, None if fine else f"status {s}, {got!r}, {ev[-1:]}, {kinds}, {len(sources)} sources"
            except Exception as e: return 0, f"{type(e).__name__}: {e}"
        t0 = time.time()
        res = await asyncio.gather(*[use_all(i) for i in range(200)])
        bad = [r[1] for r in res if r[1]]
        check(not bad, f"200 people using six tools each: {200 - len(bad)} correct, {time.time() - t0:.0f} s {bad[:2] or ''}")
        check(opened[0] > 200 and not sessions, f"all {opened[0]} sessions with the older tool server were closed again")
        await stage("after using tools")

        chat = res[0][0]
        await c.ok("POST", f"/api/chats/{chat}/model", {"server_id": other})
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "go on"})
        _, b = await c.call("POST", f"/api/chats/{chat}/reply")
        check(b"it broke | go on" in b.replace(b"\\n", b"") and b'"done":true' in b, f"a chat with tool calls moves to another provider {b[-200:] if b'go on' not in b else ''}")

        # Tools that need permission: the reply stops, costs nothing while it waits, and goes on afterwards.
        ask = lambda when: c.ok("POST", f"/api/tool-servers/{new['id']}", {"name": "My files", "url": f"https://localhost:{up}/new", "ask": when})
        async def go(chat, answer=""):
            while True:
                s, b = await c.call("POST", f"/api/chats/{chat}/reply{answer}")
                if s != 202: return s, [json.loads(l[6:]) for l in b.decode().split("\n") if l.startswith("data: ")]
                await asyncio.sleep(random.uniform(1, 2))
        await ask("changes")
        async def careful(i):
            """Denies the first tool and allows the second."""
            try:
                chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
                await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "use tools"})
                questions, answers = [], []
                s, ev = await go(chat)
                for yes in ("no", "yes"):
                    call = next(e["ask"] for e in ev if "ask" in e); questions.append(call["name"])
                    assert ev[-1] == {"done": True} and (await go(chat))[0] == 409, ev[-1]
                    if i == 0: answers += [(await go(chat, f"?call={x}&allow=yes"))[0] for x in ("1-1", call["ask"] + "1")]
                    s, ev = await go(chat, f"?call={call['ask']}&allow={yes}")
                    if i == 0: answers.append((await go(chat, f"?call={call['ask']}&allow=yes"))[0])
                got = "".join(e.get("text", "") for e in ev)
                saved = (await c.ok("GET", f"/api/chats/{chat}/messages"))[1]["blocks"]
                fine = questions == ["my_files__echo", "my_files__fail"] and "The user did not allow this call" in got and got.endswith("it broke") and answers == ([409] * 6 if i == 0 else []) and [b["meta"].get("allowed") for b in saved if b["kind"] == "call"] == [None, False, None, None, None, True] and not any(b["meta"].get("ask") for b in saved)
                return None if fine else f"{questions} {answers} {got!r} {ev[-1:]}"
            except Exception as e: return f"{type(e).__name__}: {e}"
        res = await asyncio.gather(*[careful(i) for i in range(100)]); bad = [r for r in res if r]
        check(not bad, f"100 people who are asked before tools run: {100 - len(bad)} correct {bad[:2] or ''}")
        chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "use tools"}); _, ev = await go(chat)
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "never mind"}); s, ev2 = await go(chat)
        check(any("ask" in e for e in ev) and "never mind:99" in "".join(e.get("text", "") for e in ev2) and (await go(chat, f"?call={next(e['ask'] for e in ev if 'ask' in e)['ask']}&allow=yes"))[0] == 409, "a question can be left without an answer")

        # A tool that people allow for good, unless the admin wants them asked every time.
        async def echo(answer=None):
            chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
            await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "echo it"})
            _, ev = await go(chat)
            asked = next((e["ask"] for e in ev if "ask" in e), {})
            if asked and answer: _, ev = await go(chat, f"?call={asked['ask']}&allow={answer}")
            return asked, "".join(e.get("text", "") for e in ev)
        first_time, said = await echo("always")
        again, said_again = await echo()
        allowed = await c.ok("GET", "/api/allowed-tools")
        check(first_time.get("keep") is True and said == "hello" and not again and said_again == "hello" and [(a["server"], a["name"]) for a in allowed] == [("My files", "echo")], f"a tool can be allowed for good {first_time} {said!r} {said_again!r} {allowed}")
        await c.ok("POST", f"/api/tool-servers/{new['id']}/rule", {"name": "echo", "rule": "ask"})
        locked, _ = await echo()
        rules = {t["name"]: t["rule"] for t in await c.ok("GET", f"/api/tool-servers/{new['id']}")}
        await c.ok("DELETE", f"/api/allowed-tools/{allowed[0]['id']}")
        await c.ok("POST", f"/api/tool-servers/{new['id']}/rule", {"name": "echo", "rule": None})
        check(locked.get("name") == "my_files__echo" and "keep" not in locked and rules.get("echo") == "ask" and await c.ok("GET", "/api/allowed-tools") == [], f"the admin can have people asked every time {locked} {rules}")

        # Questions for the user wait like a tool, and the answers become its result.
        chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "ask me"}); _, ev = await go(chat)
        asked = next((e["ask"] for e in ev if "ask" in e), {})
        _, b = await c.call("POST", f"/api/chats/{chat}/reply?call={asked.get('ask')}&allow=yes", {"has": [], "answers": [{"chosen": [1], "text": ""}, {"chosen": [0, 1], "text": "or L"}]})
        said = "".join(json.loads(l[6:]).get("text", "") for l in b.decode().split("\n") if l.startswith("data: "))
        saved = (await c.ok("GET", f"/api/chats/{chat}/messages"))[1]["blocks"]
        check(asked.get("name") == "ask_user" and said == "The user answered:\n\n1. Which color?\nChosen: Blue\n\n2. Which sizes?\nChosen: S; M\nIn their own words: or L" and [b["meta"].get("allowed") for b in saved if b["kind"] == "call"] == [True], f"a model asks the user questions {asked} {said!r}")
        await ask("never")

        # With many tools, models get their names and load what they need with a search.
        await c.ok("POST", "/api/settings", {"tool_search": "3"})
        chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "find tools"}); _, ev = await go(chat)
        said = "".join(e.get("text", "") for e in ev)
        check(said == "These tools are loaded now, and you can call them:\n- my_files__echo: Says it back. | found" and ev[-1] == {"done": True}, f"tools are found by a search {said[:300]!r} {ev[-1:]}")
        await c.ok("POST", "/api/settings", {"tool_search": "0"})
        await stage("after asking for permission")

        # Stopping while a tool works; the chat has to stay usable.
        chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "be slow"})
        r, w = await asyncio.open_connection("127.0.0.1", port)
        w.write(f"POST /api/chats/{chat}/reply HTTP/1.1\r\nhost: x\r\ncookie: {c.cookie}\r\ncontent-length: 0\r\n\r\n".encode())
        # Replies go on without the browser now, so leaving needs Stop, as on the page.
        await r.readuntil(b'"result"'); await c.ok("POST", f"/api/chats/{chat}/stop"); w.close()
        for _ in range(100):
            s, _ = await c.call("POST", f"/api/chats/{chat}/messages", {"text": "still there"})
            s, b = await c.call("POST", f"/api/chats/{chat}/reply")
            if s != 409: break
            await asyncio.sleep(.05)
        check(b"still there:99" in b, f"stopping in the middle of a tool leaves the chat usable {s} {b[-200:] if b'there:99' not in b else ''}")

        server = (await c.ok("POST", "/api/servers", {"name": "simple", "kind": "other", "base_url": f"https://localhost:{up}/notools/v1"}))["id"]
        chat, out = (await c.ok("POST", "/api/chats", {"server_id": server}))["id"], []
        for _ in range(2):
            await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "hi"})
            out.append((await c.call("POST", f"/api/chats/{chat}/reply"))[1])
        check([b"hi:99" in b for b in out] == [True, True] and [b"no_tools" in b for b in out] == [True, False], "a server that refuses tools is asked without them, and remembered")
        await c.ok("POST", f"/api/chats/{chat}/effort", {"effort": "low"})
        out = []
        for _ in range(2):
            await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "hi"}); out.append((await go(chat))[1])
        await c.ok("POST", f"/api/chats/{chat}/model", {"server_id": first}); await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "hi"}); ev = (await go(chat))[1]
        check([any("no_effort" in e for e in x) for x in (*out, ev)] == [True, False, False] and "hi low:99" in "".join(e.get("text", "") for e in ev) and out[1][-1] == {"done": True}, "the wished effort is passed on, and left out where it isn't known")
        await c.ok("POST", f"/api/chats/{chat}/model", {"server_id": server})
        await c.ok("POST", f"/api/chats/{chat}/tools", {"off": " ".join(x["what"] for x in await c.ok("GET", "/api/tools"))})
        check((await c.ok("GET", f"/api/chats/{chat}"))["tools_off"].startswith("web_search tools:"), "tools can be switched off in a chat")
        await stage("after tools")

        # Files: pictures, text and PDFs, which only pass through from the browser to the model.
        PNG = b"\x89PNG\r\n\x1a\n"
        tree = lambda: sorted(os.path.join(d, f) for d, _, fs in os.walk(tmp) for f in fs)
        stored = tree()

        def attach(data, name, mime, text=None):
            """What the browser tells the server about a file, and what it keeps for itself."""
            meta = {"id": random.randrange(1, 2 ** 53), "name": name, "mime": mime, "size": len(data)}
            if text is not None: meta["text"] = {"size": len(text.encode()), "json": len(json.dumps(text, ensure_ascii=False).encode()) - 2}
            return meta, data, (text or "").encode()

        async def share(i):
            """One person who sends a picture of 1 MB, a text and a PDF with its text."""
            try:
                image, text = PNG + os.urandom(1 << 20), f"{i} " + 'שלום "€" 😀\n\t\\' * 4000
                pdf = b"%PDF-1.7 " + os.urandom(100000)
                files = [attach(image, "../תמונה.png", "image/png"), attach(text.encode(), "notes.txt", "text/plain", text), attach(pdf, "a.pdf", "application/pdf", text[::-1])]
                chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
                await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "look", "files": [f[0] for f in files]})
                got, _ = await c.reply(chat, files)
                want = f"saw image/png {sha(image)} | {sha(('File notes.txt:' + chr(10) * 2 + text).encode())} | {sha(('File a.pdf:' + chr(10) * 2 + text[::-1]).encode())} | look"
                return chat, files, None if got == want else f"{got[-300:]!r}, wanted {want}"
            except Exception as e: return 0, [], f"{type(e).__name__}: {e}"
        t0 = time.time()
        res = await asyncio.gather(*[share(i) for i in range(200)])
        bad = [r[2] for r in res if r[2]]
        check(not bad, f"200 people sending three files each: {200 - len(bad)} correct, {time.time() - t0:.0f} s {bad[:2] or ''}")
        await stage("after the files")

        chat, files, _ = res[0]
        names = [b["meta"]["name"] for m in await c.ok("GET", f"/api/chats/{chat}/messages") for b in m["blocks"] if b["kind"] == "file"]
        check(names == ["תמונה.png", "notes.txt", "a.pdf"], f"the chat knows the names of its files {names}")
        await c.ok("POST", f"/api/chats/{chat}/model", {"server_id": other})
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "again"})
        got, _ = await c.reply(chat, files)
        check(f"application/pdf {sha(files[2][1])}" in got and "image/png" in got, "a provider that reads PDFs gets the PDF itself, also for a later question")
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "once more"})
        got, events = await c.reply(chat, files[1:2])
        check(got.count("isn't available any more") == 2 and not any("gone" in e for e in events), f"after a reload the model hears which files are gone {got[:100] if 'available' not in got else ''}")
        big = attach(PNG + os.urandom((20 << 20) - 8), "big.png", "image/png")
        big_chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
        await c.ok("POST", f"/api/chats/{big_chat}/messages", {"text": "look", "files": [big[0]]})
        got, _ = await c.reply(big_chat, [big]); check(sha(big[1]) in got, "a picture of 20 MB gets to the model")

        # Three models next to each other, in a chat that already has a reply. Then one of them goes on.
        async def compare(i):
            try:
                chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
                await c.ok("POST", f"/api/chats/{chat}/messages", {"text": f"first {i}"})
                if not (await c.reply(chat, []))[0].startswith(f"first {i}:0 "): return "no first reply"
                sides = [(await c.ok("POST", f"/api/chats/{chat}/beside", {"server_id": s}))["id"] for s in (other, first)]
                got = [r[0] for r in await asyncio.gather(*[c.reply(s, []) for s in sides])]
                if got[0] != f"first {i}" or not got[1].startswith(f"first {i}:0 "): return got
                for x in (chat, *sides): await c.ok("POST", f"/api/chats/{x}/messages", {"text": f"next {i}"})
                got = [r[0] for r in await asyncio.gather(*[c.reply(x, []) for x in (chat, *sides)])]
                if got[1] != " | ".join([f"first {i}", f"first {i}", f"next {i}"]): return got[1]
                await c.ok("POST", f"/api/chats/{chat}/keep", {"chat": sides[0]})
                said = [b["body"] for m in await c.ok("GET", f"/api/chats/{chat}/messages") for b in m["blocks"] if b["kind"] == "text"]
                return None if said == [f"first {i}", f"first {i}", f"next {i}", got[1]] and await c.ok("GET", f"/api/chats/{chat}/beside") == [] else said
            except Exception as e: return f"{type(e).__name__}: {e}"
        t0 = time.time()
        bad = [r for r in await asyncio.gather(*[compare(i) for i in range(40)]) if r]
        check(not bad, f"40 people comparing three models: {40 - len(bad)} correct, {time.time() - t0:.0f} s {str(bad[:2] or '')[:600]}")
        await stage("after comparing models")
        # One model writes a draft, and another one the final text. The next answer builds on the draft.
        async def mix(i):
            try:
                chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
                await c.ok("POST", f"/api/chats/{chat}/mixed", {"server_id": other, "model": None, "language": "Hebrew"})
                await c.ok("POST", f"/api/chats/{chat}/messages", {"text": f"first {i}"})
                got, events = await c.reply(chat, [])
                draft = "".join(e.get("draft", "") for e in events)
                if not draft.startswith(f"first {i}:0 ") or got != short(f"The user's message:\n<message>\nfirst {i}\n</message>\n\nThe draft:\n<draft>\n{draft}\n</draft>"): return draft[:99], got[:999]
                if (kinds := [(b["kind"], b["meta"].get("by") is not None) for b in (await c.ok("GET", f"/api/chats/{chat}/messages"))[1]["blocks"]]) != [("draft", False), ("think", False), ("text", True)]: return kinds
                await c.ok("POST", f"/api/chats/{chat}/mixed", {"server_id": None, "model": None})
                await c.ok("POST", f"/api/chats/{chat}/model", {"server_id": other})
                await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "next"})
                got, _ = await c.reply(chat, [])
                return None if got == f"first {i} | {short(draft)} | next" else got[:999]
            except Exception as e: return f"{type(e).__name__}: {e}"
        t0 = time.time()
        bad = [r for r in await asyncio.gather(*[mix(i) for i in range(40)]) if r]
        check(not bad, f"40 people with two models in one chat: {40 - len(bad)} correct, {time.time() - t0:.0f} s {str(bad[:2] or '')[:900]}")
        await stage("after two models in one chat")
        # Recordings and videos take the same way.
        async def play(i):
            try:
                files = [attach(os.urandom(1 << 20), "a.mp3", "audio/mpeg"), attach(os.urandom(4 << 20), "b.mp4", "video/mp4")]
                chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
                await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "watch", "files": [f[0] | {"seconds": 60} for f in files]})
                got, _ = await c.reply(chat, files)
                want = f"saw mp3 {sha(files[0][1])} | video/mp4 {sha(files[1][1])} | watch"
                return None if got == want else f"{got[-300:]!r}, wanted {want}"
            except Exception as e: return f"{type(e).__name__}: {e}"
        t0 = time.time()
        bad = [r for r in await asyncio.gather(*[play(i) for i in range(60)]) if r]
        check(not bad, f"60 people sending a recording and a video each: {60 - len(bad)} correct, {time.time() - t0:.0f} s {bad[:2] or ''}")
        film = attach(os.urandom(60 << 20), "film.mov", "video/quicktime")
        await c.ok("POST", f"/api/chats/{big_chat}/messages", {"text": "look", "files": [film[0]]})
        got, _ = await c.reply(big_chat, [big, film]); check(sha(film[1]) in got, "a video of 60 MB gets to the model")
        deaf = (await c.ok("POST", "/api/chats", {"server_id": server}))["id"]
        sound = attach(os.urandom(300000), "a.wav", "audio/wav")
        told = []
        for text in ("listen", "again"):
            await c.ok("POST", f"/api/chats/{deaf}/messages", {"text": text, "files": [sound[0]]})
            got, events = await c.reply(deaf, [sound]); told.append(sum("need" in e for e in events))
            check("[The file a.wav is attached, but this model can't read it.]" in got and any("unread" in e for e in events), f"a model that refuses recordings still answers {got[:200]}")
        check(told == [1, 0], f"and gets no recording the next time {told}")
        await stage("after recordings and videos")
        for more, want in [({"size": (20 << 20) + 1}, "file_too_large"), ({"mime": "video/mp4", "size": (60 << 20) + 1}, "file_too_large"), ({"mime": "audio/ogg"}, "file_kind"), ({"mime": "image/gif"}, "file_kind"), ({"size": 0}, "file_empty"), ({"mime": "text/plain"}, "file_kind"), ({"text": {"size": 5, "json": 4}}, "bad_request")]:
            s, b = await c.call("POST", f"/api/chats/{big_chat}/messages", {"text": "x", "files": [big[0] | more]}); check(json.loads(b).get("error") == want, f"a wrong file is refused: {want} {s}")

        # Somebody else tries to send files to the reply, and a browser breaks off in the middle.
        await c.ok("POST", "/api/users", {"email": "b@example.com", "password": "correct horse"})
        b = Client(port); await b.ok("POST", "/api/login", {"email": "b@example.com", "password": "correct horse"})
        lone = attach(PNG + os.urandom(900000), "a.png", "image/png")
        async def odd(how):
            chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
            await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "look", "files": [lone[0]]})
            return chat, (await c.reply(chat, [lone], how))[0]
        async def stranger(name, body):
            s, _ = await b.call("", "", raw=b.feed(name, len(body)) + body); check(s == 404, f"nobody else can answer for the browser {s}")
            s, _ = await Client(port).call("", "", raw=b"POST /api/files/" + name.encode() + b" HTTP/1.1\r\ncontent-type: application/octet-stream\r\ncontent-length: 1\r\n\r\nx"); check(s == 401, "signed out: files are refused")
            s, _ = await c.call("", "", raw=c.feed(name, 3) + b"abc"); check(s == 404, "the size has to be right")
            return await c.give(name, body)
        _, got = await odd(stranger); check(sha(lone[1]) in got, "the right browser still can")
        async def breaks(name, body):
            r, w = await asyncio.open_connection("127.0.0.1", port)
            w.write(c.feed(name, len(body)) + body[:300000]); await w.drain(); await asyncio.sleep(.2); w.close()
        chat, got = await odd(breaks); check(not got, "a browser that breaks off gets no reply")
        got, _ = await c.reply(chat, [lone]); check(sha(lone[1]) in got, "and can simply ask again")
        check(tree() == stored, f"nothing about files is on the disk {set(tree()) - set(stored) or ''}")
        secret = lone[1][100:140]
        check(not any(secret in open(f, "rb").read() for f in tree() if "chattower" in f), "nor in the database")
        await stage("after all about files")

        # Projects: their files stay on the disk, and models read them.
        folder = f"{tmp}/files"
        async def upload(who, project, name, body, words=b""):
            raw = f"POST /api/projects/{project}/files?text={len(words)} HTTP/1.1\r\nhost: x\r\ncookie: {who.cookie}\r\ncontent-type: application/octet-stream\r\nx-file-name: {quote(name)}\r\ncontent-length: {len(body) + len(words)}\r\n\r\n".encode()
            s, out = await who.call("", "", raw=raw + body + words); return s, json.loads(out)
        project = (await c.ok("POST", "/api/projects", {"name": "Work", "instructions": "Always rhyme."}))["id"]
        check((await upload(c, project, "a.txt", b"x"))[1].get("error") == "files_off", "without file storage nothing can be stored")
        await c.ok("POST", "/api/settings", {"files": "1", "files_path": folder})
        await c.ok("POST", "/api/groups/1", {"name": "Everyone", "grants": []})
        own = (await b.ok("POST", "/api/projects", {"name": "Own", "instructions": ""}))["id"]
        check((await upload(b, own, "a.txt", b"x"))[0] == 403, "storing files has to be allowed")
        await c.ok("POST", "/api/groups/1", {"name": "Everyone", "grants": ["files", f"server:{first}"]})
        check((await upload(b, project, "a.txt", b"x"))[0] == 404, "nobody can add files to the project of somebody else")
        long = "".join(f"{i} שלום world, line {i}\n" for i in range(200000)); paper = b"%PDF-1.7 " + os.urandom(3 << 20)
        words = "\n\n".join(f"[Page {i}]\n" + ("The מחט is a needle 7777 here." if i == 42 else "Nothing to see. " * 100) for i in range(1, 400))
        t0 = time.time()
        sent = await asyncio.gather(upload(c, project, "long.txt", long.encode()), upload(c, project, "paper.pdf", paper, words.encode()), *[upload(c, project, "same.md", f"{i} needles ".encode() * 100000) for i in range(30)])
        check(all(s == 200 for s, _ in sent) and {f["name"] for _, f in sent} == {"long.txt", "paper.pdf", "same.md", *(f"same ({i}).md" for i in range(2, 31))}, f"32 files for a project, {time.time() - t0:.0f} s {[x for x in sent if x[0] != 200][:2] or ''}")
        for name, body, w, want in [("a.bin", b"a\0b", b"", "project_kind"), ("a.png", PNG, b"", "project_kind"), ("a.pdf", paper, b"", "project_kind"), ("a.pdf", b"no pdf", b"x", "project_kind"), ("a.txt", b"", b"", "file_empty"), ("a.txt", b"x" * ((20 << 20) + 1), b"", "file_too_large")]:
            s, out = await upload(c, project, name, body, w); check(out.get("error") == want, f"{name} is refused: {want} {s} {out}")
        r, w = await asyncio.open_connection("127.0.0.1", port)
        w.write(f"POST /api/projects/{project}/files HTTP/1.1\r\nhost: x\r\ncookie: {c.cookie}\r\ncontent-type: application/octet-stream\r\nx-file-name: half\r\ncontent-length: 900000\r\n\r\n".encode() + b"x" * 100000); await w.drain(); await asyncio.sleep(.3); w.close(); await asyncio.sleep(.3)
        listed = (await c.ok("GET", f"/api/projects/{project}"))["files"]
        check(len(listed) == 32 == len(os.listdir(folder)), f"only complete files stay {len(listed)} {len(os.listdir(folder))}")
        ids = {f["name"]: f["id"] for f in listed}
        check(all(os.stat(f"{folder}/{f}").st_mode & 0o77 == 0 for f in os.listdir(folder)), "other accounts can't read them")
        s, got = await c.call("GET", f"/api/files/{ids['paper.pdf']}"); check(s == 200 and got == paper, "a PDF comes back without the words that were stored with it")
        s, _ = await b.call("GET", f"/api/files/{ids['paper.pdf']}"); check(s == 404, "and only to its owner")
        # Half of them are in the chats of somebody who only uses the project, and all know its full memory.
        for n in range(100): await c.ok("POST", f"/api/projects/{project}/notes", {"text": f"Note {n}: " + "harbor " * 80})
        check((await c.call("POST", f"/api/projects/{project}/notes", {"text": "one more"}))[0] == 409, "the memory of a project has an end")
        check((await b.call("GET", f"/api/projects/{project}"))[0] == 404, "a project is private")
        await c.ok("POST", f"/api/projects/{project}/people", {"group": 1})
        check((await b.call("POST", f"/api/projects/{project}/notes", {"text": "x"}))[0] == 403 == (await upload(b, project, "a.txt", b"x"))[0], "people who only use a project can't change it")
        pages = await asyncio.gather(*[(b if i % 2 else c).ok("GET", f"/api/projects/{project}") for i in range(60)]); check(all(len(p["notes"]) == 100 and len(p["files"]) == 32 for p in pages), "60 people open its page at once")
        async def read(i):
            c = owner if i % 2 else b
            chat = (await c.ok("POST", "/api/chats", {"server_id": first, "project_id": project}))["id"]
            await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "read the files"})
            text, events = await c.reply(chat, [])
            whole, hits, wrong = json.loads(text)
            why = None if long.startswith(whole) and len(whole) > 1000 else same(whole, long[:len(whole)])
            if not re.match(r"\[\d+\] paper.pdf, page 42, from byte \d+\n.*\[Page 42\]\nThe מחט", hits, re.S): why = hits[:300]
            if "no file with this name" not in wrong: why = wrong
            sources = [s for e in events for s in e.get("ended", {}).get("sources", [])]
            if [s["n"] for s in sources] != list(range(1, len(sources) + 1)) or sources[1]["url"] != f"/api/files/{ids['paper.pdf']}": why = sources
            return why, len(whole)
        owner, t0 = c, time.time()
        res = await asyncio.gather(*[read(i) for i in range(60)], return_exceptions=True)
        bad = [r for r in res if isinstance(r, Exception) or r[0]]
        check(not bad, f"60 models reading and searching the files at once: {60 - len(bad)} correct, {time.time() - t0:.0f} s {bad[:2] or res[0]}")
        await stage("after the projects")
        await c.ok("DELETE", f"/api/files/{ids['long.txt']}"); check(len(os.listdir(folder)) == 31, "a deleted file is gone from the disk")
        await c.ok("DELETE", f"/api/projects/{project}"); check(not os.listdir(folder), "and so are all files of a deleted project")

        # Knowledge bases: for everyone who may use them, and searched by meaning.
        async def add(who, base, name, body):
            raw = f"POST /api/bases/{base}/files HTTP/1.1\r\nhost: x\r\ncookie: {who.cookie}\r\ncontent-type: application/octet-stream\r\nx-file-name: {quote(name)}\r\ncontent-length: {len(body)}\r\n\r\n".encode()
            return (await who.call("", "", raw=raw + body))[0]
        base = (await c.ok("POST", "/api/bases", {"name": "Animals", "description": "About pets", "groups": []}))["id"]
        check([(await b.call("GET", "/api/bases"))[0], await add(b, base, "x.md", b"x"), (await b.call("DELETE", f"/api/bases/{base}"))[0], (await b.call("GET", "/api/meaning"))[0]] == [403] * 4, "only admins change knowledge bases")
        await c.ok("POST", "/api/settings", {"embed_server": str(first), "embed_model": "old-name"})
        check((await c.ok("POST", "/api/meaning/test"))["numbers"] == 1024, "the embedding model is found, even if its name has changed")
        pages = [("This one talks of cats and nothing else. " if i == 3 else "picky " if i == 5 else "") + f"Text {i}. " * 9000 for i in range(12)]
        t0 = time.time()
        check(set(await asyncio.gather(*[add(c, base, f"doc {i}.md", t.encode()) for i, t in enumerate(pages)])) == {200}, "12 files for a knowledge base")
        doc = (await c.ok("GET", f"/api/bases/{base}/files"))["files"][0]
        check((await b.call("GET", f"/api/files/{doc['id']}"))[0] == 404 and not any(u["what"].startswith("base:") for u in await b.ok("GET", "/api/tools")), "they are only for the chosen groups")
        await c.ok("POST", f"/api/bases/{base}", {"name": "Animals", "description": "About pets", "groups": [1]})
        await c.ok("POST", "/api/groups/1", {"name": "Everyone", "grants": [f"base:{base}", f"server:{first}"]})
        check((await b.call("GET", f"/api/files/{doc['id']}"))[0] == 200 and any(u["what"] == f"base:{base}" for u in await b.ok("GET", "/api/tools")), "and others can be added")
        async def look(who, i):
            chat = (await who.ok("POST", "/api/chats", {"server_id": first}))["id"]
            await who.ok("POST", f"/api/chats/{chat}/messages", {"text": "look into the base"})
            text, events = await who.reply(chat, [])
            hits, whole = json.loads(text)
            return None if re.match(r"\[1\] Animals/doc 3.md, from byte 0\nThis one talks of cats", hits) and "Animals/doc 3.md, bytes 0 to" in whole else text[:800]
        c.server = first
        early = await asyncio.gather(*[c.talk(f"while it works {i}", "".join(f"while it works {i}:{n} " for n in range(100))) for i in range(30)])
        check(all(g for g, _, _ in early), f"chats go on while the files are prepared {[w for _, _, w in early if w][:2] or ''}")
        while (state := await c.ok("GET", "/api/meaning"))["done"] < state["files"] and not state["problem"] and time.time() < t0 + 120: await asyncio.sleep(.1)
        check(state["done"] == 12 == state["files"] and len(os.listdir(folder)) == 24, f"all files are prepared, {time.time() - t0:.0f} s {state}")
        t0 = time.time()
        res = await asyncio.gather(*[look((c, b)[i % 2], i) for i in range(60)], return_exceptions=True)
        bad = [r for r in res if r]
        check(not bad, f"60 models searching by meaning at once: {60 - len(bad)} correct, {time.time() - t0:.0f} s {bad[:2] or ''}")
        await stage("after the knowledge base")
        await c.ok("DELETE", f"/api/bases/{base}"); check(not os.listdir(folder), "a deleted knowledge base takes its files with it")
        await c.ok("POST", "/api/settings", {"embed_server": ""})

        # Memory, tasks, skills and helpers. A helper is a second conversation inside the first.
        await c.ok("POST", "/api/skills", {"name": "How to", "description": "For every job", "text": "Do it well. " * 300 + "End."})
        async def own(i):
            chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
            await c.ok("POST", f"/api/chats/{chat}/messages", {"text": f"mine {i}"})
            text, events = await c.reply(chat, [])
            sources = [s for e in events for s in e.get("ended", {}).get("sources", [])]
            return None if text == f"fine {i}" and [s["title"] for s in sources] == ["Page 3"] else f"{text[:600]} {sources[:3]}"
        t0 = time.time()
        res = await asyncio.gather(*[own(i) for i in range(90)], return_exceptions=True)
        bad = [r for r in res if r]
        check(not bad, f"90 models using the memory, tasks, a skill and a helper at once: {90 - len(bad)} correct, {time.time() - t0:.0f} s {bad[:2] or ''}")
        facts, jobs = (await c.ok("GET", "/api/memories"))["list"], await c.ok("GET", "/api/tasks")
        check(sorted(f["text"] for f in facts) == sorted(f"Fact {i}" for i in range(90)) and sorted(t["title"] for t in jobs) == sorted(f"Job {i}" for i in range(90)), f"everything was saved once {len(facts)} {len(jobs)}")
        check(not (await b.ok("GET", "/api/memories"))["list"] and not await b.ok("GET", "/api/tasks"), "and others don't see it")
        await stage("after the helpers")

        # Pictures and videos, which pass from the image server to the browser, and back when one gets changed.
        await c.ok("POST", "/api/settings", {"image_url": f"https://localhost:{up}/studio", "image_key": "secret"})
        can = await c.ok("POST", "/api/image-test"); check(can == {"image": True, "edit": True, "video": True}, f"the image server is understood {can}")
        stored = tree()
        async def paint(n):
            chat, have = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"], []
            video = n % 10 == 5
            for what in ["paint"] if video else ["paint", "change"]:
                number = f" {have[-1][0]['id'] % 100000}" if have else ""
                await c.ok("POST", f"/api/chats/{chat}/messages", {"text": f"{what} {n}{number}"})
                text, events = await c.reply(chat, have)
                data = []
                for e in events:
                    if "piece" in e: data = data + [e["piece"]] if e["piece"] else []
                meta, data = next(e["ended"]["made"] for e in events if "made" in e.get("ended", {})) if "is ready" in text else {}, base64.b64decode("".join(data), validate=True)
                if data != made("vid_gen" if video else "img_gen", f"{what} {n}") or meta["size"] != len(data) or meta["mime"] != ("video/webm" if video else "image/png") or f" {meta['id'] % 100000}." not in text: return f"{what} {n}: {text[:300]}, {len(data)} bytes, {meta}"
                if not any(e.get("progress") == {"part": .25} for e in events): return f"{what} {n}: no progress"
                have.append((meta, data, b""))
        t0 = time.time()
        res = await asyncio.gather(*[paint(i) for i in range(60)], c.talk("between pictures", "".join(f"between pictures:{n} " for n in range(100))), return_exceptions=True)
        bad = [r for r in res[:-1] if r]
        check(not bad, f"60 people making pictures and videos, and changing the pictures: {60 - len(bad)} correct, {time.time() - t0:.0f} s {bad[:2] or ''}")
        check(not isinstance(res[-1], Exception) and res[-1][0], f"and a chat works meanwhile {res[-1] if isinstance(res[-1], Exception) else res[-1][2] or ''}")
        check(tree() == stored, "no picture is stored on the server")
        await stage("after the pictures")

        # Speech, which passes from the browser to the speech server.
        await c.ok("POST", "/api/settings", {"speech_kind": "openai", "speech_url": f"https://localhost:{up}/ears/v1", "speech_key": "secret", "speech_model": "some model"})
        await c.ok("POST", "/api/speech-test")
        async def speak(n):
            sound = bytes(44) + n.to_bytes(4, "little") + random.Random(n).randbytes(19 << 20 if n == 99 else 3 << 20)
            sound = b"RIFF" + sound[4:8] + b"WAVE" + sound[12:]
            text, _ = await c.stream("/api/speech", {"size": len(sound)}, [({"id": 0}, sound, b"")])
            return None if text == f"heard {n} {sha(sound)}" else f"{n}: {text[:200]}"
        t0 = time.time()
        res = await asyncio.gather(*[speak(i) for i in range(100, 99 - 60, -1)], c.talk("between words", "".join(f"between words:{n} " for n in range(100))), return_exceptions=True)
        bad = [r for r in res[:-1] if r]
        check(not bad, f"61 people speaking at once: {61 - len(bad)} correct, {time.time() - t0:.0f} s {bad[:2] or ''}")
        check(not isinstance(res[-1], Exception) and res[-1][0], f"and a chat works meanwhile {res[-1] if isinstance(res[-1], Exception) else res[-1][2] or ''}")
        check(all(heard.get(n) == 1 for n in range(40, 101)) and tree() == stored, "every recording was heard once, and none is stored")
        try: await c.stream("/api/speech", {"size": 100}, [({"id": 0}, b"x" * 100, b"")]); check(False, "something else than sound is refused")
        except RuntimeError as e: check("file_kind" in str(e), f"something else than sound is refused {e}")
        s, _ = await c.call("POST", "/api/speech", {"size": 30 << 20}); check(s == 413, f"very long recordings are refused {s}")
        await stage("after speech")

        # Messages for admins: people make accounts, one of them uses up the month, and a server is away.
        await c.ok("POST", "/api/settings", {"hook_url": f"https://localhost:{up}/hook", "hook_about": "account,limit,server", "sign_up": "1"})
        await c.ok("POST", "/api/hook-test")
        away = (await c.ok("POST", "/api/servers", {"name": "gone away", "kind": "openai", "base_url": "http://127.0.0.1:9"}))["id"]
        async def join(i):
            n = Client(port)
            await n.ok("POST", "/api/signup", {"email": f"new{i}@x.y", "password": f"password of {i}"})
            return n
        new = await asyncio.gather(*[join(i) for i in range(15)])
        chat = (await c.ok("POST", "/api/chats", {"server_id": away}))["id"]
        for i in range(2):
            await c.ok("POST", f"/api/chats/{chat}/messages", {"text": "anyone there?"})
            try: await c.reply(chat, [])
            except Exception: pass
        await c.ok("DELETE", f"/api/servers/{away}")
        for _ in range(100):
            if len(HOOKED) >= 17: break
            await asyncio.sleep(0.1)
        got = sorted((h["event"], h.get("user", h.get("server", ""))) for h in HOOKED)
        check(got == sorted([("test", ""), ("server", "gone away")] + [("account", f"new{i}@x.y") for i in range(15)]), f"messages for admins: {len(got)} arrived {'' if len(got) == 17 else got}")
        await c.ok("POST", "/api/settings", {"hook_url": "", "hook_about": "", "sign_up": "0"})
        await stage("after messages for admins")

        # Signing in somewhere else: many at once, twice each, and the second time they have an account.
        sso = (await c.ok("POST", "/api/sso-servers", {"name": "One", "kind": "oidc", "address": f"https://localhost:{up}/idp", "client_id": "chat+tower", "secret": "s/ecret", "joins": True, "domains": "one.example"}))["id"]
        async def enter(i):
            ids = []
            for _ in range(2):
                n = Client(port)
                url = (await n.ok("POST", f"/api/sso/{sso}", {"origin": f"http://localhost:{port}"}))["url"]
                q = dict(x.split("=", 1) for x in url.split("?")[1].split("&"))
                code = url64(json.dumps({"nonce": q["nonce"], "challenge": q["code_challenge"], "sub": f"person{i}"}).encode())
                status, out = await n.call("GET", f"/api/sso/callback?code={code}&state={q['state']}")
                if status != 302: return f"{status} {out[:200]}"
                ids.append((await n.ok("GET", "/api/status"))["user"])
            return None if ids[0] and ids[0]["email"] == f"person{i}@one.example" and ids[0] == ids[1] else str(ids)
        bad = [r for r in await asyncio.gather(*[enter(i) for i in range(40)]) if r]
        check(not bad, f"40 people sign in with another service, twice: {40 - len(bad)} correct {str(bad[:2] or '')[:600]}")
        await c.ok("DELETE", f"/api/sso-servers/{sso}")
        await stage("after single sign-on")

        # Many people connect a large calendar of another server at the same time, look at it and add something, while somebody chats.
        shelf = (await c.ok("POST", "/api/calendar-servers", {"name": "Dates", "url": f"https://localhost:{up}/cal/"}))["id"]
        async def plan(i):
            await c.ok("POST", "/api/users", {"email": f"plan{i}@x.y", "password": f"password of {i}", "admin": False})
            n = Client(port)
            await n.ok("POST", "/api/login", {"email": f"plan{i}@x.y", "password": f"password of {i}"})
            await n.ok("POST", "/api/zone", {"zone": "Asia/Jerusalem"})
            await n.ok("POST", "/api/calendar/accounts", {"server": shelf, "username": f"plan{i}", "password": "x"})
            while (await n.ok("POST", "/api/calendar/sync"))["more"]: pass
            async def year():
                found = []
                for a, b in (("2030-01-01", "2030-04-01"), ("2030-04-01", "2030-07-01"), ("2030-07-01", "2030-10-01"), ("2030-10-01", "2031-01-01")):
                    after = ""
                    while after is not None:
                        m = await n.ok("GET", f"/api/calendar?from={a}&to={b}{after and '&after=' + after}")
                        found += [e["at"]["title"] for e in m["events"]]; after = m["next"]
                return found, m
            before, m = await year()
            own = next(x["id"] for x in m["calendars"] if x["account"])
            await n.ok("POST", "/api/calendar/events", {"calendar": own, "title": f"Added by {i}", "start": "2030-05-05T10:00", "end": "2030-05-05T11:00"})
            after, _ = await year()
            right = len(set(before)) == MEETINGS and all(t.startswith(f"plan{i} meets") for t in before) and sorted(after) == sorted(before + [f"Added by {i}"]) and len(PUT[f"plan{i}"]) == 1
            return None if right and not m["accounts"][0]["error"] else f"{len(set(before))} {len(after)} {m['accounts']}"
        t0 = time.time()
        res = await asyncio.gather(*[plan(i) for i in range(12)], c.talk("busy", "".join(f"busy:{n} " for n in range(100))), return_exceptions=True)
        bad = [r for r in res[:-1] if r]
        check(not bad, f"12 people connect a calendar with {MEETINGS} events each: {12 - len(bad)} correct, {time.time() - t0:.0f} s {str(bad[:2] or '')[:600]}")
        check(not isinstance(res[-1], Exception) and res[-1][0], f"and a chat works meanwhile {res[-1] if isinstance(res[-1], Exception) else res[-1][2] or ''}")
        await c.ok("DELETE", f"/api/calendar-servers/{shelf}")
        await stage("after calendars")

        # A shared chat: many people without an account read it, some of them never finish, and others comment.
        c.server = first
        await c.ok("POST", "/api/settings", {"public_links": "1"})
        chat = (await c.ok("POST", "/api/chats", {"server_id": first}))["id"]
        words = ("shared words " * 100).strip()
        await c.ok("POST", f"/api/chats/{chat}/messages", {"text": words})
        said, _ = await c.reply(chat, [])
        link = (await c.ok("POST", f"/api/chats/{chat}/share", {"public": True, "newest": True}))["id"]
        stuck = [await asyncio.open_connection("127.0.0.1", port, limit=1024) for _ in range(50)]
        for _, w in stuck: w.write(f"GET /api/shared/{link}/messages HTTP/1.1\r\nhost: x\r\n\r\n".encode())
        async def read(_):
            status, out = await Client(port).call("GET", f"/api/shared/{link}/messages")
            if status != 200: return f"{status} {out[:100]}"
            texts = [m[2] for m in flat(json.loads(out))]
            return None if said and texts == [words, said] else f"{[len(t) for t in texts]}"
        async def remark(i): await b.ok("POST", f"/api/shared/{link}/comments", {"message": first_message, "text": f"remark {i}"})
        first_message = (await b.ok("GET", f"/api/shared/{link}/messages"))[0]["id"]
        t0 = time.time()
        res = await asyncio.gather(*[read(i) for i in range(300)], *[remark(i) for i in range(100)], c.talk("meanwhile", "".join(f"meanwhile:{n} " for n in range(100))), return_exceptions=True)
        bad = [r for r in res[:-1] if r]
        check(not bad, f"300 strangers read a shared chat of {len(said) // 1000} KB while 100 comments arrive: {400 - len(bad)} fine, {time.time() - t0:.0f} s {bad[:2] or ''}")
        check(not isinstance(res[-1], Exception) and res[-1][0], f"and a chat works meanwhile {res[-1] if isinstance(res[-1], Exception) else res[-1][2] or ''}")
        for _, w in stuck: w.close()
        got = await c.ok("GET", f"/api/shared/{link}/comments")
        check(sorted(x["text"] for x in got) == sorted(f"remark {i}" for i in range(100)), f"every comment was saved once {len(got)}")
        s, _ = await Client(port).call("GET", f"/api/shared/{link}/comments"); check(s in (401, 404), f"strangers don't see the comments {s}")
        await stage("after sharing")

        # Connections that send nothing, or half a request, while others work.
        idle = [await asyncio.open_connection("127.0.0.1", port) for _ in range(400)]
        for i, (_, w) in enumerate(idle):
            if i % 2: w.write(b"POST /api/login HTTP/1.1\r\ncontent-type: application/json\r\ncontent-length: 4000\r\n\r\n{")
        good, _, why = await c.talk("still here", "".join(f"still here:{n} " for n in range(100)))
        check(good, f"a chat works while 400 stuck connections are open {why or ''}")
        for _, w in idle: w.close()

        rnd = random.Random(1)
        junk = [b"\0" * 9000, b"GET / HTTP/9.9\r\n\r\n", b"GET /" + b"a" * 20000 + b" HTTP/1.1\r\n\r\n", b"A: " * 9000, b"GET / HTTP/1.1\r\n" + b"a: b\r\n" * 500 + b"\r\n",
                b"POST /api/login HTTP/1.1\r\ncontent-type: application/json\r\ncontent-length: 5\r\n\r\n[[[[[", b"POST /api/login HTTP/1.1\r\ncontent-type: application/json\r\ncontent-length: 4000\r\n\r\n" + b"[" * 4000,
                *[rnd.randbytes(rnd.randint(1, 3000)) + b"\r\n\r\n" for _ in range(500)]]
        answers = []
        for j in junk:
            try: answers.append((await asyncio.wait_for(c.call("", "", raw=j), 40))[0])
            except ConnectionError: answers.append(0)
        check(all(a == 0 or 400 <= a < 500 for a in answers), f"{len(junk)} broken requests refused, answers: {sorted(set(answers))}")
        for path in ["/api/chats", "/api/servers", "/api/tools", "/api/tool-servers", "/api/memory", f"/api/chats/{chat}/messages"]:
            s, _ = await Client(port).call("GET", path); check(s == 401, f"signed out: {path} is refused")
        await stage("end")
        m = await c.ok("GET", "/api/memory")
        print(f"pool: {m['pool_peak_kb']} of {m['pool_size_kb']} KB at most, {m['pool_kb']} KB now; SQLite: {m['sqlite_peak_kb']} KB at most")
    except Exception as e: check(False, f"{type(e).__name__}: {e}" + (f" (the server ended with code {p.returncode})" if p.poll() is not None else ""))
    finally:
        p.terminate(); p.wait(); fake.close()
        if limited: print("highest total counted by Linux, in KB: " + ", ".join(f"{k} {v // 1024}" for k, v in most.items()))
        # The app says that it stops because it was asked to; nothing else is expected.
        log.seek(0); errors = [l.strip() for l in log if not l.startswith("listening") and l.strip() != "stopping: SIGTERM"]
        check(not errors, f"no errors in the server log {errors[:5] or ''}")


resource.setrlimit(resource.RLIMIT_NOFILE, (min(8192, resource.getrlimit(resource.RLIMIT_NOFILE)[1]),) * 2)
# Next to the binary, because /tmp is often RAM and would count as the app's memory.
# On the disk: /tmp is often kept in memory, and Linux would count the database there as memory of the app.
disk = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "target")
os.makedirs(disk, exist_ok=True)
with tempfile.TemporaryDirectory(dir=disk) as tmp: asyncio.run(main(tmp))
print("\nFAILED: " + "; ".join(problems) if problems else "\nAll good.")
sys.exit(bool(problems))
