# ChatTower, Open WebUI and LibreChat, measured

All three ran in rootless Podman on the same machine, one after the other, and
talked to the same stand-in LLM. The numbers come from each app's own cgroup.
Open WebUI and LibreChat do much more out of the box: document search, agents,
and more. This compares what each costs to run, not what each can do.

Versions measured:

- **ChatTower** 0.1.0, built from this repository.
- **Open WebUI** 0.14.3: the `main` image, revision `8f8ff29`, one commit
  after the `v0.14.3` tag, built on 2026-12-19.
- **LibreChat** v0.8.9, released on 2026-11-17: the release image and the
  services from that tag's `docker-compose.yml`.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="charts/idle-memory-dark.svg">
  <img alt="Memory at rest: ChatTower 3.2 MB, Open WebUI 698 MB, LibreChat 703 MB with MongoDB only and 1.11 GB with its full compose stack" src="charts/idle-memory.svg" width="800">
</picture>

## Results

LibreChat was measured twice: with its full `docker-compose.yml` stack, and
with only the app and MongoDB, the smallest setup that chats. Its numbers are
for all of its containers together.

| | ChatTower | Open WebUI | LibreChat, app + MongoDB | LibreChat, full compose |
|---|---|---|---|---|
| Containers | 1 | 1 | 2 | 6 |
| Download, compressed | 7.0 MB | 1.59 GB | 1.33 GB | 2.45 GB |
| Image size, unpacked | 10.7 MB | 4.39 GB | 3.86 GB | 7.33 GB |
| First start, empty volume | 0.31 s | 26.6 s | 6.8 s | 7.9 s |
| Start with data in place | 0.15 s | 11.9 s | 2.4 s | 2.5 s |
| Most memory during the first start | 3.4 MB | 1.88 GB | 917 MB | 1.60 GB |
| Memory at rest (median of 60 s) | 3.2 MB | 698 MB | 703 MB | 1.11 GB |
| CPU at rest | 0.001 % of a core | 0.23 % of a core | 0.59 % of a core | 0.77 % of a core |
| Memory at rest after the load | 6.1 MB | 723 MB | 957 MB | 1.34 GB |

Under load, for 60 seconds at each level, run twice. Where the two runs
differ, both are given.

| Chats at once | | ChatTower | Open WebUI | LibreChat, app + MongoDB | LibreChat, full compose |
|---|---|---|---|---|---|
| 1 | replies | 10, 10 | 10, 10 | 10, 10 | 10, 10 |
| | most memory | 7.0, 7.9 MB | 702, 723 MB | 899 MB, 1.12 GB | 1.30, 1.49 GB |
| | CPU per reply | 13.6, 10.9 ms | 52.7, 88.2 ms | 478, 187 ms | 426, 167 ms |
| 10 | replies | 100, 100 | 100, 100 | 100, 100 | 100, 100 |
| | most memory | 10.8, 8.5 MB | 709, 725 MB | 1.11, 1.20 GB | 1.49, 1.53 GB |
| | CPU per reply | 5.6, 5.5 ms | 27.4, 22.3 ms | 121, 101 ms | 107, 103 ms |

No reply failed or came back incomplete in any app.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="charts/peak-memory-dark.svg">
  <img alt="Peak memory under load at 1 and 10 chats: ChatTower 7.9 to 11 MB, Open WebUI 723 to 725 MB, LibreChat full stack 1.49 to 1.53 GB" src="charts/peak-memory.svg" width="800">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="charts/cpu-per-reply-dark.svg">
  <img alt="CPU time per reply at 1 and 10 chats: ChatTower 12 and 5.5 ms, Open WebUI 70 and 25 ms, LibreChat full stack 296 and 105 ms" src="charts/cpu-per-reply.svg" width="800">
</picture>

### ChatTower in an 8 MB container

The same ChatTower image, run with `podman run --memory 8m` as well as its
own default `--memory 8M`, so the cgroup can't count more than 8 MB. Run once.

| | ChatTower, no container limit | ChatTower, `--memory 8m` container |
|---|---|---|
| Memory at rest | 3.2 MB | 3.2 MB |
| 1 chat: replies, most memory, CPU per reply | 10, 7.9 MB, 10.9–13.6 ms | 10, 7.3 MB, 14.2 ms |
| 10 chats: replies, most memory, CPU per reply | 100, 10.8 MB, 5.5–5.6 ms | 100, 8.7 MB, 6.4 ms |
| Times the cgroup reached its limit (`memory.events` max) | | 327, all at 10 chats |
| Killed for memory, swap used | | none, none |
| At its peak, from `memory.stat` | | anon 1.2 MB, file 3.7 MB, kernel 0.5 MB, sock 0 |

It ran to the end and answered every request. At the limit, the kernel took
back cached file pages instead of killing anything; ChatTower's own memory
(`anon`) stayed near 1.2 MB. The cgroup's peak, 8.7 MB, is 256 KiB over the
8 MiB limit: the kernel charges memory in small batches, then reclaims. `memory.stat`'s parts add
up to 5.5 of the 8.6 MB counted at that moment, because the kernel updates
those counters in batches.

## What it means

- **Memory:** at rest, Open WebUI and LibreChat with MongoDB alone each need
  about 220 times as much as ChatTower, and LibreChat's full stack about 350
  times. Under load the peaks were 8 to 11 MB for ChatTower, 700 to 725 MB for
  Open WebUI and 1.3 to 1.5 GB for LibreChat's full stack. Most of it is the
  apps' own memory (`anon`): 596 MB for Open WebUI and 931 MB for LibreChat's
  full stack at rest, against 0.8 MB for ChatTower.
- **Growth:** after the load, all three held more memory at rest than before.
  LibreChat grew the most: from 703 to 957 MB with MongoDB alone, and from
  1.11 to 1.34 GB with its full stack.
- **CPU:** at 10 chats, Open WebUI used 4 to 5 times as much CPU for each
  reply as ChatTower, and LibreChat 18 to 22 times. At one chat, Open WebUI's
  numbers include its background work, about 0.14 CPU seconds a minute, and
  LibreChat's first run used 2.5 times the CPU of its second.
- **Over 8 MB:** in its own container, the cgroup counted up to 10.8 MB for
  ChatTower. `--memory` limits what ChatTower itself allocates; the cgroup
  also counts the kernel's buffers for its connections and the cached pages of
  its program and database file. In an 8 MB container, the kernel trims that
  cache and ChatTower keeps working, as the table above shows.

## Where LibreChat's memory goes

At rest, after a restart, with the full compose stack:

| Container | Image | Memory at rest | Of it, its own (`anon`) |
|---|---|---|---|
| `api`, the app | `librechat:v0.8.9` | 457 MB | 421 MB |
| `mongodb`, required | `mongo:8.0.20` | 242 MB | 133 MB |
| `meilisearch`, for search | `meilisearch:v1.35.1` | 188 MB | 185 MB |
| `rag_api`, for files | `librechat-rag-api-dev-lite:v0.9.2` | 165 MB | 157 MB |
| `vectordb`, for files | `pgvector:0.8.0-pg15-trixie` | 38 MB | 17 MB |
| `admin-panel` | `librechat-admin-panel:1.1.0` | 22 MB | 20 MB |
| The pod's own `pause` process | | 0.3 MB | 0.1 MB |
| All | | 1.11 GB | 931 MB |

Search is off in the default `.env` (`SEARCH=false`), so Meilisearch runs but
the app doesn't use it. The RAG API has no embedding service in this test; it
started and stayed up.

## How it was measured

- **Machine:** AMD Ryzen 9 7950X3D (16 cores, 32 threads), 122 GiB of RAM, Linux
  7.3.6 (CachyOS), Podman 6.2.1 rootless with pasta. Nothing was pinned to
  cores, and the desktop kept running.
- **Dates:** ChatTower and Open WebUI on 2026-12-21, 02:19 to 02:52;
  LibreChat and the 8 MB container the same day, 03:24 to 04:03.
- **Other work on the machine:** other jobs ran during the LibreChat runs. The
  1-minute load average was between 2.3 and 14 on 32 threads; during the 8 MB
  container's run it was between 0.4 and 1.6. It wasn't recorded for the first
  two apps.
- **ChatTower:** version 0.1.0, built with the repository's `Containerfile`
  (static musl on `scratch`), image ID `f4dd83524169`, at the default
  `--memory 8M`, SQLite in a named volume. At that setting it streams 18
  replies at a time and the rest wait in line; more memory raises that.
- **Open WebUI:** version 0.14.3, from the `package.json` in the image.
  The image is `ghcr.io/open-webui/open-webui:main` at revision `8f8ff29`,
  built on 2026-12-19, which is one commit after the `v0.14.3` tag
  (2026-12-18) and changes only `static/pyodide/pyodide-lock.json`. Digest
  `sha256:5b3466d1311a7f456c480bdaaec03bdd3e9983280f93bf226c68104ea21d2c02`,
  data in a named volume. Only three settings: `OPENAI_API_BASE_URL` and
  `OPENAI_API_KEY` for the stand-in LLM, and one that turns off its other
  built-in model connection, which wasn't used.
  On its first start it downloaded the embedding model
  `sentence-transformers/all-MiniLM-L6-v2` (30 files) from Hugging Face and
  loaded it; nothing had to change for that.
- **LibreChat:** version v0.8.9, released on 2026-11-17. GitHub marks every
  LibreChat release as a pre-release, so v0.8.9 is the newest tag rather than
  a "latest release". Its `docker-compose.yml` at that tag names
  `librechat-dev:latest` for the app; the release image was used instead, and
  the newest release tags for the admin panel and RAG API instead of `latest`:

  | Service | Image | Digest of the tag |
  |---|---|---|
  | `api` | `registry.librechat.ai/librechat-ai/librechat:v0.8.9` | `sha256:4a3967a47031…` |
  | `mongodb` | `docker.io/library/mongo:8.0.20` | `sha256:098862b1339f…` |
  | `meilisearch` | `docker.io/getmeili/meilisearch:v1.35.1` | `sha256:8b57fc3c7f46…` |
  | `vectordb` | `docker.io/pgvector/pgvector:0.8.0-pg15-trixie` | `sha256:8809cfffff00…` |
  | `rag_api` | `registry.librechat.ai/librechat-ai/librechat-rag-api-dev-lite:v0.9.2` | `sha256:d26428698ca3…` |
  | `admin-panel` | `registry.librechat.ai/librechat-ai/librechat-admin-panel:1.1.0` | `sha256:766e518450da…` |

  The full digests are in `tests/bench/results.json`.
- **LibreChat in Podman:** the compose file, translated to one rootless
  Podman pod by `bench.py`. All containers share the pod's network, the same
  pasta network the other apps had, and the compose service names point to
  `127.0.0.1`, so the URLs in the compose file stay as they are. `podman-compose`
  was installed, but its bridge network doesn't reach the stand-in LLM on the
  host's loopback the way the other two apps did. Named volumes replace the
  compose file's bind mounts for data, uploads and logs; `.env` is mounted as
  the compose file mounts it. `restart: always` was kept. The compose file's
  `user: "${UID}:${GID}"` was left out: `.env.example` leaves both unset, and
  rootless Podman maps the container's root to the user who runs it.
- **LibreChat's settings:** `librechat.yaml` has one custom endpoint, the
  stand-in LLM ([`tests/bench/librechat/librechat.yaml`](../tests/bench/librechat/librechat.yaml)).
  `.env` is the release's `.env.example` with these changes
  ([`tests/bench/librechat/env.changes`](../tests/bench/librechat/env.changes)):

  | Setting | Default | Set to | Why |
  |---|---|---|---|
  | `BAN_VIOLATIONS` | `true` | `false` | Limits hit during the test would otherwise ban its users. |
  | `LOGIN_MAX` | 7 per 5 minutes per address | 1000 | Each load run signs its users in. |
  | `REGISTER_MAX` | 5 per hour per address | 100 | The test registers 10 users. |
  | `MESSAGE_IP_MAX` | 40 per minute per address | 100000 | 10 chats send about 100 a minute. |
  | `CONCURRENT_MESSAGE_MAX` | 2 per user | 100 | Headroom only: each user has one chat at a time. |
  | `ADMIN_PANEL_SESSION_SECRET` | empty | a random value | The admin panel doesn't start without it. Full stack only. |

  Everything else kept its default, including `SEARCH=false`,
  `DEBUG_LOGGING=true`, `LOG_TO_FILE=true`, and no `CREDS_KEY` or JWT secrets,
  for which LibreChat makes temporary ones.
- **Titles:** by default, LibreChat asks the model for a title for every new
  conversation, a second request to the LLM. Neither other app made one in this
  test, so the endpoint has `titleConvo: false`. The stand-in LLM counted one
  request per reply.
- **One user per chat:** LibreChat lets one user start at most 60 chats a
  minute. This limit is fixed in its code (`GENERATION_RETRY_PROBE_MAX`), not
  in `.env`, and it answers `503` with `SERVER_NOT_READY` after that. One user
  with 10 chats at once starts about 100 a minute, so a first try with one
  user was refused after 60; it was stopped and isn't used. In the runs above,
  each chat is its own user: `bench@example.com`, registered first, which makes
  it the admin, then `bench2@example.com` to `bench10@example.com`.
- **Stand-in LLM:** an OpenAI-style server on the host that streams the same
  300-token reply to every request at 50 tokens per second (6 seconds), with
  usage at the end. It ran outside the containers, so its CPU isn't counted.
- **Requests:** every request is a new one-message conversation, streamed.
  N clients each send one, read the stream to the end, and send the next, for
  60 seconds; the last ones then finish. A `429` waits for `Retry-After` and
  tries again, as OpenAI's libraries do. None of the runs above got one.
  - ChatTower: `/v1/chat/completions` with an API key.
  - Open WebUI: `/api/chat/completions` with the admin's token.
  - LibreChat has no plain OpenAI-style chat endpoint, so the client does what
    its web page does for a new conversation, read from the v0.8.9 source:
    `POST /api/agents/chat/bench` starts a job and answers with a stream id,
    then `GET /api/agents/chat/stream/<id>` streams it. The client signs in with
    `POST /api/auth/login` before the measurement starts, sends the bearer
    token it gets, and a browser's `User-Agent`, because LibreChat answers
    other clients with "Illegal request". A reply counts when its `final` event
    arrives.
- **Memory:** `memory.current` and `memory.stat` of the container's cgroup,
  or of the pod's cgroup for LibreChat, which holds all its containers. Idle is
  the median of 60 one-second samples, taken after a restart and two quiet
  minutes. The peak is `memory.peak`, reset at the start of every run.
- **CPU:** `usage_usec` from `cpu.stat`, over the whole run, divided by the
  replies that completed.
- **Start:** from `podman run` (or creating the pod) or `podman start` to the
  first `200` from `/api/status` (ChatTower) or `/health` (Open WebUI and
  LibreChat).

## Caveats

- One machine, a fast desktop. On a small ARM board every CPU number is larger;
  the ratios may differ.
- Other jobs ran on the machine during the LibreChat runs (see above). Its
  first 1-chat run used 2.5 times the CPU per reply of its second, in both
  setups; that may be warm-up after the restart or the other jobs, and wasn't
  looked into.
- The stand-in LLM answers instantly and the same way every time. With a real
  model, a reply takes longer and the model's own cost is far larger than any
  of these.
- The apps don't store the same things. LibreChat saves every conversation and
  message in MongoDB, as its web page does. Through its API, ChatTower writes
  each request into a hidden chat and deletes it after; Open WebUI's
  `/api/chat/completions` without a chat id saves nothing. Chats in the web
  page, with titles and other extras, cost all three apps more, and weren't
  measured.
- `memory.current` includes cached file pages. Those are counted to the cgroup
  that read them first, so ChatTower's idle number moved between 1.1 and 3.2 MB
  from one start to the next. Its own memory (`anon`) was 0.8 MB.
- Open WebUI ran with its defaults, SQLite included, and LibreChat with its
  release's defaults apart from the settings above. More workers, Redis or
  other tuning would change their numbers.

## Run it again

The scripts are in [`tests/bench`](../tests/bench): `run.sh` builds the ChatTower
image, pulls the others, starts the stand-in LLM (`llm.py`), measures each app
(`bench.py`, with `load.py` and `load_librechat.py` as clients), and writes
`results.json` and the charts (`summarize.py`, `charts.py`). It takes about an
hour and needs Podman, network access, and Python with `aiohttp`.

```sh
tests/bench/run.sh              # every app
tests/bench/run.sh librechat    # one of them
```
