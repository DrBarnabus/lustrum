#![cfg(windows)]

use std::path::Path;

#[test]
fn it_runs_on_a_windows_without_the_c_runtime() {
    lustrum_programs::check_c_runtime(Path::new(env!("CARGO_BIN_EXE_lustrum-app"))).unwrap();
}
