<div align="center">

<img src="web/public/logo.svg" alt="ChatTower logo: a tower with a chat bubble" width="96" height="96">

# ChatTower

**A self-hosted AI chat for your family or team that runs in 8 MB of RAM.**

<a href="#8-mb-measured"><img alt="Memory: 8 MB" src="https://img.shields.io/badge/memory-8%20MB-0b6b57?style=flat-square"></a>
<a href="docs/build.md#other-cpus"><img alt="Linux on any CPU Rust supports" src="https://img.shields.io/badge/Linux-any%20CPU%20Rust%20supports-0b6b57?style=flat-square&logo=linux&logoColor=white"></a>
<a href="LICENSE"><img alt="License: AGPL-3.0" src="https://img.shields.io/badge/license-AGPL--3.0-0b6b57?style=flat-square"></a>

</div>

ChatTower is a self-hosted web chat for LLMs that runs on small machines.
Unlike Open WebUI, it is one static binary with a hard memory limit (8 MB by
default), and it connects to llama.cpp, vLLM, SGLang, OpenAI, Anthropic and Google.

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot-dark.png">
  <img alt="ChatTower in a browser: the chat list on the left, an answer with a code block on the right" src="docs/screenshot-light.png" width="900">
</picture>
</p>

## Highlights

- **8 MB of RAM, enforced.** 1,000 people pressing Send at once all got their
  full reply; when it's busy, people wait in line instead of getting an error.
  Next to Open WebUI it needs [220 times less memory](#next-to-open-webui-and-librechat).
- **One file, nothing else to install.** No Python, no Redis, no container runtime needed
  ([a container image](docs/container.md) is there if you want one).
  SQLite is built in, MySQL is an option that keeps the SD card free of writes.
- **Models can change under it.** Rename or replace a model on your server and
  existing chats keep working.
- **Replies outlive the browser tab.** Close the laptop, open the chat on your
  phone, and the answer is still streaming; add to it or stop it from there.
- **Two models in one chat.** Mixed mode lets one model think and call tools
  while another writes the answer for people, and can translate it.
- **Projects for real work.** Ask about several git repositories at once, or
  edit a local folder in the browser with a code editor and any model.
- **For several people.** Accounts, groups, permissions, token limits and
  single sign-on.

<details>
<summary><b>All features</b></summary>

**Models**

- llama.cpp, [Legion](https://github.com/eelgaev/Legion), vLLM, SGLang, LiteLLM and any OpenAI-style API
- OpenAI, Anthropic and Google
- Claude Code, Codex and opencode in a sandbox
- Model names may change on the server

**Chat**

- Streaming with tokens per second, reasoning levels and a context bar
- Switch models mid-chat, or compare two side by side
- Mixed mode: one model thinks and calls tools, another writes or translates
- Replies keep running when you close the tab; add to or stop a running reply
- Message versions, fork a chat, summarize a long chat
- Queued messages, temporary chats, search and sharing

**Import and export**

- Import from ChatGPT and LibreChat
- Export as Markdown, text, JSON or a picture; copy with formatting

**Files**

- Pictures, PDFs, text, audio and video
- Never stored for a normal chat

**Tools**

- Web search with citations, MCP servers and sub-agents
- Approval per tool, a tool search when there are many, and questions to you mid-reply
- Python, JavaScript and Lua in a sandbox
- HTML, React, SVG, chart and Mermaid previews
- Image and video generation, speech input
- Memory, skills, tasks and a CalDAV calendar

**Projects**

- Files, instructions, knowledge bases and memory, shared with others
- Several git repositories with branch switching
- A local folder with a code editor

**API**

- Other programs use your models and projects like an OpenAI model, with tools, knowledge and memory
- Personal keys, revoked one at a time

**Accounts and admin**

- Users, groups, permissions and token limits
- Password reset by email, two-factor codes and passkeys
- Single sign-on: OpenID Connect, Google, Microsoft, GitHub, Discord, Facebook, Apple and SAML
- Banners and webhooks

**Look**

- 19 themes and One Dark code highlighting
- English and Hebrew, right to left
- Works on phones, and installs as an app from Chrome, Edge or Safari

</details>

## Quick start

You need Linux or macOS, `make`, a C compiler, Rust 1.94 or newer and Node.js
22.12 or newer. Node.js is only needed to build: the result runs without
anything else installed.

```sh
git clone https://github.com/eelgaev/chattower.git
cd chattower
make
./chattower
```

```text
listening on http://127.0.0.1:8181, using at most 8 MB of memory
```

Or run the container image, for x86_64 and aarch64. With Podman:

```sh
podman run -d --name chattower -p 8181:8181 -v chattower:/data ghcr.io/eelgaev/chattower
```

With Docker:

```sh
docker run -d --name chattower -p 8181:8181 -v chattower:/data --restart unless-stopped ghcr.io/eelgaev/chattower
```

Ready-made programs for x86_64 and aarch64 Linux are on the
[releases page](https://github.com/eelgaev/chattower/releases). More on
containers in [Container](docs/container.md).

1. Open http://127.0.0.1:8181 and create the first account. It becomes the admin.
2. In **Administration → LLM servers**, press **Add server** and give the address of
   your model server, for example `http://192.168.1.20:8080` for llama.cpp, or
   an API key for a cloud provider.
3. Start a chat.

> [!NOTE]
> ChatTower runs no models itself. It needs a model server on your network or
> an API key for a cloud provider.

It builds for any Linux CPU that Rust supports: 64-bit and 32-bit ARM, RISC-V,
x86 and more. To build for another CPU, see [Build](docs/build.md#other-cpus).

Options such as the address, the data folder, MySQL and the memory limit are
listed in [Install](docs/install.md#options) and in `chattower --help`. There
are no environment variables and no config file.

## 8 MB, measured

1,000 people pressed Send at the same moment. Every one of them got the complete
reply. Then the same test went through every other feature, with up to 600
requests at once.

| | SQLite | MySQL |
|---|---|---|
| Most memory ever used | 7.9 MB | 7.1 MB |
| Replies lost or wrong | 0 | 0 |
| Written to the local disk for each reply | 0.12 MB | 0 |
| Size of the program, web page included | 10.7 MB | the same file |

The number counts everything, also the parts of the program file that Linux
keeps in memory and may drop at any time. How much it keeps differs from run to
run: the highest we have seen is 8.4 MB. `make mem` repeats the test on your
machine and fails above the limit or if a single reply is lost.

```mermaid
flowchart LR
  B[Browsers] --> L[Line: wait for a turn]
  L --> A[ChatTower<br/>2.5 MB pool for all Rust code]
  A --> D[(SQLite, 1 MB cache<br/>or MySQL)]
  A --> M[Your LLM servers<br/>and cloud APIs]
```

- **A fixed pool.** All Rust code takes memory from one 2.5 MB pool that never
  grows. SQLite has its own 1 MB limit.
- **A line instead of a crash.** When the pool is busy, new requests wait their
  turn. If even the line is full, the page keeps your place and asks again by
  itself; the API answers `429` with `Retry-After`, which OpenAI's libraries
  follow.
- **Small pieces.** Chats, replies and files pass through in small pieces, so a
  22 MB chat costs no more than a short one.

Features that start other programs (git, code execution, Claude Code, Codex,
opencode) need memory of their own. All of them are off until an admin turns
them on.

<details>
<summary><b>More memory for more people</b></summary>

| `--memory` | Replies at the same time | Waiting in line |
|---|---|---|
| `8M` (default) | 18 | 72 |
| `32M` | 72 | 288 |
| `128M` | 288 | 1152 |
| `unlimited` | up to 1440 | up to 5760 |

Even more people than that wait in Linux's own queue. The last two rows also
need enough open files (`LimitNOFILE` in systemd).

</details>

## Next to Open WebUI and LibreChat

All three in a container on the same machine, with the same stand-in model:
ChatTower 0.1.0, Open WebUI 0.14.3 and LibreChat v0.8.9. The other two do far
more out of the box; this is only what each costs to run.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/charts/idle-memory-dark.svg">
  <img alt="Memory at rest: ChatTower 3.2 MB, Open WebUI 698 MB, LibreChat 703 MB with MongoDB only and 1.11 GB with its full compose stack" src="docs/charts/idle-memory.svg" width="800">
</picture>

| | ChatTower | Open WebUI | LibreChat, app + MongoDB | LibreChat, full compose |
|---|---|---|---|---|
| Containers | 1 | 1 | 2 | 6 |
| Download | 7.0 MB | 1.59 GB | 1.33 GB | 2.45 GB |
| Start with data in place | 0.15 s | 11.9 s | 2.4 s | 2.5 s |
| Memory at rest | 3.2 MB | 698 MB | 703 MB | 1.11 GB |
| Most memory, 10 chats at once | 10.8 MB | 709 MB | 1.11 GB | 1.49 GB |
| CPU for each reply, 10 chats at once | 5.6 ms | 22 ms | 101 ms | 103 ms |

Memory is what the container counted: besides ChatTower's own memory, which
stays under `--memory`, the kernel's network buffers and cached pages of the
database file, which Linux drops when it needs room. Each app ran every test
twice: the table has ChatTower's higher number and the others' lower one. In a
container limited to 8 MiB, ChatTower answered every reply too; the kernel
dropped cached pages instead of killing anything.
[The whole comparison](docs/comparison.md) has the method, the settings changed
for the load test, the load charts and the caveats.

## Docs

| Guide | What's inside |
|---|---|
| [Install](docs/install.md) | Start at boot, MySQL instead of SQLite, single sign-on, the sandbox |
| [Container](docs/container.md) | Podman and Docker, Compose, the memory limit, multi-CPU images |
| [HTTPS with nginx](docs/nginx.md) | The upstream block, streaming, serving the web page from nginx |
| [API](docs/api.md) | Other programs use ChatTower like an OpenAI model, with personal keys |
| [Edge devices](docs/edge.md) | ARMv6, ARMv7, AArch64 and RISC-V; Raspberry Pi OS, Armbian, Synology, QNAP |
| [Build](docs/build.md) | Embedded or separate web page, other CPUs, working on the code |
| [Next to Open WebUI and LibreChat](docs/comparison.md) | Memory, CPU and start time, measured, and how to repeat it |
| [Troubleshooting](docs/troubleshooting.md) | The sandbox, "illegal instruction", replies that arrive all at once |
| [Roadmap](docs/roadmap.md) | What v0.1 does, and what comes next |
| [Not tried yet](docs/untested.md) | Computers, services and browsers that haven't run ChatTower for real |

## Limitations

- **Linux first.** macOS runs chats, but not the sandbox, so no code
  execution, git projects or coding agents there, see [Build](docs/build.md#macos).
  On Windows, use WSL 2 or a [container](docs/container.md); a native build is
  [possible but untested](docs/build.md#windows).
- **Early.** Version 0.1. Tested with load tests and stand-in servers; many
  outside services are still to be tried on the real thing.
- **CPUs tried so far:** x86-64, and 64-bit ARM in an emulator. 32-bit ARM,
  RISC-V and the rest should build, but nobody has tried them yet.
- **Not yet:** PostgreSQL, Word and Excel files, reading replies aloud,
  scheduled chats. See the [roadmap](docs/roadmap.md).

## Contributing

Bugs and ideas go to [GitHub issues](https://github.com/eelgaev/chattower/issues).
AI-assisted pull requests are welcome when they say how AI was used. See
[CONTRIBUTING.md](CONTRIBUTING.md), and [AGENTS.md](AGENTS.md) for coding agents.

## License

[AGPL-3.0](LICENSE). The file icons are from
[vscode-icons](https://github.com/vscode-icons/vscode-icons), under CC BY-SA 4.0.
