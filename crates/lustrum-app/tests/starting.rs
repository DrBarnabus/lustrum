//! The app must say what is missing, instead of waiting behind a window that nobody can see.
#![cfg(target_os = "linux")]

use std::{
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[test]
fn without_a_display_server_it_says_so_and_fails() {
    let mut app = Command::new(env!("CARGO_BIN_EXE_lustrum-app"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let started_at = Instant::now();
    while app.try_wait().unwrap().is_none() {
        if started_at.elapsed() > Duration::from_secs(60) {
            app.kill().unwrap();
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }

    let output = app.wait_with_output().unwrap();
    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("neither WAYLAND_DISPLAY nor DISPLAY is set"), "{said}");
}
