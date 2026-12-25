#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod support;

use std::{
    env,
    process::{Command, Stdio},
    thread,
};

use libtest_mimic::{Arguments, Trial};
use lustrum_daemon::{Config, Daemon, Folders, Inbox, Limits, set_up_process};
use support::{Home, WORKER_PROGRAM};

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
    let folders = Folders::from_environment().unwrap();
    let config = Config::read(&folders.config_file()).unwrap();
    let mut daemon = Daemon::start(&folders.data, WORKER_PROGRAM.into(), Limits::default()).unwrap();
    thread::Builder::new()
        .name("reader".to_owned())
        .spawn(|| panic!("{SECRET}"))
        .unwrap();
    daemon.collect(&config, Inbox::default()).unwrap();
}

fn a_panic_in_any_thread_ends_the_process_without_being_quoted() {
    let home = Home::new();

    let output = Command::new(env::current_exe().unwrap())
        .arg(PANICKING)
        .env("LUSTRUM_HOME", home.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();

    let log = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(101), "{log}");
    assert!(
        log.contains("panics.rs:") && log.contains(r#"thread="reader""#),
        "{log}"
    );
    assert!(!log.contains(SECRET) && output.stdout.is_empty(), "{log}");
}
