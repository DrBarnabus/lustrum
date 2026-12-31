use std::{
    env::consts::EXE_SUFFIX,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

use flate2::{Compression, write::GzEncoder};
use tar::{EntryType, Header};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::CHECKOUT;

pub const PROGRAMS: [&str; 3] = ["lustrumd", "lustrum", "lustrum-app"];

pub const NAME: &str = if cfg!(windows) {
    "lustrum-x86_64-pc-windows-msvc"
} else if cfg!(target_os = "macos") {
    "lustrum-aarch64-apple-darwin"
} else {
    "lustrum-x86_64-unknown-linux-gnu"
};

/// Those that the install scripts put into the launcher. On Windows, the app itself has its icon.
const ICONS: &[&str] = if cfg!(windows) {
    &[]
} else if cfg!(target_os = "macos") {
    &["lustrum.icns"]
} else {
    &[
        "tile-16.svg",
        "tile-24.svg",
        "tile-32.svg",
        "tile-48.svg",
        "tile-64.svg",
    ]
};

const PROGRAM: u32 = 0o755;
const TEXT: u32 = 0o644;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("{}: {source}", file.display())]
    File { file: PathBuf, source: io::Error },
    #[error("{} is empty", .0.display())]
    Empty(PathBuf),
    #[error("{}: {source}", file.display())]
    Zip {
        file: PathBuf,
        source: zip::result::ZipError,
    },
}

struct Entry {
    name: String,
    mode: u32,
    content: Vec<u8>,
}

/// Everything in the archive is in one folder, which is named like the archive.
pub fn pack(programs: &Path, notices: &Path, to: &Path) -> Result<PathBuf, ArchiveError> {
    let checkout = Path::new(CHECKOUT);
    let icons = checkout.join("crates/lustrum-app/icons/logo");
    let mut entries = Vec::new();
    for program in PROGRAMS {
        let name = format!("{program}{EXE_SUFFIX}");
        entries.push(Entry::read(&programs.join(&name), &name, PROGRAM)?);
    }
    entries.push(Entry::read(notices, "THIRD-PARTY-NOTICES", TEXT)?);
    for name in ["LICENSE-APACHE", "LICENSE-MIT"] {
        entries.push(Entry::read(&checkout.join(name), name, TEXT)?);
    }
    for name in ICONS {
        entries.push(Entry::read(&icons.join(name), &format!("icons/{name}"), TEXT)?);
    }

    let archive = to.join(format!("{NAME}.{}", if cfg!(windows) { "zip" } else { "tar.gz" }));
    let failure = |source| ArchiveError::File {
        file: archive.clone(),
        source,
    };
    fs::create_dir_all(to).map_err(failure)?;
    let file = File::create(&archive).map_err(failure)?;
    if cfg!(windows) {
        write_zip(file, &entries).map_err(|source| ArchiveError::Zip {
            file: archive.clone(),
            source,
        })?;
    } else {
        write_tar(file, &entries).map_err(failure)?;
    }
    Ok(archive)
}

impl Entry {
    fn read(file: &Path, name: &str, mode: u32) -> Result<Self, ArchiveError> {
        let content = fs::read(file).map_err(|source| ArchiveError::File {
            file: file.to_owned(),
            source,
        })?;
        if content.is_empty() {
            return Err(ArchiveError::Empty(file.to_owned()));
        }
        Ok(Self {
            name: format!("{NAME}/{name}"),
            mode,
            content,
        })
    }
}

fn write_tar(file: File, entries: &[Entry]) -> io::Result<()> {
    // `tar` warns of files from 1970.
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let mut archive = tar::Builder::new(GzEncoder::new(file, Compression::best()));
    for entry in entries {
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Regular);
        header.set_mode(entry.mode);
        header.set_mtime(now.as_secs());
        header.set_size(entry.content.len() as u64);
        archive.append_data(&mut header, &entry.name, entry.content.as_slice())?;
    }
    archive.into_inner()?.finish()?.flush()
}

fn write_zip(file: File, entries: &[Entry]) -> zip::result::ZipResult<()> {
    let mut archive = ZipWriter::new(file);
    for entry in entries {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(9))
            .unix_permissions(entry.mode);
        archive.start_file(&entry.name, options)?;
        archive.write_all(&entry.content)?;
    }
    archive.finish()?.flush()?;
    Ok(())
}
