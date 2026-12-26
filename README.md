# Lustrum

Simple, fast, local agent analytics for Claude Code: where did the time, tokens and money go?

> **Status:** early development. There is nothing to install yet.

Lustrum reads the session files Claude Code already writes and turns them into numbers you can explore.

- **`lustrum`**: a command line tool, so agents can check their own usage.
- **`lustrum-app`**: a native desktop app built with [GPUI](https://gpui.rs).
- **`lustrumd`**: a background service that collects the data and answers both.

Today `lustrumd` imports your sessions into a local database, and keeps up with new ones for as long as it runs. It also answers questions about them, and about how it is doing, from other programs of the same user, over a named pipe on Windows and a Unix socket elsewhere, but nothing shows the numbers yet. `lustrum` can only [control `lustrumd`](#controlling-the-service).

## Principles

- **Numbers only.** No AI analysis, and it never spends your tokens.
- **Private.** Everything stays on your machine, with no telemetry. Lustrum keeps numbers, plus session titles, file paths, branch names and short tool descriptions, such as `cargo build` or the site a page was fetched from. It never keeps prompts, replies or file contents.
- **Fast.** Quick to open, quick to filter, and it keeps up with running sessions.
- **Small.** It does a few things well.

Windows, macOS and Linux are all supported targets.

## Running it from a checkout

Set `LUSTRUM_HOME` to a folder for everything that `lustrumd` writes, so that it stays apart from any other copy. It stops with Ctrl+C. The first build takes several minutes, because it compiles DuckDB.

```sh
LUSTRUM_HOME=/path/to/a/folder cargo run --release --bin lustrumd
```

In PowerShell, set the variable first: `$env:LUSTRUM_HOME = "C:\path\to\a\folder"`. A development build, without `--release`, doesn't start without it.

It reads `~/.claude`, or `CLAUDE_CONFIG_DIR` if that is set, and never writes to it. To collect from somewhere else, or to change what a model costs, put a `config.toml` in the configuration folder. `lustrumd` takes up changes to it within a few seconds, without a restart. If it can't understand the file, it doesn't start, or goes on with what the file said before if it is already running, and logs what is wrong. If the file is deleted or emptied, or names no source any more, `lustrumd` goes back to the default folder after a minute.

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

What was collected from a source stays when you remove it, or point it at another folder.

### Controlling the service

`lustrum` runs the `lustrumd` beside it in the background, so build both with `cargo build --release --workspace`. They are then in `target/release`.

| Command | |
|---|---|
| `lustrum service start` | Starts the service, unless it runs already |
| `lustrum service stop` | Stops it |
| `lustrum service restart` | Stops it, if it runs, and starts it again |
| `lustrum service enable` | Starts it whenever you log in, from where it is now, and saves the folders of this shell |
| `lustrum service disable` | No longer starts it when you log in. One that runs goes on. |

`enable` adds an entry named `Lustrum` to the `Run` key of your part of the Windows registry, a file to `~/Library/LaunchAgents` on macOS, or a systemd unit to `~/.config/systemd/user` on Linux. None of them needs an administrator. Run it again after you move the programs. A Linux system without systemd can't start `lustrumd` at login, and `enable` says so. If you have turned Lustrum off in Windows' settings, it stays off, and `enable` says so. On macOS, `enable` can't see whether you have turned it off under System Settings > General > Login Items, so look there if it doesn't start.

A copy with a `LUSTRUM_HOME` of its own can't be started at login, and neither can a development build.

The exit code is 0 for success, 1 for a failure, 2 for invalid arguments, and 3 if the service couldn't be started or reached.

### Folders

They are the same on Windows, macOS and Linux:

| | With `LUSTRUM_HOME` | Without it |
|---|---|---|
| Configuration | `$LUSTRUM_HOME` | `$XDG_CONFIG_HOME/lustrum`, or `~/.config/lustrum` |
| Database and logs | `$LUSTRUM_HOME/data` | `$XDG_DATA_HOME/lustrum`, or `~/.local/share/lustrum` |
| State | `$LUSTRUM_HOME/state` | `~/.local/state/lustrum` |

The first start saves which configuration, data and Claude Code folders it uses in `folders.toml` in the state folder. Every later start uses the same ones, even if `XDG_CONFIG_HOME`, `XDG_DATA_HOME` or `CLAUDE_CONFIG_DIR` has changed. To use the folders that these variables name now, run `lustrum service enable`, which also restarts a service that runs with others. It doesn't move the database. If there is no database in the saved data folder, it warns and creates a new one. Another `LUSTRUM_HOME` is a separate copy with folders of its own. On macOS and Linux its path can have at most 80 bytes, because a socket is created in the state folder. There, `lustrumd` also refuses to start as root if the home it would use belongs to another user, so don't run it with `sudo`.

`lustrumd` logs to standard error and to the `logs` folder beside the database. It starts a new file each day in UTC, and keeps the last 7. A start that fails before it knows the data folder is logged in the `logs` folder in the state folder instead. The log never names a file unless `LUSTRUM_LOG` is set to `debug`.

## Licence

Licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT licence](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.
