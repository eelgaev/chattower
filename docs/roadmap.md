# Roadmap

What ChatTower does today, and what comes next. The order of the open items
can change; none of them has a date.

- [v0.1, current](#v01-current)
- [Next](#next)
- [Later](#later)

## v0.1, current

**Running it**

- [x] One static program, Linux on any CPU that Rust supports
- [x] At most 8 MB of memory by default, enforced: people wait in line instead
      of the program growing; `--memory` sets more, or none
- [x] SQLite built in, or MySQL and MariaDB
- [x] The web page built into the program, or served by nginx
- [x] Container image for Podman and Docker
- [x] Installs as an app from Chrome, Edge or Safari, and works on phones

**Models**

- [x] llama.cpp, Legion, vLLM, SGLang, LiteLLM and any OpenAI-style API
- [x] OpenAI, Anthropic and Google, through their own APIs
- [x] Claude Code, Codex and opencode, each in a sandbox
- [x] Model details read from the server: context size, pictures, audio,
      tools, reasoning
- [x] Models can be renamed or replaced on the server without breaking a chat

**Chat**

- [x] Streaming, with tokens per second, reasoning levels and a context bar
- [x] Switch models mid-chat, or compare two side by side
- [x] Mixed mode: one model thinks and calls tools, another writes the answer
      or translates it
- [x] Replies keep running when the tab closes; add to or stop a running reply
- [x] Message versions, a copy of the chat from any message, a summary of a
      long chat
- [x] Queued messages, temporary chats, folders, search, follow-up
      suggestions and automatic titles
- [x] Sharing, with comments
- [x] Import from ChatGPT and LibreChat; export as Markdown, text, JSON or a
      picture

**Files and knowledge**

- [x] Pictures, PDFs, text, audio and video, sent to models that take them
- [x] Knowledge bases with citations
- [x] File storage, off until an admin turns it on

**Tools**

- [x] Web search, MCP servers and sub-agents
- [x] Python, JavaScript and Lua in a sandbox
- [x] HTML, React, SVG, chart and Mermaid previews
- [x] Image generation and editing, video generation, speech input
- [x] Memory, skills, `/` prompts, tasks and a CalDAV calendar

**Projects**

- [x] Files, instructions, knowledge bases and memory, shared with others
- [x] Several git repositories, with branch switching
- [x] A folder on your computer, edited in the browser with a code editor

**API**

- [x] Other programs use your models and projects like an OpenAI model, with
      tools, knowledge and memory, through personal keys

**Accounts and admin**

- [x] Users, groups, permissions and monthly token limits
- [x] Email confirmation and password reset, two-factor codes, passkeys,
      allowed email domains
- [x] Single sign-on: OpenID Connect, Google, Microsoft, GitHub, Discord,
      Facebook, Apple and SAML
- [x] Banners and admin webhooks

**Look**

- [x] 19 themes, and code colours of their own
- [x] English and Hebrew, right to left

## Next

- [ ] The model asks you questions in the middle of a reply, and waits for the
      answers
- [ ] Tool search: with many MCP tools, a model loads only the ones it needs
- [ ] Approval for any tool, not only MCP servers and folder changes
- [ ] PostgreSQL
- [ ] Windows build: it already builds and runs, but hasn't been tried on a
      real Windows computer; running code, git repositories and the coding
      agents will stay Linux-only, as on macOS, which builds and runs
- [ ] Builds tried on 32-bit ARM and RISC-V hardware

## Later

- [ ] Work that runs without a chat open
- [ ] Automations, on a schedule or started by a webhook
- [ ] Teams
- [ ] Replies read aloud, and voice calls
- [ ] Word, Excel, PowerPoint, EPUB and OpenDocument files, and text from
      scanned pages
- [ ] Saved agents with their own instructions, tools and starter questions,
      shared with others and handing work to each other

Ideas and requests are welcome as issues.
