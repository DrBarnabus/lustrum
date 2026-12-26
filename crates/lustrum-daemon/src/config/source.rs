use std::path::{self, Path, PathBuf};

use lustrum_model::{Source, SourceMode, SourceState};

use super::{ConfigError, Surroundings, file::SourceEntry};
use crate::same_folder::{find_same, is_spelled_alike};

const CLAUDE_CODE: &str = "claude-code";
const DEFAULT_NAME: &str = "default";

/// Without any entry, the user's own Claude Code folder is the only source. An empty list means that there is none.
pub fn sources(entries: Option<&[SourceEntry]>, surroundings: &Surroundings) -> Result<Vec<Source>, ConfigError> {
    let Some(entries) = entries else {
        let folder = &surroundings.default_source;
        return Ok(vec![source(DEFAULT_NAME, folder, SourceMode::Auto)?]);
    };
    let mut sources: Vec<Source> = Vec::with_capacity(entries.len());
    for (number, entry) in (1..).zip(entries) {
        let source = entry.source(number, surroundings)?;
        for other in &sources {
            if other.name == source.name {
                return Err(ConfigError::SameName(source.name));
            }
            if is_spelled_alike(&other.path, &source.path) {
                return Err(ConfigError::SameFolder(other.name.clone(), source.name));
            }
        }
        sources.push(source);
    }
    let paths: Vec<_> = sources.iter().map(|source| source.path.as_str()).collect();
    match find_same(&paths).and_then(|(one, other)| sources.get(one).zip(sources.get(other))) {
        Some((one, other)) => Err(ConfigError::SameFolder(one.name.clone(), other.name.clone())),
        None => Ok(sources),
    }
}

impl SourceEntry {
    /// `number` counts the sources from 1.
    fn source(&self, number: usize, surroundings: &Surroundings) -> Result<Source, ConfigError> {
        let name = self.name.as_deref().filter(|name| !name.trim().is_empty());
        let name = name.ok_or(ConfigError::NoName(number))?;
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
