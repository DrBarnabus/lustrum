use std::process::Command;

use super::*;

fn compile(folder: &Path, options: &[&str]) -> PathBuf {
    let source = folder.join("program.rs");
    let program = folder.join("program.exe");
    fs::write(&source, "fn main() {}").unwrap();
    let compiler = Command::new("rustc")
        .args(["-C", "linker=rust-lld"])
        .args(options.iter().flat_map(|option| ["-C", option]))
        .arg("-o")
        .args([&program, &source])
        .output()
        .unwrap();
    assert!(
        compiler.status.success(),
        "{}",
        String::from_utf8_lossy(&compiler.stderr)
    );
    program
}

#[test]
fn a_c_runtime_is_found_also_if_it_is_only_loaded_when_it_is_used() {
    let folder = tempfile::tempdir().unwrap();
    let program = compile(
        folder.path(),
        &[
            "target-feature=-crt-static",
            "link-arg=/DELAYLOAD:api-ms-win-crt-math-l1-1-0.dll",
            "link-arg=delayimp.lib",
        ],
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

#[test]
fn a_missing_property_is_found_missing() {
    let folder = tempfile::tempdir().unwrap();
    let program = compile(folder.path(), &[]);
    let ProgramError::Properties { found, .. } = check_properties(&program, "Lustrum", "1.2.3").unwrap_err() else {
        panic!("the program was built without properties");
    };
    assert_eq!(found, ["", "", "", "", "", "", "", "0.0.0.0"]);
}

#[test]
fn a_program_without_an_icon_does_not_pass() {
    let folder = tempfile::tempdir().unwrap();
    let program = compile(folder.path(), &[]);
    assert!(matches!(check_icon(&program), Err(ProgramError::Icon { .. })));
}
