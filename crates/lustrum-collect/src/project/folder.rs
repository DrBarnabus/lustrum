use std::{fmt, iter};

const MOST_NAMES: usize = 255;
/// The most that Windows can open.
const MOST_CHARACTERS: usize = 32_767;

const WSL_SERVERS: [&str; 2] = ["wsl.localhost", "wsl$"];

/// An absolute path on any machine. Slashes, dots and the case of a drive letter never make two of the same path, but
/// the case of a name does.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Folder {
    pub root: Root,
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Root {
    Posix,
    Drive(char),
    Share { server: String, share: String },
}

impl Root {
    pub fn is_wsl(&self) -> bool {
        matches!(self, Self::Share { server, .. } if server == WSL_SERVERS[0])
    }

    fn is_separator(&self, character: char) -> bool {
        character == '/' || (character == '\\' && *self != Self::Posix)
    }
}

impl Folder {
    /// `None` if the path is relative, too long or names a device.
    pub fn parse(text: &str) -> Option<Self> {
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return Self::on_share(rest);
        }
        let text = text.strip_prefix(r"\\?\").unwrap_or(text);
        if let Some(rest) = text.strip_prefix(r"\\") {
            return Self::on_share(rest);
        }
        if text.starts_with('/') {
            return Self::at(Root::Posix).join(text);
        }
        let (letter, rest) = text.split_once(':')?;
        let mut letters = letter.chars();
        let letter = letters.next().filter(char::is_ascii_alphabetic)?;
        let is_drive = letters.next().is_none() && (rest.is_empty() || rest.starts_with(['/', '\\']));
        if !is_drive {
            return None;
        }
        Self::at(Root::Drive(letter.to_ascii_uppercase())).join(rest)
    }

    fn on_share(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, ['/', '\\']);
        let server = parts.next().filter(|server| !matches!(*server, "" | "." | "?"))?;
        let share = parts.next().filter(|share| !share.is_empty())?;
        let is_wsl = WSL_SERVERS.iter().any(|name| server.eq_ignore_ascii_case(name));
        let root = Root::Share {
            server: if is_wsl { WSL_SERVERS[0] } else { server }.to_owned(),
            share: share.to_owned(),
        };
        Self::at(root).join(parts.next().unwrap_or_default())
    }

    pub fn at(root: Root) -> Self {
        Self {
            root,
            names: Vec::new(),
        }
    }

    /// `None` if the result is too long.
    pub fn join(&self, relative: &str) -> Option<Self> {
        let mut joined = self.clone();
        for name in relative.split(|character| self.root.is_separator(character)) {
            match name {
                "" | "." => {}
                ".." => {
                    joined.names.pop();
                }
                _ => joined.names.push(name.to_owned()),
            }
        }
        let is_short = joined.names.len() <= MOST_NAMES && joined.to_string().chars().count() <= MOST_CHARACTERS;
        is_short.then_some(joined)
    }

    pub fn name(&self) -> Option<&str> {
        self.names.last().map(String::as_str)
    }

    pub fn parent(&self) -> Option<Self> {
        let (_, names) = self.names.split_last()?;
        Some(Self {
            root: self.root.clone(),
            names: names.to_vec(),
        })
    }

    /// Starts with the folder itself.
    pub fn ancestors(&self) -> impl Iterator<Item = Self> {
        iter::successors(Some(self.clone()), Self::parent)
    }

    pub fn is_in(&self, other: &Self) -> bool {
        self.root == other.root && self.names.starts_with(&other.names)
    }
}

impl fmt::Display for Folder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let separator = match &self.root {
            Root::Posix => {
                return write!(formatter, "/{}", self.names.join("/"));
            }
            Root::Drive(letter) => {
                write!(formatter, "{letter}:\\")?;
                ""
            }
            Root::Share { server, share } => {
                write!(formatter, r"\\{server}\{share}")?;
                if self.names.is_empty() { "" } else { "\\" }
            }
        };
        write!(formatter, "{separator}{}", self.names.join("\\"))
    }
}
