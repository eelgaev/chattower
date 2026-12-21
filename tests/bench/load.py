# Load client: N streaming chats at once against an OpenAI-style /chat/completions endpoint.
# Each worker sends a fresh one-message conversation, reads the stream to the end, and starts the next
# one until the time is up; requests that are under way then finish. A 429 waits Retry-After and tries
# again, as OpenAI's libraries do, and is counted.
# Usage: python3 load.py URL KEY MODEL CONCURRENCY SECONDS OUT.json
import asyncio, json, sys, time, statistics, aiohttp

URL, KEY, MODEL = sys.argv[1], sys.argv[2], sys.argv[3]
N, SECONDS, OUT = int(sys.argv[4]), float(sys.argv[5]), sys.argv[6]
TIMEOUT = 600


async def one(s, wid, seq, res):
    body = {"model": MODEL, "stream": True, "stream_options": {"include_usage": True},
            "messages": [{"role": "user", "content": f"Benchmark worker {wid} message {seq}: tell me a short story."}]}
    t0 = time.monotonic()
    first, pieces, done, err = None, 0, False, None
    try:
        async with s.post(URL, json=body, headers={"Authorization": f"Bearer {KEY}"}) as r:
            if r.status == 429:
                res["busy"] += 1
                await r.read()
                return float(r.headers.get("retry-after", "5"))
            if r.status != 200:
                err = f"http_{r.status}"
                res["errors"].append((err, (await r.text())[:200]))
            else:
                buf = b""
                async for data in r.content.iter_any():
                    buf += data
                    while b"\n\n" in buf:
                        ev, buf = buf.split(b"\n\n", 1)
                        for line in ev.split(b"\n"):
                            if not line.startswith(b"data:"):
                                continue
                            p = line[5:].strip()
                            if p == b"[DONE]":
                                done = True
                                continue
                            try:
                                j = json.loads(p)
                            except ValueError:
                                continue
                            if "error" in j:
                                err = "stream_error"
                                res["errors"].append((err, json.dumps(j)[:200]))
                            for c in j.get("choices") or []:
                                t = (c.get("delta") or {}).get("content")
                                if t:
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


async def worker(s, wid, end, res):
    seq = 0
    while time.monotonic() < end:
        wait = await one(s, wid, seq, res)
        seq += 1
        if wait:
            await asyncio.sleep(wait)


def pct(v, q):
    if not v:
        return None
    v = sorted(v)
    return v[min(len(v) - 1, int(round(q * (len(v) - 1))))]


async def main():
    res = {"ok": 0, "failed": 0, "busy": 0, "ttft": [], "total": [], "pieces": [], "errors": []}
    conn = aiohttp.TCPConnector(limit=0, force_close=True)
    async with aiohttp.ClientSession(connector=conn, timeout=aiohttp.ClientTimeout(total=TIMEOUT)) as s:
        t0 = time.monotonic()
        end = t0 + SECONDS
        await asyncio.gather(*(worker(s, i, end, res) for i in range(N)))
        wall = time.monotonic() - t0
    errs = {}
    for e, _ in res["errors"]:
        errs[e] = errs.get(e, 0) + 1
    out = {"concurrency": N, "seconds": SECONDS, "wall": round(wall, 2), "completed": res["ok"], "failed": res["failed"],
           "busy_429": res["busy"], "error_kinds": errs, "error_samples": res["errors"][:5],
           "ttft_median": pct(res["ttft"], .5), "ttft_p95": pct(res["ttft"], .95), "ttft_max": max(res["ttft"], default=None),
           "reply_median": pct(res["total"], .5), "reply_p95": pct(res["total"], .95),
           "pieces_median": statistics.median(res["pieces"]) if res["pieces"] else None}
    json.dump(out, open(OUT, "w"), indent=1)
    print(json.dumps({k: v for k, v in out.items() if k != "error_samples"}))

asyncio.run(main())
