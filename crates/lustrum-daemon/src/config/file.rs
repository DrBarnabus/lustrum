use std::{collections::BTreeMap, fmt, ops::Range};

use lustrum_model::Place;
use serde::{
    Deserialize, Deserializer,
    de::{
        MapAccess, SeqAccess, Visitor,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};
use serde_ignored::Path;
use toml::{
    de::{DeTable, DeValue},
    value::Datetime,
};

use super::{ConfigError, UnknownKey};

/// Everything is optional, so that what is missing can be named.
#[derive(Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(default)]
pub struct File {
    pub source: Option<Vec<SourceEntry>>,
    pub prices: Prices,
    pub updates: Updates,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct SourceEntry {
    pub name: Option<String>,
    pub path: Option<String>,
    pub mode: Option<String>,
}

#[derive(Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(default)]
pub struct Prices {
    pub auto_update: bool,
    pub models: BTreeMap<String, PriceEntries>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(default)]
pub struct Updates {
    pub check: bool,
}

impl Default for Updates {
    fn default() -> Self {
        Self { check: true }
    }
}

/// A single table, or an array of them with different starts.
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct PriceEntries(pub Vec<PriceEntry>);

/// In US dollars per million tokens, or per web search.
#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct PriceEntry {
    #[cfg_attr(test, schemars(with = "Option<String>"))]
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
pub fn read(text: &str) -> Result<(File, Vec<UnknownKey>), ConfigError> {
    let table = DeTable::parse(text).map_err(|error| {
        let Place { line, column } = place_of(&error, text);
        ConfigError::Syntax {
            line,
            column,
            message: error.message().to_owned(),
        }
    })?;
    let mut unknown_paths = Vec::new();
    let file: Result<File, _> = serde_ignored::deserialize(toml::Deserializer::from(table.clone()), |path| {
        unknown_paths.push(names_in(&path));
    });
    let file = file.map_err(|error| {
        // Its message quotes the value.
        let Place { line, column } = place_of(&error, text);
        ConfigError::WrongType { line, column }
    })?;
    let table = DeValue::Table(table.into_inner());
    let unknown = |names: &[String]| UnknownKey {
        name: names.join("."),
        place: span_of(&table, names).map(|span| place_at(span.start, text)),
    };
    // It may be a misspelt source, and the default one would then be collected instead.
    let at_top: Vec<_> = unknown_paths.iter().filter(|names| names.len() == 1).collect();
    if file.source.is_none() && !at_top.is_empty() {
        let keys = at_top.into_iter().map(|names| unknown(names)).collect();
        return Err(ConfigError::UnknownKeyWithoutSource(keys));
    }
    Ok((file, unknown_paths.iter().map(|names| unknown(names)).collect()))
}

/// Those of the tables that lead to a key, and its own. A place in an array counts as a name.
fn names_in(path: &Path<'_>) -> Vec<String> {
    let (parent, name) = match path {
        Path::Root => return Vec::new(),
        Path::Map { parent, key } => (parent, Some(key.clone())),
        Path::Seq { parent, index } => (parent, Some(index.to_string())),
        Path::Some { parent } | Path::NewtypeStruct { parent } | Path::NewtypeVariant { parent } => (parent, None),
    };
    let mut names = names_in(parent);
    names.extend(name);
    names
}

/// Where the last of these names is written.
fn span_of(value: &DeValue<'_>, names: &[String]) -> Option<Range<usize>> {
    let (name, rest) = names.split_first()?;
    match value {
        DeValue::Table(table) => {
            let (key, value) = table.get_key_value(name.as_str())?;
            if rest.is_empty() {
                Some(key.span())
            } else {
                span_of(value.get_ref(), rest)
            }
        }
        DeValue::Array(values) => span_of(values.get(name.parse::<usize>().ok()?)?.get_ref(), rest),
        _ => None,
    }
}

fn place_of(error: &toml::de::Error, text: &str) -> Place {
    place_at(error.span().map_or(0, |span| span.start), text)
}

fn place_at(position: usize, text: &str) -> Place {
    let before = text.get(..position).unwrap_or(text);
    let column = before.chars().rev().take_while(|character| *character != '\n').count() + 1;
    Place {
        line: before.matches('\n').count() as u64 + 1,
        column: column as u64,
    }
}
