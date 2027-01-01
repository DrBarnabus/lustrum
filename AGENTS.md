# Lustrum

A fast, native, local analytics tool for Claude Code sessions, written in Rust. `lustrumd` collects and stores. The `lustrum` CLI and the `lustrum-app` desktop app ask it questions.

## Principles

- **Numbers only.** Never call a model or spend the user's tokens. Findings come from fixed, documented rules.
- **Private by default.** No telemetry. `docs/configuration.md` names everything that uses the network, what it sends, and how to turn it off.
- **Fast is a feature.** Treat a performance regression as a bug.
- **Small on purpose.** Don't add pages, commands or settings that weren't asked for.

## Architecture rules

- **`lustrumd` is the only process that writes the database.** The app and CLI talk to it over a named pipe or Unix socket and never open the database.
- **SQLite is the durable store. DuckDB is only the analytics engine,** and runs in its own worker process. The worker keeps its own disposable DuckDB copy, updated from SQLite. Never load DuckDB's SQLite extension: alongside `rusqlite` it puts two copies of SQLite in one process, which [SQLite documents as a cause of corruption](https://www.sqlite.org/howtocorrupt.html).
- **Never store or log conversation content:** prompts, replies, thinking, tool inputs, tool results or file contents. That includes parser error messages, which can quote it. Tool calls keep a short descriptor from an allow-list.
- **Claude Code's file format stays inside the collector.** Nothing else may depend on it.
- **Never write to a source folder** such as `~/.claude`. The one exception is installing the agent skill when the user asks.
- **Source files expire,** so stored facts can't be rebuilt. Schema changes need real migrations.

## Dependencies

- **Don't hand-roll what a good crate already does.** Use a well-maintained one that is likely to do it better than we would. No need to ask first.
- Its licence must pass `just deny`.
- Turn on only the features you need.
- **After an update of DuckDB, Rust or a crate that `tools/notices/notices.toml` names,** check that its licence texts in `tools/notices/texts` are still right for the new version, and that each `source` is of that version. Tests notice only some of these updates. Then compare the texts with their sources, as `CONTRIBUTING.md` says.

## Code

- Typed errors. No `unwrap` or `expect` outside tests.
- `unsafe` only in a designated platform module, with a `// SAFETY:` comment.
- `tracing` for logging. Paths, titles and descriptors only at debug level.
- **Keep comments to a minimum.** Code should explain itself through names, types and structure. The only acceptable comments are `// SAFETY:` comments and invariants that aren't obvious from the code alone. Never describe what the code does, why it changed or how it got here.
- Comments and docs never refer to files outside this repository.
- British English everywhere.

## README and manual

Keep `README.md` and the pages in `docs/` true to what the project does today. A change that alters what users can install, run or see updates them in the same commit.

- The README stays short: details belong in `docs/`.
- Run `just pictures` after a visible change to a page that they show.
- Notes of a published release, in `docs/releases/`, stay as they are.

## Checks

`just check` must pass before a change is finished. `just` lists the individual checks.

- **While working,** format, and run Clippy and the tests of the crates you change. Run `just check` once, on the final commit before it lands, and check each changed commit then.
- **Never repeat a check on a commit that has passed it.**
- **Repeat only new tests** that depend on time, threads, processes or random input (`--stress-count 50`), never a whole suite.

## Tests

- **Fixtures must be realistic and based on evidence.** Copy the structure of real records, including their types, fields, order and quirks, and replace every value with made-up content. Never invent a record shape you haven't seen in a real file.
- **A fix for a serious fault comes with a test that failed without it.** If it only fails on macOS or Linux, one CI run with the test alone proves that, beside the run with the fix.
- Never commit a real transcript, or any text taken from one.
- Never touch the real `~/.claude` or an installed Lustrum. From its first start, give a copy for tests a temporary folder as `LUSTRUM_HOME` and an empty one as `CLAUDE_CONFIG_DIR`. Without the second, it still collects from the real `~/.claude`, unless its `config.toml` names other sources.

## Git

- Conventional Commits, one change per commit. They decide the [version](#versions).
- Pull requests use the template.

## Versions

Every build works out its version from Git: the tag of the last release, the commits since then, and their number, as in `0.1.1-preview.9+b5bcc5f`. Never edit a version. The one in `Cargo.toml` stays at 0.0.0, and a build script replaces it. A crate that uses `CARGO_PKG_VERSION` or clap's `version` needs that build script too, or it says 0.0.0: copy `build.rs` from `lustrum-protocol`, with its build dependency.

The largest change since the last release decides what the next one is called:

| Commit | Before 1.0 | From 1.0 on |
|---|---|---|
| `feat!:`, any other type with `!`, or a `BREAKING CHANGE:` footer | 0.1.4 to 0.2.0 | 1.2.3 to 2.0.0 |
| `feat:` | 0.1.4 to 0.1.5 | 1.2.3 to 1.3.0 |
| Any other | 0.1.4 to 0.1.5 | 1.2.3 to 1.2.4 |

- **Mark a commit as breaking if users must act,** and say in its body what they must do. Examples are a command, option or configuration key that is renamed or removed, and JSON output that changes its shape. A change of the protocol or the database needs none, because Lustrum replaces its own service and migrates its own database.
- **A release is an annotated tag** on `main`, such as `v0.1.1`, with the version that the previews before it have named. 1.0.0 is the exception: only its tag brings it. Never create or push such a tag unless asked.
- **Without Git's data** a build is 0.0.0, which is older than every other. `LUSTRUM_VERSION` sets the version by hand.
