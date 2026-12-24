[windows]
set shell := ["C:/Program Files/Git/bin/bash.exe", "-cu"]

_default:
    @just --list --unsorted

[doc("Run every check")]
check: fmt-check lint test deny

[doc("Format the code")]
fmt:
    cargo fmt --all

[doc("Check formatting")]
fmt-check:
    cargo fmt --all --check

[doc("Run Clippy with warnings denied")]
lint:
    cargo clippy --workspace --all-targets --all-features --quiet -- -D warnings

[doc("Run the tests, then the doctests")]
test: nextest doctest

[doc("Run the tests")]
nextest:
    cargo nextest run --workspace --cargo-quiet

[doc("Run the doctests")]
doctest:
    cargo test --workspace --doc --quiet

[doc("Build for release with the lockfile as it is")]
build-release:
    cargo build --workspace --release --locked

[doc("Check dependency licences, advisories and sources")]
deny:
    cargo deny --log-level error check
