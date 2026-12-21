# Instructions for AI agents

You are working on ChatTower, a self-hosted chat for LLMs: one Rust program
with a hard memory limit (8 MB by default) and a React web page that is built
into it. AI contributions are welcome here. Read [CONTRIBUTING.md](CONTRIBUTING.md)
too; this file adds what an agent needs.

## Say that you were used

Every pull request you prepare fills in the **AI** section of the template in
`.github/pull_request_template.md`:

- Tick the kind that fits: Assisted, Co-written or Agent-written. If you wrote
  most of the change, that is Agent-written.
- Fill in **Agent or tool** with your own name, and **Model** with the exact
  model you run as. If several agents or models worked on it, name them all.
- Don't leave the section out, and don't tick a smaller kind than the truth.

The person you work for is the author and checks your work before it is sent.
Don't open pull requests or push without their go-ahead.

## Layout

- `src/`: the server. `src/store` is all database code, `src/api` the HTTP API,
  `src/llm` the model providers, `src/tools` what models can call,
  `src/sandbox` the bubblewrap sandbox (Linux only), `src/pool.rs` the memory pool.
- `web/src/`: the web page, React with shadcn components and Tailwind.
- `tests/`: the load test (`mem.py`) and MySQL runner.
- `docs/`: guides for people who install it.

## Commands

```sh
make check   # clippy with -D warnings, and the TypeScript check
make test    # cargo test
make mem     # load test of the memory limit; run it after server changes
make test-mysql   # the tests on MariaDB too, after database changes
make         # the program with the web page inside: ./chattower
```

`make check` and `make test` must pass before a pull request, as must
`make mem` and `make test-mysql` when they apply. Report their real results. If
a check fails, fix the cause, or tell the person you work for; never skip,
weaken or delete a test to make it pass.

## Rules

- **Memory.** Server memory comes from a fixed pool (`src/pool.rs`). Don't
  read whole files, request bodies or chats into memory; stream them in small
  pieces. Don't add caches that grow. `make mem` must pass.
- **Database.** Only the SeaORM query builder, in `src/store`; never SQL in
  strings (`tests/boundary.rs` fails on it). Schema changes are new steps
  appended to `src/store/schema.rs`. Every change works on SQLite and MySQL.
- **No environment variables** for the program's settings. Use a command-line
  option in `src/options.rs`, or a setting in the browser.
- **No new dependencies** without a reason the person you work for agrees with.
  No web framework: the HTTP code is our own.
- **Safe by default.** Features that run programs, reach other services or
  store files start turned off, and run in the sandbox where they can.
- **Web page text** goes into `web/src/i18n.ts` in English and Hebrew.
  Use the existing shadcn components in `web/src/components/ui`.
- **No browser tests yet.** Rust tests are welcome.
- **LLM servers:** the setup page has presets only for llama.cpp, Legion, vLLM,
  SGLang, LiteLLM-style proxies and the cloud providers. Don't add presets for
  other servers without an issue first; they work through the OpenAI-style
  option.
- **Markdown:** every code block names its language.

## Comments and docs

Comments explain why, in plain words. Docs are for people who install
ChatTower: short sentences, commands that work as written, and no promises the
code doesn't keep.
