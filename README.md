# Lustrum

Simple, fast, local agent analytics for Claude Code: where did the time, tokens and money go?

> **Status:** early development. There is nothing to install yet.

Lustrum reads the session files Claude Code already writes and turns them into numbers you can explore.

- **`lustrum`**: a command line tool, so agents can check their own usage.
- **`lustrum-app`**: a native desktop app built with [GPUI](https://gpui.rs).
- **`lustrumd`**: a background service that collects the data and answers both.

## Principles

- **Numbers only.** No AI analysis, and it never spends your tokens.
- **Private.** Everything stays on your machine, with no telemetry. Lustrum keeps numbers, plus session titles, file paths, branch names and short tool descriptions, such as `cargo build` or the site a page was fetched from. It never keeps prompts, replies or file contents.
- **Fast.** Quick to open, quick to filter, and it keeps up with running sessions.
- **Small.** It does a few things well.

Windows, macOS and Linux are all supported targets.

## Licence

Licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT licence](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.
