//! Runs the tool itself on programs that aren't those of a release.

use std::{env::consts::EXE_EXTENSION, fs, process::Command};

const TOOL: &str = env!("CARGO_BIN_EXE_release-files");

#[test]
fn a_program_that_says_something_else_does_not_pass() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["lustrumd", "lustrum", "lustrum-app"] {
        fs::copy(TOOL, folder.path().join(name).with_extension(EXE_EXTENSION)).unwrap();
    }

    let output = Command::new(TOOL)
        .arg("check-programs")
        .arg(folder.path())
        .output()
        .unwrap();

    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(errors.contains("says that it is 'release-files "), "{errors}");
}
