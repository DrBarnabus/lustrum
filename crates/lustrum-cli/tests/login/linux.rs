use std::{path::Path, process::Command};

use super::{eventually, output_of};

const UNIT: &str = "lustrumd.service";

fn systemctl(arguments: &[&str]) -> String {
    output_of(Command::new("systemctl").arg("--user").args(arguments))
}

fn property(name: &str) -> String {
    systemctl(&["show", "--value", "--property", name, UNIT])
        .trim_end()
        .to_owned()
}

pub fn is_registered() -> bool {
    property("LoadState") != "not-found"
}

pub fn assert_is_registered(service: &Path) {
    assert_eq!(property("LoadState"), "loaded");
    assert_eq!(property("UnitFileState"), "enabled");
    let command = property("ExecStart");
    assert!(command.contains(&format!("path={} ;", service.display())), "{command}");
    let wanted = systemctl(&["show", "--value", "--property", "Wants", "default.target"]);
    assert!(wanted.split_whitespace().any(|unit| unit == UNIT), "{wanted}");
}

pub fn start_as_at_login() {
    systemctl(&["start", UNIT]);
}

pub fn assert_has_started(_service: &Path) {
    assert_eq!(property("ActiveState"), "active");
}

pub fn start_again() {
    systemctl(&["start", UNIT]);
}

pub fn assert_has_found_another() {
    eventually("the second service has ended", || property("ActiveState") == "inactive");
    assert_eq!(property("ExecMainStatus"), "3");
    assert_eq!(property("Result"), "success");
    assert_eq!(property("NRestarts"), "0");
}

pub fn forget() {}
