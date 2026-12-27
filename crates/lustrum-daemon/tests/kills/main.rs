//! Kills `lustrumd` and its analytics worker at random moments, over and over in one data folder. Nothing that was
//! committed may be lost, and the worker's copy must never differ from the database.
//!
//! Then does the same to one that collects from changing sessions, while clients ask it and start it again, it reads
//! everything again and its configuration changes. It must end up with what importing the sessions once gives.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod answers;
mod campaign;
mod checks;
mod clients;
mod collecting;
#[path = "../../../lustrum-query/src/tests/comparison.rs"]
mod comparison;
mod copy;
#[allow(dead_code)]
#[path = "../../../lustrum-collect/src/claude_code/collector/tests/database.rs"]
mod database;
mod facts;
#[allow(dead_code)]
#[path = "../../../lustrum-collect/src/claude_code/tests/fixtures.rs"]
mod fixtures;
mod lustrumd;
mod platform;
mod programs;
mod random;
mod reference;
mod report;
mod running;
mod service;
mod sessions;
mod settings;
mod sqlite;
#[path = "../support/mod.rs"]
mod support;

use std::env;

use clap::Parser;
use libtest_mimic::{Arguments, Trial};

use campaign::Campaign;

/// This program is also the `lustrumd` that it kills, the clients that start one, and whoever has a session open.
fn main() {
    // No test filter starts with a dash.
    match env::args().nth(1).as_deref() {
        Some("--resume-after") => service::run(&service::Arguments::parse()),
        Some(clients::MODE) => clients::run(env::args().nth(2).unwrap().parse().unwrap()),
        Some(running::MODE) => running::keep_a_session_open(),
        Some("--rounds") => {
            let campaign = Campaign::parse();
            campaign.run();
            collecting::Campaign::from(campaign).run();
        }
        _ => {
            let short = Trial::test("no_kill_loses_a_commit_or_makes_the_copy_differ", || {
                Campaign::short().run();
                Ok(())
            });
            let collecting = Trial::test("no_kill_loses_or_repeats_what_is_collected", || {
                collecting::Campaign::short().run();
                Ok(())
            });
            libtest_mimic::run(&Arguments::from_args(), vec![short, collecting]).exit()
        }
    }
}
