#!/bin/sh
# Reruns the comparison: ChatTower, Open WebUI and LibreChat, in rootless Podman on this machine.
# Takes about an hour. Results go to raw/, results.json and ../../docs/charts/.
#   ./run.sh                      everything
#   ./run.sh librechat            one app: chattower, openwebui, librechat (its whole compose stack),
#                                 librechat-minimal (the app and MongoDB), chattower-8m-container
#                                 (the ChatTower image with podman run --memory 8m, run once), or
#                                 chattower-64m (--memory 64M, not run by default)
#   ./run.sh --src DIR ...        another ChatTower source to build its image from
# Needs: podman, python3 with aiohttp, and network access for the images and LibreChat's .env.example.
set -eu
cd "$(dirname "$0")"
SRC=$(cd ../.. && pwd)
if [ "${1:-}" = --src ]; then SRC=$2; shift 2; fi
APPS=${*:-chattower chattower-8m-container openwebui librechat-minimal librechat}

# Images: ChatTower built from source, the others as published. LibreChat's tags are in bench.py.
podman image exists localhost/chattower-bench || (cd "$SRC" && podman build -t chattower-bench .)
podman image exists ghcr.io/open-webui/open-webui:main || podman pull ghcr.io/open-webui/open-webui:main
for i in $(python3 -c 'import bench; print(" ".join(bench.LC_IMAGES.values()))'); do
  podman image exists "$i" || podman pull "$i"
done

# The stand-in LLM: 300 tokens at 50 tokens/s for every chat, on the host's loopback.
python3 llm.py 18900 bench 300 50 127.0.0.1 > llm.log 2>&1 &
LLM=$!
trap 'kill $LLM 2>/dev/null' EXIT INT TERM
sleep 1

# One app at a time, so they don't share the CPU.
for app in $APPS; do
  python3 bench.py "$app" 60 2>&1 | tee "raw-$app.log"
done

python3 summarize.py
python3 charts.py

# Clean up the containers, pods and volumes made here; the images stay.
for c in ct-bench ct64-bench ct8c-bench owui-bench; do
  podman rm -f "$c" >/dev/null 2>&1 || true
  podman volume rm -f "$c" >/dev/null 2>&1 || true
done
for p in lc-bench lcmin-bench; do
  podman ps -aq --filter "pod=$p" | xargs -r podman rm -f -v >/dev/null 2>&1 || true
  podman pod rm -f "$p" >/dev/null 2>&1 || true
  podman volume ls --format '{{.Name}}' | grep "^$p-" | xargs -r podman volume rm -f >/dev/null 2>&1 || true
done
