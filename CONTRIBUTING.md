# Contributing

Thanks for helping. Bug reports, ideas, docs and code are all welcome.

- **Bugs and ideas:** open an issue. Say what you did, what you expected and
  what happened, and which version and database you use.
- **Small fixes:** send a pull request straight away.
- **Bigger changes:** open an issue first, so we can agree on the shape before
  you spend the time. The [roadmap](docs/roadmap.md) shows what is planned.

## Working on the code

[docs/build.md](docs/build.md) explains the two builds. `make dev` runs the
server and the web page with live reload, and `make help` lists the rest.

All of these must pass before you send a pull request:

```sh
make check   # lint for Rust and TypeScript
make test    # the tests
make mem     # if the server changed: fails above 8 MB or if a reply is lost
make test-mysql   # if the database code changed (needs MariaDB installed)
```

A pull request with failing checks isn't reviewed until they pass. If a test
fails for a reason outside your change, say so in the pull request.

There are no browser tests yet. If you changed the web page, say in the pull
request how you tried it.

## What the project holds on to

These are what ChatTower is for, so changes that break them won't be merged:

- **8 MB by default.** All server memory comes from one fixed pool, and people
  wait in line when it is full. Nothing may grow with the number of users,
  chats or file sizes: stream instead of loading whole things. `make mem` checks it.
- **No SQL strings.** All database code is in `src/store` and uses the SeaORM
  query builder, so one schema serves SQLite and MySQL. A test fails on raw
  SQL. Schema changes are new steps at the end of `src/store/schema.rs`; never
  change an old one.
- **Command-line options, no environment variables** and no config file.
  Everything else is set in the browser.
- **Few dependencies.** No web framework. A new crate or npm package needs a
  reason in the pull request, with what it adds to the program's size.
- **Both languages.** Text in the web page goes into `web/src/i18n.ts` in
  English and Hebrew. If you don't write Hebrew, add the English and say so;
  someone will translate it.
- **Off by default** for anything that runs other programs, reaches outside
  services or stores files: an admin turns it on.

## AI help is welcome

Using AI to write code, docs or tests is fine, from autocomplete to an agent
that writes the whole change. Please say how much you used, in the **AI**
section of the pull request:

| Kind | Meaning |
|---|---|
| None | No AI was used |
| Assisted | Completions, answers or a review; you wrote the change |
| Co-written | AI wrote parts, and you went through each of them |
| Agent-written | An agent wrote most of it; you read all of it and tried it |

Also name the agent or tool and the model, for example "Claude Code, Claude
Opus 5.5". This isn't a judgment: it helps reviewers know where to look
closely, and lets us all learn what works.

Whatever the kind, you are the author:

- You understand every line, and can answer questions about it.
- You ran the checks above yourself, they pass, and the pull request says only what is
  true. A description written by an AI is fine if you checked it.
- Agents follow [AGENTS.md](AGENTS.md).

## License

ChatTower is under the [AGPL-3.0](LICENSE). By sending a contribution, you
agree that it is published under the same license.
