# Lustrum

[![GitHub Release][gh-release-badge]][gh-release]
[![Build Status][gh-actions-badge]][gh-actions]
[![Licence: MIT OR Apache-2.0][licence-badge]][licence]

Where did the time, tokens and money of your Claude Code sessions go?

![The Overview of the app with made-up numbers: what 30 days cost, a chart of the cost per day by model, tables by project, model and subagent type, and which sessions run now](docs/pictures/overview-dark.png)

Lustrum reads the session files that Claude Code already writes, and shows them as numbers: in a desktop app, and on the command line, where an agent can ask too. It answers questions such as:

- What did I use this month, on which projects and models, and what would it have cost through the API?
- What are my sessions doing right now, and does one of them wait for me?
- Which commands are slow, which tools fail, and what fills the context?
- What was inefficient, and how much could it have cost me at most?

It runs on Windows, macOS and Linux. Lustrum is an independent project, and isn't affiliated with Anthropic, who make Claude Code.

## Installing

> **Until 0.2.0 is released, only [building from source](docs/installing.md#building-from-source) works.**

| | Install or upgrade |
|---|---|
| Windows, in PowerShell | `irm https://github.com/DrBarnabus/lustrum/releases/latest/download/install.ps1 \| iex` |
| macOS, Linux and Git Bash | `curl -fsSL https://github.com/DrBarnabus/lustrum/releases/latest/download/install.sh \| bash` |

It needs no administrator. It installs the app, the command line tool and a background service, which starts when you log in. Then open Lustrum from your applications, or a new terminal for `lustrum`. If the terminal doesn't find it, [add its folder to your PATH](docs/installing.md#path).

[Installing](docs/installing.md) says which systems it is for, what the script does, how to check the download, and how to remove everything again. The programs aren't signed, which [some systems object to](docs/installing.md#warnings-of-your-system).

## Privacy

- **It reads** Claude Code's folder, `~/.claude`, and Git's own files in your project folders, to tell projects and worktrees apart. It writes nothing there, unless you ask it to install [its skill for agents](docs/agents.md#the-skill) in Claude Code's folder.
- **It keeps** numbers, session titles, file paths, branch names and short descriptions of tool calls, such as `cargo build` or the site that a page came from. It doesn't store prompts, replies or file contents. The numbers and names are in a database on your computer, also after Claude Code has deleted the session.
- **It sends** no telemetry. A minute after the service starts, and then once a day, it asks GitHub whether there is a newer release, which [you can turn off](docs/configuration.md#newer-releases). It only downloads [newer prices](docs/configuration.md#newer-prices) if you ask for them.
- **It never calls a model,** so it doesn't spend your tokens. What it calls inefficient comes from [fixed rules](docs/numbers.md#findings).

## Three examples

What did the last seven days cost, by model?

```console
$ lustrum report --by model --since 7d
2026-12-25 to 2026-12-31 (Europe/London), API-equivalent cost
by model
 model               cost  input  output  cache read  write 5m  write 1h  hit rate  sessions   active
 claude-opus-5-6    $4.74  1.54K     40K        5.7M         0      349K     94.2%         3  22m 36s
 claude-sonnet-5-6  $3.69  3.61K     90K       10.3M       34K      418K     95.8%         6  39m 40s
 total              $8.44  5.15K    131K       16.0M       34K      767K     95.2%         8    1h 1m
a session and its time can count in several rows, so these can add up to more than the total
```

The cost is what the same work would cost at API list prices. A subscription doesn't charge that.

What was inefficient in one project?

```console
$ lustrum findings --since 7d --project tidewater
...
- low-cache-hit, main thread, 2026-12-30 11:18: 1 message read 0 of 102K context tokens from the cache, and began over 1 hour (the cache's lifetime) after the one before; at most $0.79 avoidable
- repeated-failure, main thread, 2026-12-30 10:11 to 2026-12-30 10:13: Bash `cargo test` failed 3 times in a row
...
```

And what has the session that I am in used so far? Ask Claude Code to run `lustrum session`.

## Read on

| Page | |
|---|---|
| [Installing](docs/installing.md) | Upgrading, uninstalling, building from source, and backing up the database |
| [The app](docs/app.md) | What each page shows, the filter, the timeline and the keys |
| [The command line](docs/command-line.md) | Every command, its output and its exit codes |
| [Configuration](docs/configuration.md) | More than one source, WSL, prices, updates, folders and logs |
| [Agents](docs/agents.md) | The guide and the skill, and agents in WSL or a sandbox |
| [How the numbers are worked out](docs/numbers.md) | What each number means, and what Lustrum can't know |

Something doesn't work, or a number looks wrong? [Report it](https://github.com/DrBarnabus/lustrum/issues/new?template=problem.yml). [CONTRIBUTING.md](CONTRIBUTING.md) says how to send a change, and [SECURITY.md](SECURITY.md) how to report a security problem privately.

## Licence

Licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT licence](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.

<!-- Badges -->
[gh-release-badge]: https://img.shields.io/github/v/release/DrBarnabus/lustrum?color=g&style=for-the-badge
[gh-release]: https://github.com/DrBarnabus/lustrum/releases/latest
[gh-actions-badge]: https://img.shields.io/github/actions/workflow/status/DrBarnabus/lustrum/ci.yml?logo=github&branch=main&style=for-the-badge
[gh-actions]: https://github.com/DrBarnabus/lustrum/actions/workflows/ci.yml?query=branch%3Amain
[licence-badge]: https://img.shields.io/badge/licence-MIT%20OR%20Apache--2.0-g?style=for-the-badge
[licence]: #licence
