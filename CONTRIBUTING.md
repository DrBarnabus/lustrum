# Contributing

Issues and pull requests are welcome. For anything large, such as a new page, command or setting, open an issue first, so that we can agree on it before you build it. Lustrum is small on purpose.

Report security problems [privately](SECURITY.md).

## Building

You need what [building from source](docs/installing.md#building-from-source) needs, and for the checks:

- [just](https://github.com/casey/just) 1.56 or later, [cargo-nextest](https://nexte.st) and [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)
- on Windows, [Git for Windows](https://git-scm.com/download/win) in its default folder, because `just` uses its Bash

If your fork lacks the tags, run `git fetch https://github.com/DrBarnabus/lustrum.git --tags`, because the version comes from them.

## A development copy

`just dev` builds a development copy and runs its service until you press Ctrl+C. It keeps everything in `target/dev-home`, so it can run beside an installed copy. It collects from your own `~/.claude`, unless you say otherwise with a `config.toml` in that folder.

To control it from another terminal, set `LUSTRUM_HOME` to that folder, and use `target/debug/lustrum`. A development build doesn't start without that variable. To see the app with the same data, set it as well and run `cargo run --package lustrum-app`.

## Files that are made

- **The icon files for Windows and macOS** come from the drawings of the logo in `crates/lustrum-app/icons/logo`. `just icons` makes them again after a change.
- **The pictures in `docs/pictures`** show made-up numbers. `just pictures` makes them again after a change of how the app looks, without opening a window. They have the window buttons of your system and the scale of your display, so make them on Windows, at 150%.
- **The licences of everything that is linked into the programs** are written to `target/THIRD-PARTY-NOTICES` by `just notices`, and each release carries them. It needs [cargo-about](https://github.com/EmbarkStudios/cargo-about). What that can't find is collected in `tools/notices`. If an update of a dependency leaves a licence unclear, `just notices` or a test says so, and `tools/notices/notices.toml` is the file to change. After a change to a collected text, `cargo test --package lustrum-notices -- --ignored` downloads every source and compares them.

## Checks

`just check` must pass. It checks the formatting, runs Clippy and the tests, and checks the dependencies' licences, advisories and sources. `just` lists each check by itself.

CI also runs Clippy and the tests on Windows, macOS and Linux, once a maintainer has approved the run. Changes to Markdown or the pictures alone don't start it.

[AGENTS.md](AGENTS.md) has the rules for the architecture, the code and the tests. They apply to people as much as to agents.

## Test data

Never commit a real transcript, or any text taken from one. A fixture copies the structure of real records, and every value in it is made up.

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org), with one change in each commit. The types [decide the next version](AGENTS.md#versions), so mark a change as breaking if users must act.
- Write British English.
- Fill in the pull request template.

Contributions are [licensed](README.md#licence) like the rest of Lustrum.
