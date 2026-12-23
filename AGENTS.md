# Lustrum

A fast, native, local analytics tool for Claude Code sessions, written in Rust. `lustrumd` collects and stores. The `lustrum` CLI and the `lustrum-app` desktop app ask it questions.

## Principles

- **Numbers only.** Never call a model or spend the user's tokens. Findings come from fixed, documented rules.
- **Private by default.** No telemetry, and no network calls unless the user asks for one.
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

## Code

- Typed errors. No `unwrap` or `expect` outside tests.
- `unsafe` only in a designated platform module, with a `// SAFETY:` comment.
- `tracing` for logging. Paths, titles and descriptors only at debug level.
- **Keep comments to a minimum.** Code should explain itself through names, types and structure. The only acceptable comments are `// SAFETY:` comments and invariants that aren't obvious from the code alone. Never describe what the code does, why it changed or how it got here.
- Comments and docs never refer to files outside this repository.
- British English everywhere.

## README

Keep `README.md` true to what the project does today. A change that alters what users can install, run or see updates it in the same commit.

## Checks

`just check` must pass before a change is finished. `just` lists the individual checks.

## Tests

- **Fixtures must be realistic and based on evidence.** Copy the structure of real records, including their types, fields, order and quirks, and replace every value with made-up content. Never invent a record shape you haven't seen in a real file.
- Never commit a real transcript, or any text taken from one.
- Never touch the real `~/.claude` or an installed Lustrum. Set `LUSTRUM_HOME` to a temporary folder.

## Git

- Conventional Commits, one change per commit.
- Pull requests use the template.
