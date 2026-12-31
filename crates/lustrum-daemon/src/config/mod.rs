mod file;
mod price;
mod source;
#[cfg(test)]
mod tests;
mod watcher;

use std::{
    env,
    fs::File,
    io::{self, ErrorKind, Read},
    path::{Path, PathBuf},
};

use lustrum_model::{ConfigurationProblemKind, ConfigurationWarning, ConfigurationWarningKind, Place, Price, Source};
use lustrum_prices::{PriceFile, PriceFileError};

pub(crate) use watcher::ConfigWatcher;

/// Far more than anyone needs. A link can lead to something that never ends.
const MOST_BYTES: u64 = 1024 * 1024;

/// What the user has set, or the default for whatever they haven't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub sources: Vec<Source>,
    /// The file names none, so the only one is the user's own Claude Code folder.
    pub uses_default_source: bool,
    /// They come before every other price of their models.
    pub price_overrides: Vec<Price>,
    /// Newer prices are only downloaded without being asked for if the user has turned that on.
    pub auto_update_prices: bool,
    /// Newer releases are looked for unless the user has turned that off.
    pub check_updates: bool,
    pub warnings: Vec<Warning>,
}

/// Its name can be anything that the user typed, so it may only be logged at debug level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownKey {
    /// With those of the tables that it is in.
    pub name: String,
    pub place: Option<Place>,
}

/// Something that the user may not have meant, but that doesn't stop the start. As text, it can be logged.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Warning {
    #[error("config.toml has a key that isn't known and has no effect{}", at(.0.place))]
    UnknownKey(UnknownKey),
    #[error(
        "the price of {model} in config.toml{} doesn't say what these cost, so calls that need them are left unpriced: {}",
        since(from.as_deref()),
        rates.join(", ")
    )]
    UnknownRates {
        model: String,
        from: Option<String>,
        rates: Vec<&'static str>,
    },
    #[error(
        "the price of {model} in config.toml{} replaces everything that Lustrum knows about its price, so {}",
        since(from.as_deref()),
        effects.join(", and ")
    )]
    HiddenPrices {
        model: String,
        from: Option<String>,
        effects: Vec<String>,
    },
}

fn at(place: Option<Place>) -> String {
    let place = place.map(|Place { line, column }| format!(" at line {line}, column {column}"));
    place.unwrap_or_default()
}

fn since(from: Option<&str>) -> String {
    from.map(|from| format!(" from {from}")).unwrap_or_default()
}

/// None of these quote anything that could be a path, because they are logged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    #[error("config.toml can't be read: {0}")]
    Unreadable(#[source] io::Error),
    #[error("config.toml can't be understood at line {line}, column {column}: {message}")]
    Syntax { line: u64, column: u64, message: String },
    #[error("config.toml has a value of the wrong type at line {line}, column {column}")]
    WrongType { line: u64, column: u64 },
    #[error(
        "config.toml has no source, but a key that isn't known{}. A source starts with [[source]]",
        at(first_place(.0))
    )]
    UnknownKeyWithoutSource(Vec<UnknownKey>),
    #[error("source {0} in config.toml has no name")]
    NoName(usize),
    #[error("the source {0:?} in config.toml has no path")]
    NoPath(String),
    #[error("the mode of the source {0:?} in config.toml must be auto, watch or poll")]
    UnknownMode(String),
    #[error("the path of the source {0:?} must be absolute, or start with ~/")]
    RelativePath(String),
    #[error("the path of the source {0:?} isn't valid Unicode")]
    PathNotUnicode(String),
    #[error("the user's home folder can't be found")]
    HomeUnknown,
    #[error("config.toml has two sources with the name {0:?}")]
    SameName(String),
    #[error("the sources {0:?} and {1:?} in config.toml are the same folder")]
    SameFolder(String, String),
    #[error("a price in config.toml has no model name")]
    NoModel,
    #[error("the price of {model} in config.toml needs a rate for {rate}")]
    NoRate { model: String, rate: &'static str },
    #[error("the price of {model} in config.toml has a rate for {rate} that isn't zero or more, to the nano-dollar")]
    InvalidRate { model: String, rate: &'static str },
    #[error("the price of {0} in config.toml must start on a plain date, such as 2026-12-01")]
    NotADate(String),
    #[error("config.toml has two prices for {0} with the same start")]
    SameStart(String),
    #[error("the bundled prices can't be read: {0}")]
    BundledPrices(#[from] PriceFileError),
}

fn first_place(keys: &[UnknownKey]) -> Option<Place> {
    keys.first().and_then(|key| key.place)
}

impl Warning {
    pub(crate) fn describe(&self) -> ConfigurationWarning {
        let kind = match self {
            Self::UnknownKey(_) => ConfigurationWarningKind::UnknownKey,
            Self::UnknownRates { .. } => ConfigurationWarningKind::UnknownRates,
            Self::HiddenPrices { .. } => ConfigurationWarningKind::HiddenPrices,
        };
        let place = match self {
            Self::UnknownKey(key) => key.place,
            Self::UnknownRates { .. } | Self::HiddenPrices { .. } => None,
        };
        ConfigurationWarning {
            kind,
            place,
            message: self.in_full(),
        }
    }

    /// As its text, but it can hold a path, so it must not be logged above debug level.
    fn in_full(&self) -> String {
        match self {
            Self::UnknownKey(key) => format!("{self}: {}", key.name),
            _ => self.to_string(),
        }
    }
}

impl ConfigError {
    /// As its text, but it can hold a path, so it must not be logged above debug level.
    pub(crate) fn in_full(&self) -> String {
        match self {
            Self::UnknownKeyWithoutSource(keys) => {
                let names: Vec<_> = keys.iter().map(|key| key.name.as_str()).collect();
                format!("{self}. This isn't known: {}", names.join(", "))
            }
            _ => self.to_string(),
        }
    }

    pub(crate) fn kind(&self) -> ConfigurationProblemKind {
        match self {
            Self::Unreadable(_) => ConfigurationProblemKind::Unreadable,
            Self::Syntax { .. } => ConfigurationProblemKind::Syntax,
            Self::WrongType { .. } => ConfigurationProblemKind::WrongType,
            Self::UnknownKeyWithoutSource(_) => ConfigurationProblemKind::UnknownKey,
            Self::NoName(_)
            | Self::NoPath(_)
            | Self::UnknownMode(_)
            | Self::RelativePath(_)
            | Self::PathNotUnicode(_)
            | Self::HomeUnknown
            | Self::SameName(_)
            | Self::SameFolder(..) => ConfigurationProblemKind::InvalidSource,
            Self::NoModel | Self::NoRate { .. } | Self::InvalidRate { .. } | Self::NotADate(_) | Self::SameStart(_) => {
                ConfigurationProblemKind::InvalidPrice
            }
            Self::BundledPrices(_) => ConfigurationProblemKind::Other,
        }
    }

    pub(crate) fn place(&self) -> Option<Place> {
        match self {
            Self::Syntax { line, column, .. } | Self::WrongType { line, column } => Some(Place {
                line: *line,
                column: *column,
            }),
            Self::UnknownKeyWithoutSource(keys) => first_place(keys),
            _ => None,
        }
    }
}

/// What a source's path can depend on.
#[derive(Debug, Clone)]
struct Surroundings {
    home: Option<PathBuf>,
    default_source: PathBuf,
}

impl Config {
    /// A missing file means the defaults. `default_source` is collected if no source is named.
    pub fn read(file: &Path, default_source: &Path) -> Result<Self, ConfigError> {
        Self::understand(&read_text(file).map_err(ConfigError::Unreadable)?, default_source)
    }

    fn understand(text: &str, default_source: &Path) -> Result<Self, ConfigError> {
        let surroundings = Surroundings {
            home: env::home_dir(),
            default_source: default_source.to_owned(),
        };
        Self::parse(text, &surroundings, &PriceFile::bundled()?.prices)
    }

    pub(crate) fn source_names(&self) -> Vec<&str> {
        self.sources.iter().map(|source| source.name.as_str()).collect()
    }

    pub fn log_warnings(&self) {
        for warning in &self.warnings {
            tracing::warn!("{warning}");
            if let Warning::UnknownKey(key) = warning {
                tracing::debug!(key = key.name, "this key isn't known");
            }
        }
    }

    fn parse(text: &str, surroundings: &Surroundings, bundled: &[Price]) -> Result<Self, ConfigError> {
        let (file, unknown_keys) = file::read(text)?;
        let (price_overrides, price_warnings) = price::overrides(&file.prices, bundled)?;
        let unknown_keys = unknown_keys.into_iter().map(Warning::UnknownKey);
        Ok(Self {
            sources: source::sources(file.source.as_deref(), surroundings)?,
            uses_default_source: file.source.is_none(),
            price_overrides,
            auto_update_prices: file.prices.auto_update,
            check_updates: file.updates.check,
            warnings: unknown_keys.chain(price_warnings).collect(),
        })
    }
}

/// A missing file is as good as an empty one, unless it is a link to one that can't be reached.
fn read_text(file: &Path) -> io::Result<String> {
    let opened = match File::open(file) {
        Err(error) if error.kind() == ErrorKind::NotFound && !file.is_symlink() => return Ok(String::new()),
        opened => opened?,
    };
    let mut bytes = Vec::new();
    opened.take(MOST_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err(io::Error::new(ErrorKind::FileTooLarge, "it is larger than 1MB"));
    }
    String::from_utf8(bytes).map_err(|_| io::Error::new(ErrorKind::InvalidData, "it isn't valid UTF-8"))
}
