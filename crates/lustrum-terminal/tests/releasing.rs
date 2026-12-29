#![cfg(windows)]
#![allow(
    clippy::unwrap_used,
    reason = "clippy.toml allows it only in test functions, not in their helpers"
)]

use std::{
    env,
    fs::{File, OpenOptions},
    io::{self, IsTerminal, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Command, Stdio},
};

use lustrum_terminal::ParentTerminal;

const THIS_TEST: &str = "a_released_terminal_is_let_go_and_a_redirected_log_goes_on";
const ROLE: &str = "LUSTRUM_TEST_ROLE";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// This program starts itself as a terminal without a window, which starts it again as a program without a console.
#[test]
fn a_released_terminal_is_let_go_and_a_redirected_log_goes_on() {
    match env::var(ROLE).as_deref() {
        Ok("terminal") => {
            let status = this_test_as("program", DETACHED_PROCESS)
                .stdout(terminal().unwrap())
                .status()
                .unwrap();
            assert!(status.success());
        }
        Ok(_) => use_and_release_the_terminal(),
        Err(_) => {
            let output = this_test_as("terminal", CREATE_NO_WINDOW)
                .stderr(Stdio::piped())
                .output()
                .unwrap();
            let log = String::from_utf8(output.stderr).unwrap();
            assert!(output.status.success(), "{log}");
            assert_eq!(log, "attached\nreleased\n");
        }
    }
}

fn this_test_as(role: &str, creation_flags: u32) -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--exact", THIS_TEST])
        .env(ROLE, role)
        .stdin(Stdio::null())
        .creation_flags(creation_flags);
    command
}

fn use_and_release_the_terminal() {
    assert!(terminal().is_err());
    let parent_terminal = ParentTerminal::attach();
    assert!(terminal().is_ok());
    assert!(io::stdout().is_terminal());
    io::stderr().write_all(b"attached\n").unwrap();

    parent_terminal.release();
    assert!(terminal().is_err());
    assert!(io::stdout().as_raw_handle().is_null());
    io::stderr().write_all(b"released\n").unwrap();
}

fn terminal() -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open("CONOUT$")
}
