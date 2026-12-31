use std::{ffi::OsStr, io, path::Path, process::Command};

use crate::ProgramError;

/// PowerShell prints no line for a property that is missing, unless it is part of a text.
const SCRIPT: &str = r#"$ErrorActionPreference = 'Stop'
$found = [Diagnostics.FileVersionInfo]::GetVersionInfo($env:PROGRAM)
"$($found.ProductName)"
"$($found.FileDescription)"
"$($found.LegalCopyright)"
"$($found.InternalName)"
"$($found.OriginalFilename)"
"$($found.ProductVersion)"
"$($found.FileVersion)"
'{0}.{1}.{2}.{3}' -f $found.FileMajorPart, $found.FileMinorPart, $found.FileBuildPart, $found.FilePrivatePart"#;

/// Fails if Windows shows anything else in the properties of the program than what Lustrum's have.
pub fn check_properties(program: &Path, description: &str, version: &str) -> Result<(), ProgramError> {
    let found = properties(program).map_err(|source| ProgramError::File {
        program: program.to_owned(),
        source,
    })?;
    let name = |name: Option<&OsStr>| name.unwrap_or_default().to_string_lossy().into_owned();
    let (release, _) = version.split_once(['-', '+']).unwrap_or((version, ""));
    let expected = vec![
        "Lustrum".to_owned(),
        description.to_owned(),
        "Copyright (c) 2026 The Lustrum contributors".to_owned(),
        name(program.file_stem()),
        name(program.file_name()),
        version.to_owned(),
        version.to_owned(),
        format!("{release}.0"),
    ];
    if found == expected {
        return Ok(());
    }
    Err(ProgramError::Properties {
        program: program.to_owned(),
        found,
        expected,
    })
}

fn properties(program: &Path) -> io::Result<Vec<String>> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .env("PROGRAM", program)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&output.stderr).into_owned()));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect())
}
