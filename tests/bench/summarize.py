# Gathers raw/<app>.json and the machine into results.json, and prints the results table.
# An app without a raw/<app>.json keeps what results.json already has for it, so one app can be rerun.
import json, os, platform, re, statistics, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))


def sh(*a):
    try:
        return subprocess.run(a, capture_output=True, text=True).stdout.strip()
    except OSError:
        return ""


def machine():
    cpu = next((l.split(":", 1)[1].strip() for l in open("/proc/cpuinfo") if l.startswith("model name")), platform.processor())
    mem = int(next(l.split()[1] for l in open("/proc/meminfo") if l.startswith("MemTotal"))) * 1024
    return {"cpu": cpu, "logical_cpus": os.cpu_count(), "ram_bytes": mem, "kernel": platform.release(),
            "os": next((l.split("=", 1)[1].strip().strip('"') for l in open("/etc/os-release") if l.startswith("PRETTY_NAME")), ""),
            "podman": sh("podman", "--version"), "python": platform.python_version(),
            "network": "rootless Podman, pasta; -p 127.0.0.1:PORT; the LLM reached through pasta -T 18900"}


def level_summary(runs):
    """Per concurrency: every repeat's numbers, and the spread."""
    out = {}
    for n in sorted({r["concurrency"] for r in runs}):
        rs = [r for r in runs if r["concurrency"] == n]
        f = lambda k: [r[k] for r in rs]
        out[n] = {
            "runs": len(rs),
            "completed": f("completed"), "failed": f("failed"), "busy_429": f("busy_429"),
            "peak_memory": f("peak_memory"), "peak_memory_max": max(f("peak_memory")),
            "cpu_seconds_per_reply": f("cpu_seconds_per_reply"),
            "cpu_seconds_per_reply_mean": statistics.mean(x for x in f("cpu_seconds_per_reply") if x is not None) if any(x is not None for x in f("cpu_seconds_per_reply")) else None,
            "cpu_percent_of_one_core": f("cpu_percent_of_one_core"),
            "ttft_median": f("ttft_median"), "ttft_p95": f("ttft_p95"),
            "reply_median": f("reply_median"),
        }
    return out


def image(ref):
    f = sh("podman", "image", "inspect", ref, "--format", "{{.Id}}|{{json .RepoDigests}}|{{.Size}}|{{.Created}}").split("|")
    if len(f) < 4:
        return {"image": ref}
    return {"image": ref, "id": f[0], "repo_digests": json.loads(f[1]), "size_bytes": int(f[2]), "created": f[3]}


def owui_version():
    """The version in Open WebUI's package.json, read from the image without starting it."""
    ref = "ghcr.io/open-webui/open-webui:main"
    out = sh("podman", "unshare", "sh", "-c", f'm=$(podman image mount {ref}) && grep -m1 \'"version"\' "$m/app/package.json"; podman image unmount {ref} >/dev/null')
    m = re.search(r'"version":\s*"([^"]+)"', out)
    return m.group(1) if m else ""


def main():
    old = {}
    if os.path.exists(os.path.join(HERE, "results.json")):
        old = json.load(open(os.path.join(HERE, "results.json"))).get("apps", {})
    apps = {}
    for app in ("chattower", "chattower-8m-container", "openwebui", "librechat-minimal", "librechat", "chattower-64m"):
        p = os.path.join(HERE, "raw", f"{app}.json")
        if os.path.exists(p):
            r = json.load(open(p))
            r["by_concurrency"] = level_summary(r.get("load", []))
            apps[app] = r
        elif app in old:
            apps[app] = old[app]
    version = next((m.group(1) for l in open(os.path.join(SRC, "Cargo.toml")) if (m := re.match(r'version\s*=\s*"(.+)"', l))), "?")
    owui = sh("podman", "image", "inspect", "ghcr.io/open-webui/open-webui:main", "--format", "{{index .Labels \"org.opencontainers.image.revision\"}} {{index .Labels \"org.opencontainers.image.created\"}}").split()
    sys.path.insert(0, HERE)
    import bench
    res = {
        "date": time.strftime("%Y-%m-%d"),
        "machine": machine(),
        "versions": {"chattower": {"version": version, "image": "localhost/chattower-bench:latest", "built_from": "this repository"},
                     "openwebui": {"version": owui_version(), "image": "ghcr.io/open-webui/open-webui:main", "revision": owui[0] if owui else "",
                                   "created": owui[1] if len(owui) > 1 else "",
                                   "note": "package.json says 0.14.3; the image is main at this revision, one commit after the v0.14.3 tag (pyodide-lock.json only)"},
                     "librechat": {"version": bench.LC_TAG, "release": f"https://github.com/LibreChat-AI/LibreChat/releases/tag/{bench.LC_TAG}",
                                   "release_date": "2026-11-17", "compose": f"docker-compose.yml at {bench.LC_TAG}",
                                   "images": {k: image(v) for k, v in bench.LC_IMAGES.items()}}},
        "stand_in_llm": {"reply_tokens": 300, "tokens_per_second": 50, "script": "llm.py"},
        "method": {"seconds_per_level": 60, "levels": bench.LEVELS, "repeats": 2,
                   "levels_note": "chattower and openwebui were also run at 50 and 100 chats on 2026-12-21; those runs stay in their by_concurrency but are left out of the doc",
                   "idle": "60 s sampled at 1 Hz after a restart and 120 s of settling; median",
                   "peak": "memory.peak of the container cgroup, reset per run (per-fd write)",
                   "cpu": "cpu.stat usage_usec of the container cgroup over the run, including the drain of the last replies"},
        "apps": apps,
    }
    json.dump(res, open(os.path.join(HERE, "results.json"), "w"), indent=1)
    MiB = 2 ** 20
    for app, r in apps.items():
        print(f"\n== {app}  image {r['image_size_bytes'] / 1e6:.1f} MB  first start {r['first_start_seconds']} s  start {r.get('start_seconds')} s")
        if "idle" in r:
            m = r["idle"]["median"]
            print(f"idle: current {m['current'] / MiB:.1f} MiB anon {m['anon'] / MiB:.1f} file {m['file'] / MiB:.1f} swap {m['swap'] / MiB:.1f}  cpu {r['idle']['cpu_percent_of_one_core']} %")
        for n, s in r["by_concurrency"].items():
            print(f"c={n:>3} done {s['completed']} failed {s['failed']} 429 {s['busy_429']} peak {[round(x / MiB, 1) for x in s['peak_memory']]} MiB "
                  f"cpu/reply {s['cpu_seconds_per_reply']} ttft med {[round(x, 3) if x else x for x in s['ttft_median']]} p95 {[round(x, 3) if x else x for x in s['ttft_p95']]}")
        if "after_load" in r:
            m = r["after_load"]["median"]
            print(f"after load: current {m['current'] / MiB:.1f} MiB anon {m['anon'] / MiB:.1f} file {m['file'] / MiB:.1f}")


main()
