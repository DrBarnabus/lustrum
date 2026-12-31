#![cfg(windows)]

use std::path::Path;

use lustrum_programs::{check_c_runtime, check_icon, check_properties};

const PROGRAM: &str = env!("CARGO_BIN_EXE_lustrum");

#[test]
fn it_runs_on_a_windows_without_the_c_runtime() {
    check_c_runtime(Path::new(PROGRAM)).unwrap();
}

#[test]
fn its_properties_say_what_it_is_and_its_version() {
    check_properties(Path::new(PROGRAM), "Lustrum command line", env!("CARGO_PKG_VERSION")).unwrap();
}

#[test]
fn its_icon_is_the_logo() {
    check_icon(Path::new(PROGRAM)).unwrap();
}
