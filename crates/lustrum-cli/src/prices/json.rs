//! What `prices list --json` prints. It is converted from the model's types, so that a change to the protocol doesn't
//! change it by itself.
//!
//! Times are in UTC, as RFC 3339, and amounts are in dollars. An unknown rate is `null`.

use std::{cmp::Reverse, collections::BTreeMap};

use jiff::Timestamp;
use lustrum_model as model;
use serde::{Serialize, Serializer};

#[derive(Debug, Serialize)]
pub struct Prices {
    pub in_use: List<Price>,
    pub later: List<Price>,
}

/// The first rows of a list, and how many it has in all.
#[derive(Debug, Serialize)]
pub struct List<T> {
    pub total: u64,
    pub items: Vec<T>,
}

impl<T> List<T> {
    pub fn omitted(&self) -> u64 {
        self.total.saturating_sub(self.items.len() as u64)
    }
}

#[derive(Debug, Serialize)]
pub struct Price {
    pub model: String,
    pub origin: &'static str,
    /// `None` if it applies to all dates.
    pub starts_at: Option<String>,
    #[serde(flatten)]
    pub rates: Rates,
    pub web_search_usd_per_search: Option<Rate>,
    pub long_context: Option<LongContext>,
    pub speed_multipliers: BTreeMap<String, f64>,
    pub inference_region_multipliers: BTreeMap<String, f64>,
}

#[derive(Debug, Serialize)]
pub struct Rates {
    #[serde(rename = "input_usd_per_million_tokens")]
    pub input: Rate,
    #[serde(rename = "output_usd_per_million_tokens")]
    pub output: Rate,
    #[serde(rename = "cache_read_usd_per_million_tokens")]
    pub cache_read: Option<Rate>,
    #[serde(rename = "cache_write_5m_usd_per_million_tokens")]
    pub cache_write_5m: Option<Rate>,
    #[serde(rename = "cache_write_1h_usd_per_million_tokens")]
    pub cache_write_1h: Option<Rate>,
}

#[derive(Debug, Serialize)]
pub struct LongContext {
    pub over_tokens: u64,
    #[serde(flatten)]
    pub rates: Rates,
}

/// In nano-dollars, and written in dollars.
#[derive(Debug, Clone, Copy)]
pub struct Rate(pub u64);

impl Serialize for Rate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(self.0 as f64 / 1e9)
    }
}

impl Prices {
    pub fn new(prices: Vec<model::ListedPrice>, limit: usize) -> Self {
        let (mut in_use, mut later): (Vec<_>, Vec<_>) = prices.into_iter().partition(|listed| listed.is_in_use);
        // The user's own first, then the newest, so that a limit hides the oldest models.
        in_use.sort_by_key(|listed| {
            (
                listed.origin != model::PriceOrigin::Override,
                Reverse(listed.price.starts_at),
            )
        });
        later.sort_by_key(|listed| listed.price.starts_at);
        Self {
            in_use: first_of(in_use, limit),
            later: first_of(later, limit),
        }
    }
}

fn first_of(prices: Vec<model::ListedPrice>, limit: usize) -> List<Price> {
    List {
        total: prices.len() as u64,
        items: prices.into_iter().take(limit).map(price_of).collect(),
    }
}

fn price_of(listed: model::ListedPrice) -> Price {
    let model::ListedPrice {
        origin,
        is_in_use: _,
        price,
    } = listed;
    let model::Price {
        model,
        starts_at,
        rates,
        long_context,
        web_search_nanodollars,
        speed_multipliers,
        inference_region_multipliers,
    } = price;
    Price {
        model,
        origin: origin_of(origin),
        starts_at: Some(starts_at)
            .filter(|at| *at != 0)
            .and_then(|at| Timestamp::from_millisecond(at).ok())
            .map(|at| at.to_string()),
        rates: rates_of(rates),
        web_search_usd_per_search: web_search_nanodollars.map(Rate),
        long_context: long_context.map(
            |model::LongContext {
                 threshold_tokens,
                 rates,
             }| LongContext {
                over_tokens: threshold_tokens,
                rates: rates_of(rates),
            },
        ),
        speed_multipliers: multipliers_of(speed_multipliers),
        inference_region_multipliers: multipliers_of(inference_region_multipliers),
    }
}

fn origin_of(origin: model::PriceOrigin) -> &'static str {
    match origin {
        model::PriceOrigin::Bundled => "bundled",
        model::PriceOrigin::Downloaded => "downloaded",
        model::PriceOrigin::Override => "override",
    }
}

fn rates_of(rates: model::TokenRates) -> Rates {
    let model::TokenRates {
        input,
        output,
        cache_read,
        cache_write_5m,
        cache_write_1h,
    } = rates;
    Rates {
        input: Rate(input),
        output: Rate(output),
        cache_read: cache_read.map(Rate),
        cache_write_5m: cache_write_5m.map(Rate),
        cache_write_1h: cache_write_1h.map(Rate),
    }
}

fn multipliers_of(millionths: BTreeMap<String, u64>) -> BTreeMap<String, f64> {
    millionths
        .into_iter()
        .map(|(name, millionths)| (name, millionths as f64 / 1e6))
        .collect()
}
