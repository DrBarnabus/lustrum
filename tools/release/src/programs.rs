use std::{
    env::consts::EXE_SUFFIX,
    fmt, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use object::{
    FileKind, LittleEndian,
    elf::FileHeader64,
    macho::MachHeader64,
    read::{elf::FileHeader, macho::MachOFile},
};
use walkdir::WalkDir;

/// The install scripts refuse a system that is older than these.
pub const NEWEST_GLIBC: Release = Release(2, 28);
pub const OLDEST_MACOS: Release = Release(15, 0);

/// DuckDB is the largest part that isn't Rust, and the reason to look at compiled files at all.
const NEEDED_OBJECTS: &str = "libduckdb-sys";

/// Of glibc or macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Release(pub u32, pub u32);

impl fmt::Display for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.0, self.1)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProgramError {
    #[error("{}: {source}", file.display())]
    File { file: PathBuf, source: io::Error },
    #[error("{}: {source}", file.display())]
    Format { file: PathBuf, source: object::Error },
    #[error("{} says that it is '{answer}', and not '{expected}'", file.display())]
    Version {
        file: PathBuf,
        answer: String,
        expected: String,
    },
    #[error("{} needs glibc {found}, which is newer than {NEWEST_GLIBC}", file.display())]
    Glibc { file: PathBuf, found: Release },
    #[error("{} doesn't say which glibc or macOS it needs", file.display())]
    Unknown { file: PathBuf },
    #[error("{} is for macOS {found} and later, and not for {OLDEST_MACOS}", file.display())]
    Macos { file: PathBuf, found: Release },
    #[error("{} has no valid signature: {reason}", file.display())]
    Signature { file: PathBuf, reason: String },
    #[error(transparent)]
    Windows(#[from] lustrum_programs::ProgramError),
    #[error("{} is for no system that releases are for", file.display())]
    OtherSystem { file: PathBuf },
    #[error("no file in {} was compiled for {NEEDED_OBJECTS}, so this has looked in the wrong place", build.display())]
    NoObjects { build: PathBuf },
}

/// Returns what the program needs.
pub fn check(folder: &Path, program: &str, version: &str) -> Result<String, ProgramError> {
    let file = folder.join(format!("{program}{EXE_SUFFIX}"));
    let answer = ask(Command::new(&file).arg("--version"), &file)?.0;
    let expected = format!("{program} {version}");
    if answer.trim_end() != expected {
        return Err(ProgramError::Version { file, answer, expected });
    }
    needs_of(&file)
}

pub fn needs_of(file: &Path) -> Result<String, ProgramError> {
    let content = read(file)?;
    match FileKind::parse(&*content).map_err(format_error(file))? {
        FileKind::Elf64 => {
            let found = newest_glibc(&content, file)?;
            if found > NEWEST_GLIBC {
                return Err(ProgramError::Glibc {
                    file: file.to_owned(),
                    found,
                });
            }
            Ok(format!("glibc {found}"))
        }
        FileKind::MachO64 => {
            let found = oldest_macos(&content, file)?.ok_or_else(|| ProgramError::Unknown { file: file.to_owned() })?;
            if found != OLDEST_MACOS {
                return Err(ProgramError::Macos {
                    file: file.to_owned(),
                    found,
                });
            }
            check_signature(file)?;
            Ok(format!("macOS {found}, signed ad hoc"))
        }
        FileKind::Pe64 => {
            lustrum_programs::check_c_runtime(file)?;
            Ok("no C runtime".to_owned())
        }
        _ => Err(ProgramError::OtherSystem { file: file.to_owned() }),
    }
}

/// The compiler can take another version of macOS for these than for the programs that they end up in. Returns how many
/// there are.
pub fn check_objects(build: &Path) -> Result<usize, ProgramError> {
    let mut count = 0;
    let mut has_needed = false;
    for entry in WalkDir::new(build) {
        let entry = entry.map_err(|error| ProgramError::File {
            file: build.to_owned(),
            source: error.into(),
        })?;
        let file = entry.path();
        if file.extension().is_none_or(|extension| extension != "o") {
            continue;
        }
        let content = read(file)?;
        if !matches!(FileKind::parse(&*content), Ok(FileKind::MachO64)) {
            continue;
        }
        let Some(found) = oldest_macos(&content, file)? else {
            continue;
        };
        if found > OLDEST_MACOS {
            return Err(ProgramError::Macos {
                file: file.to_owned(),
                found,
            });
        }
        count += 1;
        has_needed |= file.to_string_lossy().contains(NEEDED_OBJECTS);
    }
    if !has_needed {
        return Err(ProgramError::NoObjects {
            build: build.to_owned(),
        });
    }
    Ok(count)
}

fn read(file: &Path) -> Result<Vec<u8>, ProgramError> {
    fs::read(file).map_err(|source| ProgramError::File {
        file: file.to_owned(),
        source,
    })
}

fn format_error(file: &Path) -> impl Fn(object::Error) -> ProgramError {
    move |source| ProgramError::Format {
        file: file.to_owned(),
        source,
    }
}

/// The newest that any symbol comes from, which is the oldest that the program starts with.
pub fn newest_glibc(content: &[u8], file: &Path) -> Result<Release, ProgramError> {
    let versions = needed_versions(content).map_err(format_error(file))?;
    let newest = versions.iter().filter_map(|version| glibc_of(version)).max();
    newest.ok_or_else(|| ProgramError::Unknown { file: file.to_owned() })
}

fn needed_versions(content: &[u8]) -> object::Result<Vec<String>> {
    let header = FileHeader64::<LittleEndian>::parse(content)?;
    let sections = header.sections(LittleEndian, content)?;
    let mut versions = Vec::new();
    if let Some((mut libraries, link)) = sections.gnu_verneed(LittleEndian, content)? {
        let names = sections.strings(LittleEndian, content, link)?;
        while let Some((_, mut needed)) = libraries.next()? {
            while let Some(version) = needed.next()? {
                versions.push(String::from_utf8_lossy(version.name(LittleEndian, names)?).into_owned());
            }
        }
    }
    Ok(versions)
}

/// From names such as `GLIBC_2.2.5`. Others are of other libraries, or `GLIBC_PRIVATE`.
pub fn glibc_of(version: &str) -> Option<Release> {
    let mut parts = version.strip_prefix("GLIBC_")?.split('.');
    Some(Release(parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

fn oldest_macos(content: &[u8], file: &Path) -> Result<Option<Release>, ProgramError> {
    let program = MachOFile::<MachHeader64<LittleEndian>>::parse(content).map_err(format_error(file))?;
    let version = program.build_version().map_err(format_error(file))?;
    Ok(version.map(|(version, _)| {
        let encoded = version.minos.get(LittleEndian).0;
        Release(encoded >> 16, (encoded >> 8) & 0xff)
    }))
}

pub fn check_signature(file: &Path) -> Result<(), ProgramError> {
    ask(Command::new("codesign").args(["--verify", "--strict"]).arg(file), file)?;
    let (_, description) = ask(
        Command::new("codesign").args(["--display", "--verbose"]).arg(file),
        file,
    )?;
    if description.lines().any(|line| line == "Signature=adhoc") {
        return Ok(());
    }
    Err(ProgramError::Signature {
        file: file.to_owned(),
        reason: description,
    })
}

/// Returns what it wrote to standard output and to standard error.
fn ask(command: &mut Command, file: &Path) -> Result<(String, String), ProgramError> {
    let output = command.output().map_err(|source| ProgramError::File {
        file: file.to_owned(),
        source,
    })?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    if !output.status.success() {
        let reason = format!("{command:?} ended with {}: {}", output.status, text(&output.stderr));
        return Err(ProgramError::File {
            file: file.to_owned(),
            source: io::Error::other(reason),
        });
    }
    Ok((text(&output.stdout), text(&output.stderr)))
}
