# Lustrum

Simple, fast, local agent analytics for Claude Code: where did the time, tokens and money go?

> **Status:** early development. There is nothing to install yet.

Lustrum reads the session files Claude Code already writes and turns them into numbers you can explore.

- **`lustrum`**: a command line tool, so agents can check their own usage.
- **`lustrum-app`**: a native desktop app built with [GPUI](https://gpui.rs).
- **`lustrumd`**: a background service that collects the data and answers both.

Today only `lustrumd` does anything: it imports your sessions into a local database, and keeps up with new ones for as long as it runs. Nothing shows the numbers yet.

## Principles

- **Numbers only.** No AI analysis, and it never spends your tokens.
- **Private.** Everything stays on your machine, with no telemetry. Lustrum keeps numbers, plus session titles, file paths, branch names and short tool descriptions, such as `cargo build` or the site a page was fetched from. It never keeps prompts, replies or file contents.
- **Fast.** Quick to open, quick to filter, and it keeps up with running sessions.
- **Small.** It does a few things well.

Windows, macOS and Linux are all supported targets.

## Running it from a checkout

`lustrumd` keeps everything in the folder that `LUSTRUM_HOME` names, and stops with Ctrl+C. The first build takes several minutes, because it compiles DuckDB.

```sh
LUSTRUM_HOME=/path/to/a/folder cargo run --release --bin lustrumd
```

In PowerShell, set the variable first: `$env:LUSTRUM_HOME = "C:\path\to\a\folder"`.

It reads `~/.claude`, or `CLAUDE_CONFIG_DIR` if that is set, and never writes to it. To collect from somewhere else, or to change what a model costs, put a `config.toml` in the same folder. It is read at the start.

```toml
[[source]]
name = "windows"
path = "~/.claude"

[[source]]
name = "wsl"
path = '\\wsl.localhost\Ubuntu\home\me\.claude'

[prices.models."claude-example"]
input = 5.0          # dollars per million tokens
output = 25.0
cache_read = 0.5     # calls that need a rate you leave out get no cost
cache_write_5m = 6.25
cache_write_1h = 10.0
web_search = 0.01    # dollars per search
from = 2026-12-01    # optional; without it, applies to all dates
```

A price here replaces everything that Lustrum knows about the price of that model from then on: calls in fast mode or limited to one region get no cost, and calls with a long context cost the normal rates.

The log never names a file unless `LUSTRUM_LOG` is set to `debug`.

## Licence

Licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT licence](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.
