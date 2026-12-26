use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io::{self, ErrorKind, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

use lustrum_collect::claude_code::{Collected, Collector, Scope};
use lustrum_model::Source;

use super::interruption::Interruption;
use crate::error::Error;

/// Whether [`Transcripts::drop_from_cache`] does anything. macOS needs administrator rights for it.
pub const CAN_DROP_FROM_CACHE: bool = cfg!(any(windows, target_os = "linux"));

/// Collects everything in a source that has never been read. Files that can't be read are an error, because everything
/// that is measured would silently leave them out.
pub fn collect(
    source: &Source,
    interruption: &Interruption,
    mut hand_over: impl FnMut(Collected) -> Result<(), Error>,
) -> Result<(), Error> {
    let failures = Collector::new(source, []).collect(Scope::Everything, |collected| {
        interruption.check()?;
        hand_over(collected)
    })?;
    match failures.len() {
        0 => Ok(()),
        failures => Err(Error::Unreadable(failures)),
    }
}

/// A transcript as it was when it was found.
pub struct Transcript {
    /// What it is called in the database.
    pub item: String,
    path: PathBuf,
    pub size: u64,
    modified_at: SystemTime,
}

impl Transcript {
    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    /// Reads no more than it held when it was found. `None` if it has gone.
    pub fn read(&self, buffer: &mut [u8]) -> io::Result<Option<u64>> {
        let mut file = match File::open(&self.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            file => file?.take(self.size),
        };
        let mut length = 0;
        loop {
            match file.read(buffer)? {
                0 => return Ok(Some(length)),
                read => length += read as u64,
            }
        }
    }
}

/// Those of a source at one moment, in the order that a first import reads them: the most recently modified first.
pub struct Transcripts(Vec<Transcript>);

impl Transcripts {
    /// Reads all of them, so they are in the system's cache afterwards.
    pub fn find(source: &Source, interruption: &Interruption) -> Result<Self, Error> {
        let mut items = BTreeSet::new();
        collect(source, interruption, |collected| {
            if let Collected::Read(read) = collected {
                items.extend(read.into_iter().map(|item| item.batch.item));
            }
            Ok(())
        })?;
        let mut transcripts = Vec::with_capacity(items.len());
        for item in items {
            let mut path = PathBuf::from(&source.path);
            path.extend(item.split('/'));
            let metadata = match fs::metadata(&path) {
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                metadata => metadata?,
            };
            transcripts.push(Transcript {
                item,
                path,
                size: metadata.len(),
                modified_at: metadata.modified()?,
            });
        }
        if transcripts.is_empty() {
            return Err(Error::Unexpected("there are no transcripts in the Claude Code folder"));
        }
        transcripts.sort_by_key(|transcript| Reverse(transcript.modified_at));
        Ok(Self(transcripts))
    }

    pub fn all(&self) -> &[Transcript] {
        &self.0
    }

    pub fn size(&self) -> u64 {
        self.0.iter().map(|transcript| transcript.size).sum()
    }

    /// What was written since then to the files that there were, and to new ones.
    pub fn added_since(&self, earlier: &Self) -> u64 {
        let earlier: HashMap<_, _> = earlier.0.iter().map(|old| (&old.item, old.size)).collect();
        let added = self.0.iter().map(|new| {
            let old = earlier.get(&new.item).copied().unwrap_or_default();
            new.size.saturating_sub(old)
        });
        added.sum()
    }

    /// Makes the system read them from the disk again, together with the files beside them. Returns how many files it
    /// refused that for. One that a program has open can stay in the cache without being counted.
    pub fn drop_from_cache(&self) -> io::Result<usize> {
        let mut refused = 0;
        let folders: BTreeSet<_> = self
            .0
            .iter()
            .filter_map(|transcript| transcript.path.parent())
            .collect();
        for folder in folders {
            let entries = match fs::read_dir(folder) {
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                entries => entries?,
            };
            for entry in entries {
                let path = entry?.path();
                if path.is_dir() {
                    continue;
                }
                match drop_from_cache(&path) {
                    Err(error) if error.kind() != ErrorKind::NotFound => refused += 1,
                    _ => {}
                }
            }
        }
        Ok(refused)
    }
}

/// Opening a file without buffering seems to make Windows forget its contents, as long as nothing else has it open. That
/// isn't documented, but reading a file is about as slow as the disk afterwards.
#[cfg(windows)]
fn drop_from_cache(file: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING;

    let mut options = File::options();
    options.read(true).custom_flags(FILE_FLAG_NO_BUFFERING);
    options.open(file).map(drop)
}

#[cfg(target_os = "linux")]
fn drop_from_cache(file: &Path) -> io::Result<()> {
    use rustix::fs::{Advice, fadvise};

    Ok(fadvise(File::open(file)?, 0, None, Advice::DontNeed)?)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn drop_from_cache(_: &Path) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}
