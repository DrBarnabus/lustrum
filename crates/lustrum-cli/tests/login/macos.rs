use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

use super::{eventually, output_of};

const LABEL: &str = "io.github.drbarnabus.lustrumd";

fn file() -> PathBuf {
    let folder = env::home_dir().unwrap().join("Library").join("LaunchAgents");
    folder.join(format!("{LABEL}.plist"))
}

fn user() -> String {
    let id = output_of(Command::new("id").arg("-u"));
    format!("gui/{}", id.trim_end())
}

fn job() -> String {
    format!("{}/{LABEL}", user())
}

fn state() -> String {
    output_of(Command::new("launchctl").args(["print", &job()]))
}

pub fn is_registered() -> bool {
    file().exists()
}

pub fn assert_is_registered(service: &Path) {
    output_of(Command::new("plutil").arg("-lint").arg(file()));
    let program = output_of(
        Command::new("plutil")
            .args(["-extract", "ProgramArguments.0", "raw", "-o", "-"])
            .arg(file()),
    );
    assert_eq!(program.trim_end(), service.to_str().unwrap());
}

/// Logging in loads every file in that folder.
pub fn start_as_at_login() {
    output_of(Command::new("launchctl").arg("bootstrap").arg(user()).arg(file()));
}

pub fn assert_has_started(service: &Path) {
    let state = state();
    assert!(state.contains("state = running"), "{state}");
    assert!(state.contains(service.to_str().unwrap()), "{state}");
}

pub fn start_again() {
    output_of(Command::new("launchctl").args(["kickstart", &job()]));
}

pub fn assert_has_found_another() {
    eventually("the second service has ended", || {
        state().contains("last exit code = 3")
    });
}

pub fn forget() {
    let _ = Command::new("launchctl").args(["bootout", &job()]).output();
}
