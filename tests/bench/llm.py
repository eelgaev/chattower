# A stand-in OpenAI-style LLM for the benchmark, so the model isn't what gets measured.
# Every chat completion streams the same reply: TOKENS tokens at RATE tokens per second, then usage.
# Usage: python3 llm.py PORT [MODEL] [TOKENS] [RATE] [HOST]
import asyncio, json, sys, time

PORT = int(sys.argv[1])
MODEL = sys.argv[2] if len(sys.argv) > 2 else "bench"
TOKENS = int(sys.argv[3]) if len(sys.argv) > 3 else 300
RATE = float(sys.argv[4]) if len(sys.argv) > 4 else 50.0
HOST = sys.argv[5] if len(sys.argv) > 5 else "127.0.0.1"
WORDS = "the quick brown fox jumps over a lazy dog while seven small birds sing".split()
STATS = {"requests": 0, "streams": 0, "open": 0, "most_open": 0}


def chunk(cid, delta, finish=None):
    return {"id": cid, "object": "chat.completion.chunk", "created": int(time.time()), "model": MODEL,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}


async def serve(r, w):
    try:
        while True:
            try:
                head = (await r.readuntil(b"\r\n\r\n")).decode("latin-1")
            except (asyncio.IncompleteReadError, ConnectionError):
                return
            STATS["requests"] += 1
            lines = head.split("\r\n")
            method, path = lines[0].split(" ")[:2]
            n = next((int(l.split(":", 1)[1]) for l in lines if l.lower().startswith("content-length:")), 0)
            body = await r.readexactly(n) if n else b""

            def reply(b, status="200 OK"):
                w.write(b"HTTP/1.1 %s\r\ncontent-type: application/json\r\ncontent-length: %d\r\n\r\n" % (status.encode(), len(b)) + b)

            if method == "GET" and path.rstrip("/").endswith("/models"):
                reply(json.dumps({"object": "list", "data": [{"id": MODEL, "object": "model", "created": 0, "owned_by": "bench", "max_model_len": 32768}]}).encode())
                await w.drain()
                continue
            if not (method == "POST" and path.rstrip("/").endswith("/chat/completions")):
                reply(b'{"error":{"message":"not found"}}', "404 Not Found")
                await w.drain()
                continue
            q = json.loads(body or b"{}")
            cid = "chatcmpl-%d" % STATS["requests"]
            usage = {"prompt_tokens": 40, "completion_tokens": TOKENS, "total_tokens": 40 + TOKENS}
            if not q.get("stream"):
                await asyncio.sleep(TOKENS / RATE)
                text = " ".join(WORDS[i % len(WORDS)] for i in range(TOKENS))
                reply(json.dumps({"id": cid, "object": "chat.completion", "created": int(time.time()), "model": MODEL,
                                  "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
                                  "usage": usage}).encode())
                await w.drain()
                continue
            STATS["streams"] += 1
            STATS["open"] += 1
            STATS["most_open"] = max(STATS["most_open"], STATS["open"])
            try:
                w.write(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n")
                send = lambda d: w.write(b"data: " + json.dumps(d).encode() + b"\n\n")
                send(chunk(cid, {"role": "assistant", "content": ""}))
                start = time.monotonic()
                for i in range(TOKENS):
                    # Paced against the clock, so slow wake-ups don't add up.
                    wait = start + (i + 1) / RATE - time.monotonic()
                    if wait > 0:
                        await asyncio.sleep(wait)
                    send(chunk(cid, {"content": ("" if i == 0 else " ") + WORDS[i % len(WORDS)]}))
                    await w.drain()
                send(chunk(cid, {}, "stop"))
                send({"id": cid, "object": "chat.completion.chunk", "created": int(time.time()), "model": MODEL, "choices": [], "usage": usage})
                w.write(b"data: [DONE]\n\n")
                await w.drain()
            finally:
                STATS["open"] -= 1
            return
    except (ConnectionError, asyncio.IncompleteReadError):
        pass
    finally:
        w.close()


async def report():
    while True:
        await asyncio.sleep(10)
        print(json.dumps(STATS), flush=True)


async def main():
    s = await asyncio.start_server(serve, HOST, PORT, backlog=1024)
    asyncio.create_task(report())
    print(f"listening on {PORT}: {TOKENS} tokens at {RATE}/s", flush=True)
    async with s:
        await s.serve_forever()

asyncio.run(main())
