#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod support;

use std::{env, process::Stdio, thread};

use libtest_mimic::{Arguments, Trial};
use lustrum_daemon::{Claim, Config, Daemon, Environment, Inbox, Limits, log_to_files, set_up_process};
use support::{Home, WORKER_PROGRAM, isolated, logged_by};

const PANICKING: &str = "--collect-and-panic";
const SECRET: &str = "Zebra";

/// This program is also the `lustrumd` that panics.
fn main() {
    if env::args().nth(1).as_deref() == Some(PANICKING) {
        return collect_and_panic();
    }
    let trial = Trial::test("a_panic_in_any_thread_ends_the_process_without_being_quoted", || {
        a_panic_in_any_thread_ends_the_process_without_being_quoted();
        Ok(())
    });
    libtest_mimic::run(&Arguments::from_args(), vec![trial]).exit()
}

fn collect_and_panic() {
    set_up_process();
    let claim = Claim::take(&Environment::read().unwrap()).unwrap();
    log_to_files(claim.folders.data.logs(), "lustrumd");
    let config = Config::read(&claim.folders.config_file(), &claim.folders.default_source).unwrap();
    let mut daemon = Daemon::start(claim, WORKER_PROGRAM.into(), Limits::default()).unwrap();
    thread::Builder::new()
        .name("reader".to_owned())
        .spawn(|| panic!("{SECRET}"))
        .unwrap();
    daemon.collect(&config, Inbox::default()).unwrap();
}

fn a_panic_in_any_thread_ends_the_process_without_being_quoted() {
    let home = Home::new();

    let output = isolated(env::current_exe().unwrap())
        .arg(PANICKING)
        .env("LUSTRUM_HOME", home.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();

    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(101), "{log}");
    assert!(output.stdout.is_empty());
    for log in [log, logged_by("lustrumd", &home.data())] {
        assert!(
            log.contains("panics.rs:") && log.contains(r#"thread="reader""#),
            "{log}"
        );
        assert!(!log.contains(SECRET), "{log}");
    }
}
