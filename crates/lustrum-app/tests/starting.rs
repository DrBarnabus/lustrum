use std::{
    path::{Path, PathBuf},
    process::Command,
};
#[cfg(target_os = "linux")]
use std::{
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

/// If it ever opened its window here, it would have a home and sources of its own.
fn app(folder: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lustrum-app"));
    command
        .env("LUSTRUM_HOME", home(folder))
        .env("CLAUDE_CONFIG_DIR", folder.join("sessions"));
    command
}

fn home(folder: &Path) -> PathBuf {
    folder.join("home")
}

/// The scripts that install and remove it tell it from other programs by this.
#[test]
fn it_says_its_version_without_using_any_folder() {
    let folder = tempfile::tempdir().unwrap();
    let output = app(folder.path()).arg("--version").output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim_end(),
        concat!("lustrum-app ", env!("CARGO_PKG_VERSION"))
    );
    assert!(!home(folder.path()).exists());
}

#[test]
fn it_refuses_what_it_does_not_understand() {
    let folder = tempfile::tempdir().unwrap();
    let output = app(folder.path()).arg("--no-such-option").output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8(output.stderr).unwrap().contains("--no-such-option"));
}

#[cfg(windows)]
#[test]
fn it_writes_its_shortcut_without_using_any_folder() {
    let folder = tempfile::tempdir().unwrap();
    let shortcut = folder.path().join("Lustrum.lnk");
    let write = |to: &Path| app(folder.path()).arg("--write-shortcut").arg(to).output().unwrap();
    let output = write(&shortcut);
    assert!(output.status.success(), "{output:?}");
    assert!(shortcut.exists());

    let output = write(&folder.path().join("missing").join("Lustrum.lnk"));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("can't be written"));
    assert!(!home(folder.path()).exists());
}

/// It must say what is missing, instead of waiting behind a window that nobody can see.
#[cfg(target_os = "linux")]
#[test]
fn without_a_display_server_it_says_so_and_fails() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = app(folder.path())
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
