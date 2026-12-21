# Measures one app in rootless Podman: start time, idle memory and CPU, and load at several
# concurrencies, from the container's own cgroup, or the pod's for an app made of several containers
# (LibreChat). Writes raw/<app>.json.
# Usage: python3 bench.py APP [SECONDS_PER_LEVEL] [REPEATS] [quick]
#   APP: one of APPS below
# Needs the stand-in LLM on 127.0.0.1:18900 (llm.py); run.sh starts it.
import json, os, secrets, subprocess, sys, threading, time, statistics, urllib.request, http.cookiejar

HERE = os.path.dirname(os.path.abspath(__file__))
LLM_PORT = 18900
LEVELS = [1, 10]        # self-hosters: one person, or a small group, at a time
IDLE_SECONDS = 60
SETTLE_SECONDS = 120   # after a start, before idle is measured
AFTER_SETTLE = 60      # after the load, before memory is measured again
PAUSE = 15             # between load runs
NET = ["--network", f"pasta:-T,{LLM_PORT}"]  # 127.0.0.1:18900 inside reaches the host's 127.0.0.1:18900

APPS = {
    "chattower": {
        "name": "ct-bench", "image": "localhost/chattower-bench:latest", "port": 18181, "inner": 8181,
        "volume": "/data", "env": {}, "args": [], "health": "/api/status",
        "endpoint": "/v1/chat/completions", "model": "bench"},
    # Not the default: the same image with --memory 64M, to show what the 8 MB queue costs at high concurrency.
    "chattower-64m": {
        "name": "ct64-bench", "image": "localhost/chattower-bench:latest", "port": 18182, "inner": 8181,
        "volume": "/data", "env": {}, "args": ["--memory", "64M"], "health": "/api/status",
        "endpoint": "/v1/chat/completions", "model": "bench"},
    "openwebui": {
        "name": "owui-bench", "image": "ghcr.io/open-webui/open-webui:main", "port": 18080, "inner": 8080,
        "volume": "/app/backend/data",
        "env": {"OPENAI_API_BASE_URL": f"http://127.0.0.1:{LLM_PORT}/v1", "OPENAI_API_KEY": "bench", "ENABLE_OLLAMA_API": "false"},
        "args": [], "health": "/health", "endpoint": "/api/chat/completions", "model": "bench"},
    # The same ChatTower image in a container limited to 8 MB too, to see what the cgroup counts beyond
    # ChatTower's own pool and whether it fits. Run once.
    "chattower-8m-container": {
        "name": "ct8c-bench", "image": "localhost/chattower-bench:latest", "port": 18130, "inner": 8181,
        "volume": "/data", "env": {}, "args": [], "podman_args": ["--memory", "8m"], "health": "/api/status",
        "endpoint": "/v1/chat/completions", "model": "bench", "repeats": 1},
    # LibreChat: its release's docker-compose.yml as a pod (see librechat_pod), with every container.
    "librechat": {"pod": True, "full": True, "name": "lc-bench", "port": 18110, "admin_port": 18111,
                  "health": "/health", "model": "bench/bench"},
    # LibreChat with only what it needs to chat: the app and MongoDB.
    "librechat-minimal": {"pod": True, "full": False, "name": "lcmin-bench", "port": 18120,
                          "health": "/health", "model": "bench/bench"},
}

# LibreChat's latest release, and the images its docker-compose.yml names at that tag. The app is the
# release image, not the -dev one compose names; the admin panel and RAG API are their newest release
# tags instead of :latest.
LC_TAG = "v0.8.9"
LC_REG = "registry.librechat.ai/librechat-ai"
LC_IMAGES = {
    "api": f"{LC_REG}/librechat:{LC_TAG}",
    "mongodb": "docker.io/library/mongo:8.0.20",
    "meilisearch": "docker.io/getmeili/meilisearch:v1.35.1",
    "vectordb": "docker.io/pgvector/pgvector:0.8.0-pg15-trixie",
    "rag_api": f"{LC_REG}/librechat-rag-api-dev-lite:v0.9.2",
    "admin-panel": f"{LC_REG}/librechat-admin-panel:1.1.0",
}
LC_USER = ("bench@example.com", "bench-password-1")


def sh(*a, check=True):
    return subprocess.run(a, check=check, capture_output=True, text=True).stdout.strip()


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, flush=True)


class Cgroup:
    def __init__(self, container, pod=False):
        self.container, self.pod = container, pod
        rel = sh("podman", "pod", "inspect", container, "--format", "{{.CgroupPath}}") if pod else \
            sh("podman", "inspect", container, "--format", "{{.State.CgroupPath}}")
        self.path = "/sys/fs/cgroup" + ("" if rel.startswith("/") else "/") + rel

    def events(self):
        return {k: int(v) for k, v in (l.split() for l in self.read("memory.events").splitlines())}

    def read(self, f):
        with open(os.path.join(self.path, f)) as h:
            return h.read()

    def cpu_usec(self):
        return int(next(l.split()[1] for l in self.read("cpu.stat").splitlines() if l.startswith("usage_usec")))

    def mem(self):
        st = dict(l.split() for l in self.read("memory.stat").splitlines())
        return {"current": int(self.read("memory.current")), "anon": int(st["anon"]), "file": int(st["file"]),
                "kernel": int(st.get("kernel", 0)), "sock": int(st.get("sock", 0)), "slab": int(st.get("slab", 0)),
                "swap": int(self.read("memory.swap.current"))}

    def peak_since_now(self):
        """A memory.peak handle whose watermark starts now (Linux 6.12+: a write resets it for this fd)."""
        f = open(os.path.join(self.path, "memory.peak"), "r+")
        f.write("reset\n")
        f.flush()
        return f


def get(url, headers=None, data=None, opener=None, method=None):
    req = urllib.request.Request(url, data=json.dumps(data).encode() if data is not None else None, method=method,
                                 headers={"content-type": "application/json", **(headers or {})})
    with (opener or urllib.request.build_opener()).open(req, timeout=10) as r:
        return r.status, r.read()


def wait_http(url, t0, limit=600):
    while time.monotonic() - t0 < limit:
        try:
            if get(url)[0] == 200:
                return time.monotonic() - t0
        except Exception:
            pass
        time.sleep(0.05)
    raise RuntimeError(f"{url} did not answer within {limit}s")


def setup_chattower(base):
    jar = http.cookiejar.CookieJar()
    op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))
    get(base + "/api/setup", data={"email": "bench@example.com", "password": "bench-password-1"}, opener=op)
    get(base + "/api/settings", data={"api": "1"}, opener=op)
    get(base + "/api/servers", data={"name": "bench", "kind": "openai", "base_url": f"http://127.0.0.1:{LLM_PORT}/v1",
                                     "api_key": "bench", "default_model": "bench"}, opener=op)
    return json.loads(get(base + "/api/keys", data={"name": "bench"}, opener=op)[1])["key"]


def setup_openwebui(base):
    r = json.loads(get(base + "/api/v1/auths/signup", data={"name": "Bench", "email": "bench@example.com", "password": "bench-password-1"})[1])
    return r["token"]


UA = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"


def setup_librechat(base):
    """Registers bench@example.com first, so it becomes the admin, then one more user for each chat of the
    busiest load level (bench2@example.com, ...): LibreChat lets one user start at most 60 chats a minute
    (GENERATION_RETRY_PROBE_MAX, fixed in its code), and 10 chats at once start about 100. load_librechat.py
    gives each chat its own user."""
    email, password = LC_USER
    for i in range(max(LEVELS)):
        e = email if i == 0 else email.replace("@", f"{i + 1}@")
        get(base + "/api/auth/register", headers={"user-agent": UA},
            data={"name": f"Bench {i + 1}", "username": f"bench{i + 1}", "email": e, "password": password, "confirm_password": password})
        get(base + "/api/auth/login", headers={"user-agent": UA}, data={"email": e, "password": password})
    return f"{email}:{password}"


def librechat_env(workdir, full):
    """The release's .env.example with the keys in librechat/env.changes replaced."""
    url = f"https://raw.githubusercontent.com/LibreChat-AI/LibreChat/{LC_TAG}/.env.example"
    lines = urllib.request.urlopen(url, timeout=30).read().decode().splitlines()
    changes = {}
    for l in open(os.path.join(HERE, "librechat", "env.changes")):
        if l.strip() and not l.startswith("#"):
            k, v = l.strip().split("=", 1)
            changes[k] = v
    if full:
        # The admin panel won't start without one; compose reads it from .env.
        changes["ADMIN_PANEL_SESSION_SECRET"] = secrets.token_hex(32)
    out, seen = [], set()
    for l in lines:
        k = l.split("=", 1)[0] if "=" in l and not l.startswith("#") else None
        if k in changes:
            out.append(f"{k}={changes[k]}")
            seen.add(k)
        else:
            out.append(l)
    out += [f"{k}={v}" for k, v in changes.items() if k not in seen]
    path = os.path.join(workdir, ".env")
    open(path, "w").write("\n".join(out) + "\n")
    return path, {k: ("(random)" if k == "ADMIN_PANEL_SESSION_SECRET" else v) for k, v in changes.items()}


def librechat_pod(a, workdir):
    """LibreChat's docker-compose.yml at LC_TAG as podman commands: one pod, so every container shares
    one network namespace, and the pod's cgroup holds them all. The compose service names point to
    127.0.0.1 inside the pod, so the URLs in compose stay as they are. Named volumes replace the
    compose file's bind mounts (data-node, meili_data, images, uploads, logs, skill). Returns the
    commands, in compose's start order."""
    pod, full = a["name"], a["full"]
    env_path, changes = librechat_env(workdir, full)
    yaml_path = os.path.join(HERE, "librechat", "librechat.yaml")
    hosts = ["mongodb", "api"] + (["meilisearch", "vectordb", "rag_api"] if full else [])
    create = ["podman", "pod", "create", "--name", pod, *NET, "-p", f"127.0.0.1:{a['port']}:3080"]
    if full:
        create += ["-p", f"127.0.0.1:{a['admin_port']}:3000"]
    for h in hosts:
        create += ["--add-host", f"{h}:127.0.0.1"]
    run = lambda svc, *rest: ["podman", "create", "--pod", pod, "--name", f"{pod}-{svc}", "--restart", "always", *rest]
    vol = lambda name, path: ["-v", f"{pod}-{name}:{path}"]
    cmds = [create, run("mongodb", *vol("data-node", "/data/db"), LC_IMAGES["mongodb"], "mongod", "--noauth")]
    api_env = ["HOST=0.0.0.0", "MONGO_URI=mongodb://mongodb:27017/LibreChat", "LIBRECHAT_TEMP_CREDENTIALS_PATH=/app/data/.env.temp"]
    if full:
        cmds += [
            run("meilisearch", "-e", "MEILI_HOST=http://meilisearch:7700", "-e", "MEILI_NO_ANALYTICS=true", "-e", "MEILI_MASTER_KEY=",
                *vol("meili", "/meili_data"), LC_IMAGES["meilisearch"]),
            run("vectordb", "-e", "POSTGRES_DB=mydatabase", "-e", "POSTGRES_USER=myuser", "-e", "POSTGRES_PASSWORD=mypassword",
                *vol("pgdata2", "/var/lib/postgresql/data"), LC_IMAGES["vectordb"]),
            run("rag_api", "-e", "DB_HOST=vectordb", "-e", "RAG_PORT=8000", "--env-file", env_path, LC_IMAGES["rag_api"]),
        ]
        api_env += ["MEILI_HOST=http://meilisearch:7700", "RAG_PORT=8000", "RAG_API_URL=http://rag_api:8000"]
    api = ["-v", f"{env_path}:/app/.env", "-v", f"{yaml_path}:/app/librechat.yaml:ro",
           *vol("images", "/app/client/public/images"), *vol("uploads", "/app/uploads"), *vol("logs", "/app/logs"),
           *vol("skill", "/app/skill"), *vol("librechat-data", "/app/data")]
    for e in api_env:
        api += ["-e", e]
    cmds.append(run("api", *api, LC_IMAGES["api"]))
    if full:
        secret = next(l.split("=", 1)[1].strip() for l in open(env_path) if l.startswith("ADMIN_PANEL_SESSION_SECRET="))
        cmds.append(run("admin-panel", "-e", "PORT=3000", "-e", f"SESSION_SECRET={secret}", "-e", "API_SERVER_URL=http://api:3080",
                        "-e", "VITE_API_BASE_URL=http://localhost:3080", "-e", "SESSION_COOKIE_SECURE=false", LC_IMAGES["admin-panel"]))
    return cmds, changes


def pod_containers(pod):
    return [c for c in sh("podman", "ps", "-a", "--filter", f"pod={pod}", "--format", "{{.Names}}").split() if c]


def per_container(pod):
    """memory.current and memory.stat's anon of each container in the pod, infra included."""
    out = {}
    for c in pod_containers(pod):
        try:
            cg = Cgroup(c)
            m = cg.mem()
            out[c] = {"current": m["current"], "anon": m["anon"], "file": m["file"], "cpu_usec": cg.cpu_usec()}
        except Exception as e:
            out[c] = {"error": str(e)[:200]}
    return out


def remove_pod(name):
    # rm -v first: mongo's image declares /data/configdb, which becomes an
    # anonymous volume that `pod rm` would leave behind.
    ids = sh("podman", "ps", "-aq", "--filter", f"pod={name}", check=False).split()
    if ids:
        sh("podman", "rm", "-f", "-v", *ids, check=False)
    sh("podman", "pod", "rm", "-f", name, check=False)
    vols = sh("podman", "volume", "ls", "--format", "{{.Name}}", check=False).split()
    for v in vols:
        if v.startswith(name + "-"):
            sh("podman", "volume", "rm", "-f", v, check=False)


def sample(cg, seconds, every=1.0):
    """Memory samples and CPU % over `seconds`."""
    out, c0, t0 = [], cg.cpu_usec(), time.monotonic()
    while time.monotonic() - t0 < seconds:
        out.append(cg.mem())
        time.sleep(every)
    cpu = (cg.cpu_usec() - c0) / 1e6 / (time.monotonic() - t0) * 100
    med = {k: statistics.median(s[k] for s in out) for k in out[0]}
    return {"seconds": seconds, "samples": len(out), "median": med, "loadavg": os.getloadavg(), "max_current": max(s["current"] for s in out),
            "min_current": min(s["current"] for s in out), "cpu_percent_of_one_core": round(cpu, 3)}


def settle(cg, seconds):
    """Waits, logging CPU every 10 s so it shows whether the app has gone quiet."""
    trace, t_end = [], time.monotonic() + seconds
    while time.monotonic() < t_end:
        c0, t0 = cg.cpu_usec(), time.monotonic()
        time.sleep(min(10, max(0.1, t_end - time.monotonic())))
        trace.append(round((cg.cpu_usec() - c0) / 1e6 / (time.monotonic() - t0) * 100, 2))
    log("settle CPU % per 10 s:", trace)
    return trace


def load_run(cg, url, key, model, n, seconds, tag, client="load.py"):
    out = os.path.join(HERE, "raw", f"{tag}.load.json")
    cmd = [sys.executable, os.path.join(HERE, client), url, key, model, str(n), str(seconds), out]
    p = None
    if client == "load_librechat.py":
        # It signs its users in first and says "ready"; the run is measured from then on.
        p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        line = p.stdout.readline()
        if line.strip() != "ready":
            p.kill()
            raise RuntimeError(f"{client} did not get ready: {line} {p.stderr.read()[-2000:]}")
    ev0, load0 = cg.events(), os.getloadavg()
    peak = cg.peak_since_now()
    mx, stop = [{"current": 0}], threading.Event()

    def poll():
        # memory.stat at the highest sample, to see what the peak is made of.
        while not stop.is_set():
            try:
                m = cg.mem()
                if m["current"] > mx[0]["current"]:
                    mx[0] = m
            except OSError:
                pass
            time.sleep(0.1)
    th = threading.Thread(target=poll)
    th.start()
    c0, t0 = cg.cpu_usec(), time.monotonic()
    if p is None:
        p = subprocess.run(cmd, capture_output=True, text=True)
        stderr = p.stderr
    else:
        _, stderr = p.communicate("go\n")
    cpu = (cg.cpu_usec() - c0) / 1e6
    wall = time.monotonic() - t0
    stop.set()
    th.join()
    peak.seek(0)
    pk = int(peak.read())
    peak.close()
    if p.returncode:
        log(client, "failed:", stderr[-2000:])
    r = json.load(open(out))
    if not r.get("failed"):
        r.pop("error_samples", None)
    r.update({"cpu_seconds": round(cpu, 3), "measured_wall": round(wall, 2), "peak_memory": pk, "max_sampled_memory": mx[0]["current"], "max_sampled_breakdown": mx[0],
              "cpu_seconds_per_reply": round(cpu / r["completed"], 4) if r["completed"] else None,
              "cpu_percent_of_one_core": round(cpu / wall * 100, 1), "memory_after": cg.mem(),
              "memory_events": {k: v - ev0.get(k, 0) for k, v in cg.events().items()}, "loadavg_before": load0, "loadavg_after": os.getloadavg()})
    if cg.pod:
        r["per_container_after"] = per_container(cg.container)
    try:
        if cg.pod:
            r["container_running"] = sh("podman", "pod", "inspect", cg.container, "--format", "{{.State}}") == "Running"
            r["restarts"] = {c: int(sh("podman", "inspect", c, "--format", "{{.RestartCount}}") or 0) for c in pod_containers(cg.container)}
        else:
            r["container_running"] = sh("podman", "inspect", cg.container, "--format", "{{.State.Running}}") == "true"
            r["restarts"] = int(sh("podman", "inspect", cg.container, "--format", "{{.RestartCount}}") or 0)
    except Exception:
        r["container_running"] = None
    return r


def start_app(a, name, res):
    """Creates and starts the app on empty volumes; returns the seconds to the first 200."""
    base = f"http://127.0.0.1:{a['port']}"
    if a.get("pod"):
        remove_pod(name)
        work = os.path.join(HERE, "raw", f"{name}-work")
        os.makedirs(work, exist_ok=True)
        cmds, res["env_changes"] = librechat_pod(a, work)
        res["images"] = {k: {"image": v, "id": sh("podman", "image", "inspect", v, "--format", "{{.Id}}"),
                             "digest": sh("podman", "image", "inspect", v, "--format", "{{.Digest}}"),
                             "size_bytes": int(sh("podman", "image", "inspect", v, "--format", "{{.Size}}"))}
                         for k, v in LC_IMAGES.items() if a["full"] or k in ("api", "mongodb")}
        res["image_size_bytes"] = sum(v["size_bytes"] for v in res["images"].values())
        res["run_command"] = [" ".join(c) for c in cmds]
        t0 = time.monotonic()
        for c in cmds:
            sh(*c)
        sh("podman", "pod", "start", name)
    else:
        sh("podman", "rm", "-f", name, check=False)
        sh("podman", "volume", "rm", "-f", name, check=False)
        for k in ("image_id", "image_digest"):
            res[k] = sh("podman", "image", "inspect", a["image"], "--format", "{{.Id}}" if k == "image_id" else "{{.Digest}}")
        res["image_size_bytes"] = int(sh("podman", "image", "inspect", a["image"], "--format", "{{.Size}}"))
        cmd = ["podman", "run", "-d", "--name", name, *NET, *a.get("podman_args", []),
               "-p", f"127.0.0.1:{a['port']}:{a['inner']}", "-v", f"{name}:{a['volume']}"]
        for k, v in a["env"].items():
            cmd += ["-e", f"{k}={v}"]
        cmd += [a["image"], *a["args"]]
        res["run_command"] = " ".join(cmd)
        t0 = time.monotonic()
        sh(*cmd)
    return round(wait_http(base + a["health"], t0), 3)


def main():
    app = sys.argv[1]
    a = APPS[app]
    seconds = float(sys.argv[2]) if len(sys.argv) > 2 else 60
    repeats = int(sys.argv[3]) if len(sys.argv) > 3 else a.get("repeats", 2)
    if "quick" in sys.argv[4:]:  # a smoke test of the script, not a measurement
        global SETTLE_SECONDS, AFTER_SETTLE, IDLE_SECONDS, PAUSE
        SETTLE_SECONDS, AFTER_SETTLE, IDLE_SECONDS, PAUSE = 5, 5, 5, 2
    pod = bool(a.get("pod"))
    name, base = a["name"], f"http://127.0.0.1:{a['port']}"
    os.makedirs(os.path.join(HERE, "raw"), exist_ok=True)
    res = {"app": app, "container": name, "pod": pod, "image": a.get("image", LC_IMAGES["api"]), "args": a.get("args", []),
           "podman_args": a.get("podman_args", []), "env": a.get("env", {}),
           "seconds_per_level": seconds, "repeats": repeats, "started": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
           "loadavg_start": os.getloadavg()}
    stop = ["podman", "pod", "stop", "-t", "30", name] if pod else ["podman", "stop", "-t", "30", name]
    start = ["podman", "pod", "start", name] if pod else ["podman", "start", name]

    # First start, on empty volumes: whatever the app does the first time happens here.
    res["first_start_seconds"] = start_app(a, name, res)
    log(app, "first start", res["first_start_seconds"], "s")
    cg = Cgroup(name, pod)
    key = setup_librechat(base) if app.startswith("librechat") else setup_chattower(base) if app.startswith("chattower") else setup_openwebui(base)
    settle(cg, 30)
    res["first_start_peak_memory"] = int(cg.read("memory.peak"))
    res["first_start_memory"] = cg.mem()

    # Started again with its data in place: the start people see from then on, and the idle numbers.
    sh(*stop)
    t0 = time.monotonic()
    sh(*start)
    res["start_seconds"] = round(wait_http(base + a["health"], t0), 3)
    log(app, "start", res["start_seconds"], "s")
    cg = Cgroup(name, pod)
    res["settle_cpu_trace"] = settle(cg, SETTLE_SECONDS)
    ev0 = cg.events()
    res["idle"] = sample(cg, IDLE_SECONDS)
    res["idle"]["memory_events"] = {k: v - ev0.get(k, 0) for k, v in cg.events().items()}
    if pod:
        res["idle"]["per_container"] = per_container(name)
    log(app, "idle", res["idle"]["median"]["current"] / 2**20, "MiB", res["idle"]["cpu_percent_of_one_core"], "% CPU", "load", res["idle"]["loadavg"])

    res["load"] = []
    url = base if pod else base + a["endpoint"]
    for rep in range(repeats):
        for n in LEVELS:
            r = load_run(cg, url, key, a["model"], n, seconds, f"{app}-c{n}-r{rep + 1}", "load_librechat.py" if pod else "load.py")
            r["repeat"] = rep + 1
            res["load"].append(r)
            log(app, f"c={n} r={rep + 1}", {k: r[k] for k in ("completed", "failed", "busy_429", "ttft_median", "cpu_seconds_per_reply", "peak_memory", "memory_events", "loadavg_after")})
            json.dump(res, open(os.path.join(HERE, "raw", f"{app}.json"), "w"), indent=1)
            time.sleep(PAUSE)

    res["after_settle_cpu_trace"] = settle(cg, AFTER_SETTLE)
    res["after_load"] = sample(cg, 30)
    if pod:
        res["after_load"]["per_container"] = per_container(name)
    res["peak_memory_whole_run"] = int(cg.read("memory.peak"))
    res["memory_events_whole_run"] = cg.events()
    res["finished"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    log(app, "after load", res["after_load"]["median"]["current"] / 2**20, "MiB")
    json.dump(res, open(os.path.join(HERE, "raw", f"{app}.json"), "w"), indent=1)
    sh(*stop)


if __name__ == "__main__":
    main()
