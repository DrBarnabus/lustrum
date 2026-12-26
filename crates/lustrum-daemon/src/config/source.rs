use std::path::{self, Path, PathBuf};

use lustrum_model::{Source, SourceMode, SourceState};

use super::{ConfigError, Surroundings, file::SourceEntry};

const CLAUDE_CODE: &str = "claude-code";
const DEFAULT_NAME: &str = "default";

/// Without any entry, the user's own Claude Code folder is the only source. An empty list means that there is none.
pub fn sources(entries: Option<&[SourceEntry]>, surroundings: &Surroundings) -> Result<Vec<Source>, ConfigError> {
    let Some(entries) = entries else {
        let folder = match &surroundings.claude_folder {
            Some(folder) => folder.clone(),
            None => home(surroundings)?.join(".claude"),
        };
        return Ok(vec![source(DEFAULT_NAME, &folder, SourceMode::Auto)?]);
    };
    let mut sources: Vec<Source> = Vec::with_capacity(entries.len());
    for entry in entries {
        let source = entry.source(surroundings)?;
        for other in &sources {
            if other.name == source.name {
                return Err(ConfigError::SameName(source.name));
            }
            if is_same_folder(Path::new(&other.path), Path::new(&source.path)) {
                return Err(ConfigError::SameFolder(other.name.clone(), source.name));
            }
        }
        sources.push(source);
    }
    Ok(sources)
}

impl SourceEntry {
    fn source(&self, surroundings: &Surroundings) -> Result<Source, ConfigError> {
        let name = self.name.as_deref().filter(|name| !name.trim().is_empty());
        let name = name.ok_or(ConfigError::NoName)?;
        let path = self.path.as_deref().filter(|path| !path.is_empty());
        let path = Path::new(path.ok_or_else(|| ConfigError::NoPath(name.to_owned()))?);
        let folder = match path.strip_prefix("~") {
            Ok(rest) => home(surroundings)?.join(rest),
            Err(_) => path.to_owned(),
        };
        let mode = match self.mode.as_deref() {
            None | Some("auto") => SourceMode::Auto,
            Some("watch") => SourceMode::Watch,
            Some("poll") => SourceMode::Poll,
            Some(_) => return Err(ConfigError::UnknownMode(name.to_owned())),
        };
        source(name, &folder, mode)
    }
}

fn home(surroundings: &Surroundings) -> Result<&Path, ConfigError> {
    surroundings.home.as_deref().ok_or(ConfigError::HomeUnknown)
}

fn source(name: &str, folder: &Path, mode: SourceMode) -> Result<Source, ConfigError> {
    let relative = || ConfigError::RelativePath(name.to_owned());
    if !folder.is_absolute() {
        return Err(relative());
    }
    let folder: PathBuf = path::absolute(folder).map_err(|_| relative())?.components().collect();
    let path = folder.into_os_string().into_string();
    Ok(Source {
        name: name.to_owned(),
        path: path.map_err(|_| ConfigError::PathNotUnicode(name.to_owned()))?,
        agent_type: CLAUDE_CODE.to_owned(),
        mode,
        state: SourceState::Offline,
    })
}

pub fn is_same_folder(one: &Path, other: &Path) -> bool {
    if spelling(one) == spelling(other) {
        return true;
    }
    // Asking about a share that is out of reach can take very long.
    if is_share(one) || is_share(other) {
        return false;
    }
    matches!((one.canonicalize(), other.canonicalize()), (Ok(one), Ok(other)) if one == other)
}

#[cfg(windows)]
fn spelling(path: &Path) -> String {
    let path = path.to_string_lossy().to_lowercase();
    match path.strip_prefix(r"\\wsl$\") {
        Some(rest) => format!(r"\\wsl.localhost\{rest}"),
        None => path,
    }
}

#[cfg(not(windows))]
fn spelling(path: &Path) -> &Path {
    path
}

fn is_share(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
}
