# Contributing

Issues and pull requests are welcome. For anything large, such as a new page, command or setting, open an issue first, so that we can agree on it before you build it. Lustrum is small on purpose.

Report security problems [privately](SECURITY.md).

## Building

You need what [installing from source](README.md#installing) needs, and for the checks:

- [just](https://github.com/casey/just), [cargo-nextest](https://nexte.st) and [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)
- on Windows, [Git for Windows](https://git-scm.com/download/win) in its default folder, because `just` uses its Bash

If your fork lacks the tags, run `git fetch https://github.com/DrBarnabus/lustrum.git --tags`, because the version comes from them.

[Developing](README.md#developing) says how to run a development copy beside an installed one.

## Checks

`just check` must pass. It checks the formatting, runs Clippy and the tests, and checks the dependencies' licences, advisories and sources. `just` lists each check by itself.

CI also runs Clippy and the tests on Windows, macOS and Linux, once a maintainer has approved the run. Changes to Markdown alone don't start it.

[AGENTS.md](AGENTS.md) has the rules for the architecture, the code and the tests. They apply to people as much as to agents.

## Test data

Never commit a real transcript, or any text taken from one. A fixture copies the structure of real records, and every value in it is made up.

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org), with one change in each commit. The types [decide the next version](AGENTS.md#versions), so mark a change as breaking if users must act.
- Write British English.
- Fill in the pull request template.

Contributions are [licensed](README.md#licence) like the rest of Lustrum.
