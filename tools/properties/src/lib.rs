//! Gives programs the icon and the properties that Windows shows of a file.

#[cfg(test)]
mod tests;

use std::{env, fs, path::Path};

use semver::Version;

const COPYRIGHT: &str = "Copyright (c) 2026 The Lustrum contributors";

const ICON: &[u8] = include_bytes!("../../../crates/lustrum-app/icons/logo/lustrum.ico");

/// Puts the logo, name, version, description and copyright into a program of the package whose build script calls this.
/// The task manager shows the description as the name of the process.
///
/// It does nothing on other systems than Windows.
pub fn embed(program: &str, description: &str, version: &Version) {
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let Some(folder) = env::var_os("OUT_DIR") else {
        println!("cargo::error=only a build script can give a program its properties");
        return;
    };
    let folder = Path::new(&folder);
    let source = folder.join("properties.rc");
    let written = fs::write(folder.join("lustrum.ico"), ICON)
        .and_then(|()| fs::write(&source, resource(program, description, version)));
    if let Err(error) = written {
        println!("cargo::error=the properties of {program} can't be written: {error}");
        return;
    }
    if let Err(error) = embed_resource::compile_for(source, [program], embed_resource::NONE).manifest_required() {
        println!("cargo::error=the properties can't be put into {program}: {error}");
    }
}

fn resource(program: &str, description: &str, version: &Version) -> String {
    let numbers = [version.major, version.minor, version.patch, 0]
        .map(|number| u16::try_from(number).unwrap_or(u16::MAX).to_string())
        .join(",");
    // GPUI gives its windows the icon with the number 1.
    // The name of the block repeats the translation, which is British English in Unicode.
    format!(
        r#"1 ICON "lustrum.ico"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "080904B0"
    BEGIN
      VALUE "FileDescription", "{description}"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "{program}"
      VALUE "LegalCopyright", "{COPYRIGHT}"
      VALUE "OriginalFilename", "{program}.exe"
      VALUE "ProductName", "Lustrum"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0809, 1200
  END
END
"#
    )
}
