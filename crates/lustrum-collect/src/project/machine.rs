use std::{
    fs, io,
    path::{Path, PathBuf},
};

use super::folder::{Folder, Root};

/// The machine whose paths a source records, and how to open them from this one.
#[derive(Debug)]
pub enum Machine {
    Local,
    Wsl {
        /// Where the distribution's `/` is found.
        root: PathBuf,
        host: String,
    },
    /// Its paths are never opened, because the same path on this machine may be something else.
    Other {
        host: String,
    },
}

/// A folder in the spelling that the disk gives it, as far down as it exists.
#[derive(Debug)]
pub struct Located {
    pub folder: Folder,
    pub nearest_existing: Option<Folder>,
    /// How many of its last names don't exist.
    pub missing: usize,
}

#[derive(Debug, thiserror::Error)]
#[error("the source can't be reached")]
pub struct UnreachableSource(#[from] io::Error);

impl UnreachableSource {
    pub(crate) fn kind(&self) -> io::ErrorKind {
        self.0.kind()
    }
}

impl Located {
    pub fn exists(&self) -> bool {
        self.nearest_existing.is_some() && self.missing == 0
    }
}

impl Machine {
    pub fn of_source(path: &Path) -> Result<Self, UnreachableSource> {
        // A mapped network drive turns out to be a share.
        Ok(Self::at(&fs::canonicalize(path)?))
    }

    pub fn at(path: &Path) -> Self {
        let Some(root) = path
            .to_str()
            .and_then(|text| Self::Local.read(text))
            .map(|folder| folder.root)
        else {
            return Self::Local;
        };
        let is_wsl = root.is_wsl();
        match root {
            Root::Share { share, .. } if is_wsl => Self::Wsl {
                root: path.ancestors().last().unwrap_or(path).to_owned(),
                host: wsl_host(&share),
            },
            Root::Share { server, .. } => Self::Other {
                host: server.to_lowercase(),
            },
            Root::Posix | Root::Drive(_) => Self::Local,
        }
    }

    /// Whether a source is on the disk of a WSL distribution, and not on a Windows drive that the distribution mounts.
    #[cfg(windows)]
    pub fn has_on_linux_disk(&self, source: &Path) -> bool {
        matches!(self, Self::Wsl { .. })
            && self
                .recorded(source)
                .is_some_and(|folder| mounted_drive(&folder).is_none())
    }

    pub fn host(&self) -> Option<&str> {
        match self {
            Self::Local => None,
            Self::Wsl { host, .. } | Self::Other { host } => Some(host),
        }
    }

    pub fn read(&self, text: &str) -> Option<Folder> {
        match self {
            Self::Local if cfg!(windows) => Folder::parse(&text.replace('/', "\\")),
            _ => Folder::parse(text),
        }
    }

    pub fn open(&self, folder: &Folder) -> Option<PathBuf> {
        let path = match self {
            Self::Local => PathBuf::from(folder.to_string()),
            Self::Wsl { root, .. } => {
                if folder.root != Root::Posix || !folder.names.iter().all(|name| is_plain(name)) {
                    return None;
                }
                match mounted_drive(folder) {
                    Some(on_drive) => PathBuf::from(on_drive.to_string()),
                    None => root.join(folder.names.iter().collect::<PathBuf>()),
                }
            }
            Self::Other { .. } => return None,
        };
        path.is_absolute().then_some(path)
    }

    /// The opposite of [`Self::open`].
    fn recorded(&self, path: &Path) -> Option<Folder> {
        if let Self::Wsl { root, .. } = self {
            if let Ok(inside) = path.strip_prefix(root) {
                let names = inside.iter().map(|name| name.to_str().map(str::to_owned));
                return Some(Folder {
                    root: Root::Posix,
                    names: names.collect::<Option<_>>()?,
                });
            }
            let on_drive = Folder::parse(path.to_str()?)?;
            let Root::Drive(letter) = on_drive.root else {
                return None;
            };
            let mount = ["mnt".to_owned(), letter.to_ascii_lowercase().to_string()];
            return Some(Folder {
                root: Root::Posix,
                names: mount.into_iter().chain(on_drive.names).collect(),
            });
        }
        self.read(path.to_str()?)
    }

    pub fn locate(&self, folder: &Folder) -> Located {
        for (missing, ancestor) in folder.ancestors().enumerate() {
            let Some(path) = self.open(&ancestor) else {
                continue;
            };
            if !fs::metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
                continue;
            }
            let existing = fs::canonicalize(&path).ok().and_then(|path| self.recorded(&path));
            let existing = existing.unwrap_or(ancestor);
            let mut located = existing.clone();
            located
                .names
                .extend(folder.names.iter().skip(folder.names.len() - missing).cloned());
            return Located {
                folder: located,
                nearest_existing: Some(existing),
                missing,
            };
        }
        Located {
            folder: folder.clone(),
            nearest_existing: None,
            missing: folder.names.len(),
        }
    }

    pub fn ignores_case(&self, folder: &Folder) -> bool {
        match &folder.root {
            Root::Drive(_) => true,
            Root::Share { .. } => !folder.root.is_wsl(),
            Root::Posix => match self {
                Self::Local => cfg!(target_os = "macos"),
                Self::Wsl { .. } => mounted_drive(folder).is_some(),
                Self::Other { .. } => false,
            },
        }
    }
}

/// How a folder of this machine that is inside a WSL distribution is recorded: its path there, and the host. A client
/// that finds a project by such a folder has to write both alike.
pub fn wsl_recorded(path: &Path) -> Option<(String, String)> {
    let machine = Machine::at(path);
    if !matches!(machine, Machine::Wsl { .. }) {
        return None;
    }
    let folder = machine.recorded(path)?;
    Some((folder.to_string(), machine.host()?.to_owned()))
}

/// No other machine can have this name, because a host name holds neither spaces nor brackets.
fn wsl_host(distribution: &str) -> String {
    format!("{} (WSL)", distribution.to_lowercase())
}

/// Where Windows keeps what WSL finds under `/mnt/<letter>`.
fn mounted_drive(folder: &Folder) -> Option<Folder> {
    let [mount, letter, names @ ..] = folder.names.as_slice() else {
        return None;
    };
    let mut letters = letter.chars();
    let letter = letters.next().filter(char::is_ascii_lowercase)?;
    let is_drive = folder.root == Root::Posix && mount == "mnt" && letters.next().is_none();
    is_drive.then(|| Folder {
        root: Root::Drive(letter.to_ascii_uppercase()),
        names: names.to_vec(),
    })
}

/// Whether Windows takes the name for a single name, as Linux does.
fn is_plain(name: &str) -> bool {
    !name.contains(|character: char| character.is_control() || r#"\:*?"<>|"#.contains(character))
}
