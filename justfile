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
    cargo clippy --workspace --all-targets --all-features --keep-going --quiet -- -D warnings

[doc("Run the tests, then the doctests")]
test: nextest doctest

[doc("Run the tests")]
nextest:
    cargo nextest run --workspace --tests --cargo-quiet

[doc("Run the doctests")]
doctest:
    cargo test --workspace --doc --quiet

[doc("Kill lustrumd and its worker for many rounds, and check that nothing is lost")]
kills rounds="500" seed="1" events="20000":
    cargo test --workspace --quiet --test kills -- --rounds {{ rounds }} --seed {{ seed }} --events {{ events }}

[doc("Measure the storage on the standard dataset, and print the results as Markdown")]
bench-storage samples="8" seed="1" events="2000000":
    cargo build --workspace --release --locked --quiet --bin lustrumd --bin storage-bench
    cargo run --release --locked --quiet --bin storage-bench -- --samples {{ samples }} --seed {{ seed }} --events {{ events }}

[doc("Measure how long the desktop app takes to start and to change its page or filter. With `visible`, its windows show. `--trial` only tries it out")]
bench-app windows="hidden" *options:
    cargo build --workspace --release --locked --quiet --bin lustrumd --bin storage-bench --bin lustrum-app
    cargo build --package lustrum-app --release --locked --quiet --example end_to_end
    cargo run --release --locked --quiet --bin storage-bench -- app {{ quote(windows) }} {{ options }}

[doc("Measure how soon the desktop app shows what ten busy sessions do, and the processor time of everything that runs. With `visible`, its windows show. `--polled` follows only Live, with a polled source, and `--trial` only tries it out")]
bench-busy windows="hidden" *options:
    cargo build --workspace --release --locked --quiet --bin lustrumd --bin storage-bench
    cargo build --package lustrum-app --release --locked --quiet --example end_to_end
    cargo run --release --locked --quiet --bin storage-bench -- busy {{ quote(windows) }} {{ options }}

[doc("Measure the frames of Live with ten busy sessions and of Efficiency with 1,000 compactions. `--trial` only tries it out")]
bench-frames *options:
    cargo build --package lustrum-app --release --locked --quiet --example live_speed --example efficiency_speed
    cargo run --package lustrum-app --release --locked --quiet --example live_speed -- {{ options }}
    cargo run --package lustrum-app --release --locked --quiet --example efficiency_speed -- {{ options }}

[doc("Measure the first import of your Claude Code folder, or of another one, and print the results as Markdown")]
bench-import samples="5" folder="":
    cargo build --workspace --release --locked --quiet --bin lustrumd --bin storage-bench
    cargo run --release --locked --quiet --bin storage-bench -- first-import --samples {{ samples }} {{ if folder == "" { "" } else { "--folder " + quote(folder) } }}

[doc("Measure how soon a client hears of what happens in ten busy sessions, and print the results as Markdown")]
bench-running seconds="60" calls="2000":
    cargo build --workspace --release --locked --quiet --bin lustrumd --bin storage-bench
    cargo run --release --locked --quiet --bin storage-bench -- running-sessions --seconds {{ seconds }} --calls {{ calls }}

[doc("Show what is new in LiteLLM's price list since the bundled prices were last compared with it")]
prices:
    cargo run --release --locked --quiet --bin price-history

[doc("Compare computed with recorded totals over your own Claude Code sessions, which are only read")]
reconcile folder="":
    @cargo run --release --locked --quiet --bin reconcile -- {{ if folder == "" { "" } else { quote(folder) } }}

[doc("Make the icon files of the desktop app again, after a change to the drawings of the logo")]
icons:
    cargo run --locked --quiet --package lustrum-icons

[doc("Make the pictures of the desktop app in the documentation again, after a change of how it looks")]
pictures:
    cargo run --locked --quiet --package lustrum-pictures

[doc("Write the licence notices of everything that is linked into the programs to target/THIRD-PARTY-NOTICES, with cargo-about")]
notices *options:
    cargo run --locked --quiet --package lustrum-notices -- {{ options }}

[doc("Build this checkout and install it for you, or upgrade what is installed")]
install:
    @scripts/install.sh --from-source

[doc("Run a development copy of the service until Ctrl+C, apart from an installed one")]
dev:
    cargo build --package lustrum-daemon --package lustrum-cli
    LUSTRUM_HOME=target/dev-home target/debug/lustrumd

[doc("Build for release with the lockfile as it is")]
build-release:
    cargo build --workspace --release --locked

[doc("Check dependency licences, advisories and sources")]
deny:
    cargo deny --log-level error check
