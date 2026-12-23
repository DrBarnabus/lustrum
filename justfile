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
test:
    cargo nextest run --workspace --cargo-quiet
    cargo test --workspace --doc --quiet

[doc("Check dependency licences, advisories and sources")]
deny:
    cargo deny --log-level error check
