# Changelog

All notable changes, newest first. Versions follow [Semantic Versioning](https://semver.org);
before 1.0, a minor version can change things in a way that needs care when upgrading,
and its notes say how.

## 0.1.0 (2026-12-21)

The first release.

- **Running it:** one static program for Linux, at most 8 MB of memory by default
  (`--memory` sets more or none), SQLite built in or MySQL and MariaDB, the web page
  built in or served by nginx, a container image, and an installable web app.
- **Models:** llama.cpp, Legion, vLLM, SGLang, LiteLLM and any OpenAI-style API;
  OpenAI, Anthropic and Google through their own APIs; Claude Code, Codex and
  opencode in a sandbox. Model details are read from the server.
- **Chat:** streaming with a context bar, switching models mid-chat, side by side,
  mixed mode with two models, replies that keep running when the tab closes,
  message versions, sharing, import and export.
- **Tools:** web search, MCP, sub-agents, Python, JavaScript and Lua in a sandbox,
  previews, pictures and video, speech input, memory, skills, tasks and a calendar.
- **Projects:** files, knowledge bases, git repositories and a local folder edited
  in the browser.
- **API:** other programs use models and projects like an OpenAI model, with
  personal keys.
- **Accounts:** groups, permissions and token limits, two-factor codes, passkeys,
  and single sign-on with OpenID Connect, SAML and the big providers.
- **Look:** 19 themes, English and Hebrew.

The whole list is in the [roadmap](docs/roadmap.md). What hasn't run against the real
service yet is in [Not tried yet](docs/untested.md).
