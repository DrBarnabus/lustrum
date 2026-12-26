mod file;
mod price;
mod source;
#[cfg(test)]
mod tests;

use std::{
    env, fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use lustrum_model::{Price, Source};
use lustrum_prices::{PriceFile, PriceFileError};

pub(crate) use source::is_same_folder;

/// What the user has set, or the default for whatever they haven't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub sources: Vec<Source>,
    /// They come before every other price of their models.
    pub price_overrides: Vec<Price>,
    pub warnings: Vec<Warning>,
}

/// Something that the user may not have meant, but that doesn't stop the start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Warning {
    #[error("config.toml has a key that isn't known and has no effect: {0}")]
    UnknownKey(String),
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

fn since(from: Option<&str>) -> String {
    from.map(|from| format!(" from {from}")).unwrap_or_default()
}

/// None of these quote a value that could be a path, because they are logged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    #[error("config.toml can't be read: {0}")]
    Unreadable(#[source] io::Error),
    #[error("config.toml can't be understood at line {line}, column {column}: {message}")]
    Syntax {
        line: usize,
        column: usize,
        message: String,
    },
    #[error("config.toml has a value of the wrong type at line {line}, column {column}")]
    WrongType { line: usize, column: usize },
    #[error("config.toml has no source, but a key that isn't known: {0}. A source starts with [[source]]")]
    UnknownKeyWithoutSource(String),
    #[error("a source in config.toml has no name")]
    NoName,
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

/// What a source's path can depend on.
#[derive(Debug, Clone, Default)]
struct Surroundings {
    home: Option<PathBuf>,
    claude_folder: Option<PathBuf>,
}

impl Surroundings {
    fn from_environment() -> Self {
        let claude_folder = env::var_os("CLAUDE_CONFIG_DIR").filter(|folder| !folder.is_empty());
        Self {
            home: env::home_dir(),
            claude_folder: claude_folder.map(PathBuf::from),
        }
    }
}

impl Config {
    /// A missing file means the defaults.
    pub fn read(file: &Path) -> Result<Self, ConfigError> {
        let text = match fs::read_to_string(file) {
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            text => text.map_err(ConfigError::Unreadable)?,
        };
        Self::parse(&text, &Surroundings::from_environment(), &PriceFile::bundled()?.prices)
    }

    fn parse(text: &str, surroundings: &Surroundings, bundled: &[Price]) -> Result<Self, ConfigError> {
        let (file, unknown_keys) = file::read(text)?;
        let (price_overrides, price_warnings) = price::overrides(&file.prices, bundled)?;
        let unknown_keys = unknown_keys.into_iter().map(Warning::UnknownKey);
        Ok(Self {
            sources: source::sources(file.source.as_deref(), surroundings)?,
            price_overrides,
            warnings: unknown_keys.chain(price_warnings).collect(),
        })
    }
}
