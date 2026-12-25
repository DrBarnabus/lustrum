use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::named::named;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub path: String,
    pub agent_type: String,
    pub mode: SourceMode,
    pub state: SourceState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SourceMode {
    Auto,
    Watch,
    Poll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SourceState {
    Online,
    Offline,
}

/// What is stored about one source item, for its collector to carry on from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceItem {
    pub name: String,
    pub checkpoint: Vec<u8>,
    pub reading: u32,
    /// The newest that has read the item.
    pub parser_version: u32,
    /// It has gone from its source, but what was read from it is kept.
    pub expired: bool,
}

named!(SourceMode, SourceState);
