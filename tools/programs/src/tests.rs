use std::process::Command;

use super::*;

#[test]
fn a_c_runtime_is_found_also_if_it_is_only_loaded_when_it_is_used() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("program.rs");
    let program = folder.path().join("program.exe");
    fs::write(&source, "fn main() {}").unwrap();
    let compiler = Command::new("rustc")
        .args(["-C", "target-feature=-crt-static", "-C", "linker=rust-lld"])
        .args(["-C", "link-arg=/DELAYLOAD:api-ms-win-crt-math-l1-1-0.dll"])
        .args(["-C", "link-arg=delayimp.lib", "-o"])
        .args([&program, &source])
        .output()
        .unwrap();
    assert!(
        compiler.status.success(),
        "{}",
        String::from_utf8_lossy(&compiler.stderr)
    );

    let ProgramError::CRuntime { libraries, .. } = check_c_runtime(&program).unwrap_err() else {
        panic!("the program was built to need a C runtime");
    };
    for library in ["VCRUNTIME140.dll", "api-ms-win-crt-math-l1-1-0.dll"] {
        assert!(libraries.iter().any(|found| found == library), "{libraries:?}");
    }
}

#[test]
fn what_is_no_program_for_windows_does_not_pass() {
    let folder = tempfile::tempdir().unwrap();
    let text = folder.path().join("lustrum.exe");
    fs::write(&text, "no program").unwrap();
    assert!(matches!(check_c_runtime(&text), Err(ProgramError::Format { .. })));
    assert!(matches!(
        check_c_runtime(&folder.path().join("missing.exe")),
        Err(ProgramError::File { .. })
    ));
}
