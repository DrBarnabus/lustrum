//! Kills `lustrumd` and its analytics worker at random moments, over and over in one data folder. Nothing that was
//! committed may be lost, and the worker's copy must never differ from the database.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod campaign;
mod checks;
#[path = "../../../lustrum-query/src/tests/comparison.rs"]
mod comparison;
mod copy;
mod lustrumd;
mod platform;
mod reference;
mod report;
mod service;
mod sqlite;
#[path = "../support/mod.rs"]
mod support;

use std::env;

use clap::Parser;
use libtest_mimic::{Arguments, Trial};

use campaign::Campaign;

/// This program is also the `lustrumd` that it kills.
fn main() {
    // No test filter starts with a dash.
    match env::args().nth(1).as_deref() {
        Some("--resume-after") => service::run(&service::Arguments::parse()),
        Some("--rounds") => Campaign::parse().run(),
        _ => {
            let short = Trial::test("no_kill_loses_a_commit_or_makes_the_copy_differ", || {
                Campaign::short().run();
                Ok(())
            });
            libtest_mimic::run(&Arguments::from_args(), vec![short]).exit()
        }
    }
}
