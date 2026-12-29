use std::process::Command;
#[cfg(target_os = "linux")]
use std::{
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

fn app() -> Command {
    Command::new(env!("CARGO_BIN_EXE_lustrum-app"))
}

/// The scripts that install and remove it tell it from other programs by this.
#[test]
fn it_says_its_version_without_using_any_folder() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("home");
    let output = app().arg("--version").env("LUSTRUM_HOME", &home).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim_end(),
        concat!("lustrum-app ", env!("CARGO_PKG_VERSION"))
    );
    assert!(!home.exists());
}

#[test]
fn it_refuses_what_it_does_not_understand() {
    let output = app().arg("--no-such-option").output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8(output.stderr).unwrap().contains("--no-such-option"));
}

/// It must say what is missing, instead of waiting behind a window that nobody can see.
#[cfg(target_os = "linux")]
#[test]
fn without_a_display_server_it_says_so_and_fails() {
    let mut app = app()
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
