# What hasn't been tried for real yet

Every feature has automated tests, but most of the services ChatTower talks to
were stood in for by small fake servers that answer like the real ones. This
list says what has not yet run against the real thing. If you use one of these,
tell us in an issue whether it worked, and we tick it off.

Tried for real so far: x86-64 Linux with glibc and musl, older x86-64 CPUs,
macOS, SQLite, MariaDB, Legion, simple-llm-proxy, nginx in front, bubblewrap on
Arch Linux, git projects, Chromium, Chrome's installed app, and the Windows
build under Wine.

## Computers

- [ ] ARMv6 (Raspberry Pi 1 and Zero)
- [ ] ARMv7 (Raspberry Pi 2, older NAS boxes)
- [ ] AArch64 (Raspberry Pi 3 and later, newer NAS boxes, ARM servers)
- [ ] RISC-V 64
- [ ] Synology DSM and QNAP QTS
- [ ] Armbian and Raspberry Pi OS
- [ ] Ubuntu 24.04 with its AppArmor rule for bubblewrap
- [ ] Windows itself, not only under Wine

## Databases

- [ ] MySQL itself (only MariaDB was tried)

## LLM servers and providers

- [ ] llama.cpp
- [ ] vLLM
- [ ] SGLang
- [ ] LiteLLM
- [ ] OpenAI
- [ ] Anthropic
- [ ] Google Gemini
- [ ] Other OpenAI-style cloud services
- [ ] Claude Code as a chat model
- [ ] Other coding agents as chat models

## Sign-in

- [ ] Google
- [ ] Microsoft
- [ ] GitHub
- [ ] Discord
- [ ] Facebook
- [ ] Apple
- [ ] Other OpenID Connect services (Keycloak, Authentik and the like)
- [ ] SAML (Okta, Entra ID, Keycloak and the like)
- [ ] Passkeys on a phone or a security key
- [ ] Mail through a real mail server: password reset and email verification

## Other services

- [ ] Web search through SearXNG and the other search services
- [ ] MCP tool servers
- [ ] Speech input with whisper.cpp, an OpenAI-style service and ElevenLabs
- [ ] Image and video making with stable-diffusion.cpp
- [ ] Calendars on Nextcloud, Radicale, Fastmail and iCloud
- [ ] Admin webhooks to Slack, Discord and the like

## Browsers

- [ ] Firefox
- [ ] Safari on a Mac
- [ ] Safari on an iPhone or iPad, including adding it to the Home Screen
- [ ] Chrome on Android, including installing it as an app

## Upgrades

- [ ] An upgrade from one released version to the next (there is no released version yet)
