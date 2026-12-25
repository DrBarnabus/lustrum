use std::{collections::BTreeMap, fmt};

use serde::{
    Deserialize, Deserializer,
    de::{
        MapAccess, SeqAccess, Visitor,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};
use serde_ignored::Path;
use toml::value::Datetime;

use super::ConfigError;

/// Everything is optional, so that what is missing can be named.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct File {
    pub source: Option<Vec<SourceEntry>>,
    pub prices: Prices,
}

#[derive(Deserialize)]
pub struct SourceEntry {
    pub name: Option<String>,
    pub path: Option<String>,
    pub mode: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Prices {
    pub models: BTreeMap<String, PriceEntries>,
}

/// A single table, or an array of them with different starts.
pub struct PriceEntries(pub Vec<PriceEntry>);

/// In US dollars per million tokens, or per web search.
#[derive(Deserialize)]
pub struct PriceEntry {
    pub from: Option<Datetime>,
    pub input: Option<f64>,
    pub output: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write_5m: Option<f64>,
    pub cache_write_1h: Option<f64>,
    pub web_search: Option<f64>,
}

impl<'de> Deserialize<'de> for PriceEntries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntriesVisitor;

        impl<'de> Visitor<'de> for EntriesVisitor {
            type Value = PriceEntries;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a table or an array of tables")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                let entry = PriceEntry::deserialize(MapAccessDeserializer::new(map))?;
                Ok(PriceEntries(vec![entry]))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, entries: A) -> Result<Self::Value, A::Error> {
                Deserialize::deserialize(SeqAccessDeserializer::new(entries)).map(PriceEntries)
            }
        }

        deserializer.deserialize_any(EntriesVisitor)
    }
}

/// Also returns the keys that aren't known.
pub fn read(text: &str) -> Result<(File, Vec<String>), ConfigError> {
    let file = toml::Deserializer::parse(text).map_err(|error| {
        let (line, column) = place_of(&error, text);
        ConfigError::Syntax {
            line,
            column,
            message: error.message().to_owned(),
        }
    })?;
    let mut unknown_keys = Vec::new();
    let mut unknown_at_top = Vec::new();
    let file: Result<File, _> = serde_ignored::deserialize(file, |key| {
        if let Path::Map {
            parent: Path::Root,
            key,
        } = &key
        {
            unknown_at_top.push(key.clone());
        }
        // It marks everything optional.
        unknown_keys.push(key.to_string().replace(".?", ""));
    });
    let file = file.map_err(|error| {
        // Its message quotes the value.
        let (line, column) = place_of(&error, text);
        ConfigError::WrongType { line, column }
    })?;
    // It may be a misspelt source, and the default one would then be collected instead.
    if file.source.is_none() && !unknown_at_top.is_empty() {
        return Err(ConfigError::UnknownKeyWithoutSource(unknown_at_top.join(", ")));
    }
    Ok((file, unknown_keys))
}

/// The line and column, both counted from 1.
fn place_of(error: &toml::de::Error, text: &str) -> (usize, usize) {
    let start = error.span().map_or(0, |span| span.start);
    let before = text.get(..start).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let column = before.chars().rev().take_while(|character| *character != '\n').count() + 1;
    (line, column)
}
