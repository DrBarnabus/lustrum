//! Looks into the programs that were built for Windows.

#[cfg(windows)]
mod properties;
#[cfg(test)]
#[cfg(windows)]
mod tests;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use object::{Object, read::pe::PeFile64};

#[cfg(windows)]
pub use properties::check_properties;

const C_RUNTIME_PREFIXES: [&str; 8] = [
    "api-ms-win-crt-",
    "concrt",
    "msvcp",
    "msvcr",
    "ucrtbase",
    "vccorlib",
    "vcomp",
    "vcruntime",
];

#[derive(Debug, thiserror::Error)]
pub enum ProgramError {
    #[error("{} can't be read: {source}", .program.display())]
    File { program: PathBuf, source: io::Error },
    #[error("{} isn't a 64-bit program for Windows: {source}", .program.display())]
    Format { program: PathBuf, source: object::Error },
    #[error("{} needs a C runtime that Windows may lack: {}", .program.display(), .libraries.join(", "))]
    CRuntime { program: PathBuf, libraries: Vec<String> },
    #[error("{} has the properties {found:?} instead of {expected:?}", .program.display())]
    Properties {
        program: PathBuf,
        found: Vec<String>,
        expected: Vec<String>,
    },
}

/// Fails if Windows would have to find a C runtime for the program, at its start or later.
pub fn check_c_runtime(program: &Path) -> Result<(), ProgramError> {
    let data = fs::read(program).map_err(|source| ProgramError::File {
        program: program.to_owned(),
        source,
    })?;
    let mut libraries = imported_libraries(&data).map_err(|source| ProgramError::Format {
        program: program.to_owned(),
        source,
    })?;
    libraries.retain(|library| {
        let library = library.to_ascii_lowercase();
        C_RUNTIME_PREFIXES.iter().any(|prefix| library.starts_with(prefix))
    });
    if libraries.is_empty() {
        return Ok(());
    }
    Err(ProgramError::CRuntime {
        program: program.to_owned(),
        libraries,
    })
}

fn imported_libraries(program: &[u8]) -> object::Result<Vec<String>> {
    PeFile64::parse(program)?
        .import_libraries()?
        .map(|library| Ok(String::from_utf8_lossy(library?.name()).into_owned()))
        .collect()
}
