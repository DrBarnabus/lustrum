use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::{Timestamp, named::named};

/// A missing rate isn't known. It never means free.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Price {
    pub model: String,
    pub starts_at: Timestamp,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricesRequest {
    /// The current moment. It decides which prices are in use, and which only start later.
    pub now: Timestamp,
}

/// A price that is in use, or that is known to take the place of one later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedPrice {
    pub origin: PriceOrigin,
    /// Whether a call made now costs this. It can also have a start that is still to come, because calls from before
    /// every price of a model take the first one.
    pub is_in_use: bool,
    /// An override without a date starts at 0.
    pub price: Price,
}

/// How looking for newer prices went, as far back as anyone needs to know.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PriceCheck {
    /// The last time that it succeeded.
    pub checked_at: Option<Timestamp>,
    /// The last time that it brought other prices than before.
    pub changed_at: Option<Timestamp>,
    /// `None` unless it failed the last time.
    pub failure: Option<PriceCheckFailure>,
    /// The models that kept the price they had the last time that it succeeded, because the listed one can't be right.
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceCheckFailure {
    pub at: Timestamp,
    pub problem: PriceCheckProblem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum PriceCheckProblem {
    /// The host of the price list or a proxy can't be reached.
    Unreachable,
    /// There is no secure connection to the host, for example because its certificate isn't trusted.
    NotSecure,
    /// The host doesn't give out the list.
    Refused,
    TimedOut,
    /// What the host sent isn't a price list.
    NotAList,
    /// Too few of the models that Lustrum knows have a usable price in it.
    TooFewModels,
    /// The service ended before it had a result.
    Interrupted,
    /// The new prices couldn't be stored.
    NotStored,
    Other,
}

named!(PriceCheckProblem);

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
