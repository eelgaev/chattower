# Load client for LibreChat, which has no plain OpenAI-style chat endpoint: N streaming chats at once
# through the two requests its web page makes for a new conversation (read from the v0.8.9 source):
#   POST /api/agents/chat/<endpoint>  starts a generation job and answers {streamId, ...}
#   GET  /api/agents/chat/stream/<streamId>  streams the job's events (SSE) until a `final` event
# Each worker is its own user: EMAIL for the first, then EMAIL with 2, 3, ... before the @ (bench.py
# registers them). It signs in with email and password, as the page does, and sends the bearer token.
# Like load.py: each worker starts a new conversation, reads the stream to the end and starts the next
# one until the time is up. A 429, or a 503 with code SERVER_NOT_READY (LibreChat's answer when a user
# starts too many chats a minute), waits Retry-After and tries again, as the web page does, and is counted.
# It prints "ready" once signed in and waits for a line on stdin before it starts (bench.py measures
# from then on); run it by hand with: echo | python3 load_librechat.py ...
# Usage: python3 load_librechat.py BASE EMAIL:PASSWORD ENDPOINT/MODEL CONCURRENCY SECONDS OUT.json
import asyncio, json, sys, time, statistics, uuid, aiohttp

BASE, CREDS, TARGET = sys.argv[1].rstrip("/"), sys.argv[2], sys.argv[3]
N, SECONDS, OUT = int(sys.argv[4]), float(sys.argv[5]), sys.argv[6]
EMAIL, PASSWORD = CREDS.split(":", 1)
ENDPOINT, MODEL = TARGET.split("/", 1)
TIMEOUT = 600
NO_PARENT = "00000000-0000-0000-0000-000000000000"
# LibreChat answers "Illegal request" to chat requests whose User-Agent isn't a browser's.
UA = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"
PROTO = {"X-LibreChat-Generation-Protocol": "2"}


def text_of(ev):
    """The text a stream event adds to the reply, if any."""
    if ev.get("event") != "on_message_delta":
        return ""
    parts = ((ev.get("data") or {}).get("delta") or {}).get("content") or []
    return "".join(p.get("text") or "" for p in parts if isinstance(p, dict) and p.get("type") == "text")


async def one(s, hdr, wid, seq, res):
    body = {"text": f"Benchmark worker {wid} message {seq}: tell me a short story.", "sender": "User",
            "clientTimestamp": time.strftime("%Y-%m-%dT%H:%M:%S"), "isCreatedByUser": True,
            "parentMessageId": NO_PARENT, "conversationId": None, "messageId": str(uuid.uuid4()), "error": False,
            "endpoint": ENDPOINT, "endpointType": "custom", "model": MODEL, "key": None, "isTemporary": False,
            "isContinued": False, "isRegenerate": False, "timezone": "UTC", "clientRequestId": str(uuid.uuid4())}
    t0 = time.monotonic()
    first, pieces, done, err = None, 0, False, None
    try:
        async with s.post(f"{BASE}/api/agents/chat/{ENDPOINT}", json=body, headers={**hdr, **PROTO}) as r:
            txt = await r.text()
            if r.status == 429 or (r.status == 503 and "SERVER_NOT_READY" in txt):
                res["busy"] += 1
                res["busy_kinds"][r.status] = res["busy_kinds"].get(r.status, 0) + 1
                return min(float(r.headers.get("retry-after", "5")), 30.0)
            if r.status != 200:
                err = f"start_http_{r.status}"
                res["errors"].append((err, txt[:300]))
                stream_id = None
            else:
                stream_id = json.loads(txt).get("streamId")
                if not stream_id:
                    err = "no_stream_id"
                    res["errors"].append((err, txt[:300]))
        if stream_id:
            async with s.get(f"{BASE}/api/agents/chat/stream/{stream_id}", headers={**hdr, **PROTO}) as r:
                if r.status != 200:
                    err = f"stream_http_{r.status}"
                    res["errors"].append((err, (await r.text())[:300]))
                else:
                    buf, name = b"", None
                    async for data in r.content.iter_any():
                        buf += data
                        while b"\n\n" in buf:
                            ev, buf = buf.split(b"\n\n", 1)
                            name, payload = "message", b""
                            for line in ev.split(b"\n"):
                                if line.startswith(b"event:"):
                                    name = line[6:].strip().decode()
                                elif line.startswith(b"data:"):
                                    payload += line[5:].strip()
                            if not payload:
                                continue
                            try:
                                j = json.loads(payload)
                            except ValueError:
                                continue
                            if name == "error" or (isinstance(j, dict) and j.get("error")):
                                err = "stream_error"
                                res["errors"].append((err, json.dumps(j)[:300]))
                                continue
                            if not isinstance(j, dict):
                                continue
                            if j.get("final"):
                                done = True
                                continue
                            if text_of(j):
                                pieces += 1
                                if first is None:
                                    first = time.monotonic() - t0
    except Exception as e:  # connection reset, timeout
        err = type(e).__name__
        res["errors"].append((err, str(e)[:200]))
    total = time.monotonic() - t0
    if done and not err and pieces > 0:
        res["ok"] += 1
        res["ttft"].append(first)
        res["total"].append(total)
        res["pieces"].append(pieces)
    else:
        res["failed"] += 1
        if not err:
            res["errors"].append(("incomplete", f"pieces={pieces} done={done}"))
    return 0.0


async def login(s, email):
    async with s.post(f"{BASE}/api/auth/login", json={"email": email, "password": PASSWORD}, headers={"User-Agent": UA}) as r:
        if r.status != 200:
            raise SystemExit(f"login failed for {email}: {r.status} {(await r.text())[:300]}")
        token = (await r.json())["token"]
    return {"Authorization": f"Bearer {token}", "User-Agent": UA}


async def worker(s, hdr, wid, end, res):
    seq = 0
    while time.monotonic() < end:
        wait = await one(s, hdr, wid, seq, res)
        seq += 1
        if wait:
            await asyncio.sleep(wait)


def pct(v, q):
    if not v:
        return None
    v = sorted(v)
    return v[min(len(v) - 1, int(round(q * (len(v) - 1))))]


async def main():
    res = {"ok": 0, "failed": 0, "busy": 0, "busy_kinds": {}, "ttft": [], "total": [], "pieces": [], "errors": []}
    conn = aiohttp.TCPConnector(limit=0, force_close=True)
    async with aiohttp.ClientSession(connector=conn, timeout=aiohttp.ClientTimeout(total=TIMEOUT)) as s:
        # Signed in before the clock starts, so the logins don't count against the run.
        hdrs = await asyncio.gather(*(login(s, EMAIL if i == 0 else EMAIL.replace("@", f"{i + 1}@")) for i in range(N)))
        # bench.py starts measuring here, then answers.
        print("ready", flush=True)
        await asyncio.get_running_loop().run_in_executor(None, sys.stdin.readline)
        t0 = time.monotonic()
        end = t0 + SECONDS
        await asyncio.gather(*(worker(s, hdrs[i], i, end, res) for i in range(N)))
        wall = time.monotonic() - t0
    errs = {}
    for e, _ in res["errors"]:
        errs[e] = errs.get(e, 0) + 1
    out = {"concurrency": N, "seconds": SECONDS, "wall": round(wall, 2), "completed": res["ok"], "failed": res["failed"],
           "busy_429": res["busy"], "busy_kinds": res["busy_kinds"], "error_kinds": errs, "error_samples": res["errors"][:5],
           "ttft_median": pct(res["ttft"], .5), "ttft_p95": pct(res["ttft"], .95), "ttft_max": max(res["ttft"], default=None),
           "reply_median": pct(res["total"], .5), "reply_p95": pct(res["total"], .95),
           "pieces_median": statistics.median(res["pieces"]) if res["pieces"] else None}
    json.dump(out, open(OUT, "w"), indent=1)
    print(json.dumps({k: v for k, v in out.items() if k != "error_samples"}))

asyncio.run(main())
