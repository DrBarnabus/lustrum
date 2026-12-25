use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::{Timestamp, named::named};

/// A missing rate isn't known. It never means free.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Price {
    pub model: String,
    pub starts_at: Timestamp,
    pub origin: PriceOrigin,
    pub withdrawn: bool,
    pub rates: TokenRates,
    pub long_context: Option<LongContext>,
    pub web_search_nanodollars: Option<u64>,
    /// In millionths, by speed. They apply to tokens, not to web searches.
    pub speed_multipliers: BTreeMap<String, u64>,
    /// In millionths, by region. They apply to tokens, not to web searches.
    pub inference_region_multipliers: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum PriceOrigin {
    Bundled,
    Downloaded,
    Override,
}

named!(PriceOrigin);

/// In nano-dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenRates {
    pub input: u64,
    pub output: u64,
    pub cache_read: Option<u64>,
    pub cache_write_5m: Option<u64>,
    pub cache_write_1h: Option<u64>,
}

/// Rates for every token of a call whose input, including cache reads and writes, is over the threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LongContext {
    pub threshold_tokens: u64,
    pub rates: TokenRates,
}
