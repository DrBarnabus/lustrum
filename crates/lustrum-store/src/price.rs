//! What a call costs by the stored prices.

use std::{cmp::Reverse, collections::BTreeMap};

use lustrum_model::{LongContext, Price, PriceOrigin, TokenRates};
use rusqlite::{Connection, Row};

use crate::WriteError;

const MILLION: i128 = 1_000_000;
/// A price per million tokens, times two multipliers in millionths.
const SCALE: i128 = MILLION * MILLION * MILLION;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub speed: Option<String>,
    pub inference_region: Option<String>,
    pub web_searches: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_5m_tokens: i64,
    pub cache_write_1h_tokens: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_write_5m: Option<i64>,
    pub cache_write_1h: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terms {
    pub starts_at: i64,
    pub origin: String,
    pub withdrawn: bool,
    pub rates: Rates,
    pub web_search: Option<i64>,
    pub long_context_threshold: Option<i64>,
    pub long_context_rates: Rates,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Multiplier {
    pub applies_to: String,
    pub value: String,
    pub millionths: i64,
    pub withdrawn: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredPrice {
    pub id: i64,
    pub terms: Terms,
    pub multipliers: Vec<Multiplier>,
}

pub const SPEED: &str = "speed";
pub const INFERENCE_REGION: &str = "inference_region";

/// The latest override that had started, or else the latest other price that had. A call from before every price takes
/// the first one.
pub fn in_force(prices: &[StoredPrice], at: i64) -> Option<&StoredPrice> {
    let usable = || prices.iter().filter(|price| !price.terms.withdrawn);
    usable()
        .filter(|price| price.terms.starts_at <= at)
        .max_by_key(|price| {
            (
                price.terms.origin == PriceOrigin::Override.name(),
                price.terms.starts_at,
                Reverse(price.rank()),
            )
        })
        .or_else(|| usable().min_by_key(|price| (price.terms.starts_at, price.rank())))
}

impl Usage {
    pub fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            speed: row.get("speed")?,
            inference_region: row.get("inference_region")?,
            web_searches: row.get("web_searches")?,
            input_tokens: row.get("input_tokens")?,
            output_tokens: row.get("output_tokens")?,
            cache_read_tokens: row.get("cache_read_tokens")?,
            cache_write_5m_tokens: row.get("cache_write_5m_tokens")?,
            cache_write_1h_tokens: row.get("cache_write_1h_tokens")?,
        })
    }

    fn context_tokens(&self) -> Option<i64> {
        [
            self.cache_read_tokens,
            self.cache_write_5m_tokens,
            self.cache_write_1h_tokens,
        ]
        .into_iter()
        .try_fold(self.input_tokens, i64::checked_add)
    }
}

impl StoredPrice {
    fn rank(&self) -> usize {
        let origins = [PriceOrigin::Override, PriceOrigin::Bundled];
        origins
            .iter()
            .position(|origin| origin.name() == self.terms.origin)
            .unwrap_or(origins.len())
    }

    /// In nano-dollars, rounded once to the nearest whole one, with halves rounded up. `None` if a rate that the call
    /// needs is missing, or if the cost is too large to store.
    pub fn cost(&self, usage: &Usage) -> Option<i64> {
        rounded(self.exact_cost(usage)?)
    }

    /// What the call cost above the cost if all its context had been read from the cache, rounded in the same way.
    /// `None` if a rate is missing, also if only the price of cache reads is.
    pub fn cost_above_cache_reads(&self, usage: &Usage) -> Option<i64> {
        let from_cache = Usage {
            input_tokens: 0,
            cache_read_tokens: usage.context_tokens()?,
            cache_write_5m_tokens: 0,
            cache_write_1h_tokens: 0,
            ..usage.clone()
        };
        let above = self.exact_cost(usage)?.checked_sub(self.exact_cost(&from_cache)?)?;
        rounded(above.max(0))
    }

    /// In nano-dollars times [`SCALE`].
    fn exact_cost(&self, usage: &Usage) -> Option<i128> {
        let context = usage.context_tokens()?;
        let rates = match self.terms.long_context_threshold {
            Some(threshold) if context > threshold => &self.terms.long_context_rates,
            _ => &self.terms.rates,
        };
        let tokens = [
            charge(usage.input_tokens, rates.input)?,
            charge(usage.output_tokens, rates.output)?,
            charge(usage.cache_read_tokens, rates.cache_read)?,
            charge(usage.cache_write_5m_tokens, rates.cache_write_5m)?,
            charge(usage.cache_write_1h_tokens, rates.cache_write_1h)?,
        ]
        .into_iter()
        .try_fold(0_i128, i128::checked_add)?;
        tokens
            .checked_mul(self.multiplier(SPEED, usage.speed.as_deref())?)?
            .checked_mul(self.multiplier(INFERENCE_REGION, usage.inference_region.as_deref())?)?
            .checked_add(charge(usage.web_searches, self.terms.web_search)?.checked_mul(SCALE)?)
    }

    fn multiplier(&self, applies_to: &str, value: Option<&str>) -> Option<i128> {
        let Some(value) = value else {
            return Some(MILLION);
        };
        self.multipliers
            .iter()
            .find(|multiplier| {
                !multiplier.withdrawn && multiplier.applies_to == applies_to && multiplier.value == value
            })
            .map(|multiplier| multiplier.millionths.into())
    }
}

fn rounded(exact_cost: i128) -> Option<i64> {
    i64::try_from(exact_cost.checked_add(SCALE / 2)? / SCALE).ok()
}

fn charge(count: i64, rate: Option<i64>) -> Option<i128> {
    if count == 0 {
        return Some(0);
    }
    i128::from(count).checked_mul(rate?.into())
}

impl Rates {
    /// `None` without an input and output rate.
    fn token_rates(&self) -> Result<Option<TokenRates>, WriteError> {
        let (Some(input), Some(output)) = (self.input, self.output) else {
            return Ok(None);
        };
        Ok(Some(TokenRates {
            input: unsigned(input)?,
            output: unsigned(output)?,
            cache_read: self.cache_read.map(unsigned).transpose()?,
            cache_write_5m: self.cache_write_5m.map(unsigned).transpose()?,
            cache_write_1h: self.cache_write_1h.map(unsigned).transpose()?,
        }))
    }
}

impl Terms {
    pub fn price(&self, model: String, multipliers: &[Multiplier]) -> Result<Price, WriteError> {
        let long_context = match (self.long_context_threshold, self.long_context_rates.token_rates()?) {
            (Some(threshold), Some(rates)) => Some(LongContext {
                threshold_tokens: unsigned(threshold)?,
                rates,
            }),
            _ => None,
        };
        let mut speed_multipliers = BTreeMap::new();
        let mut inference_region_multipliers = BTreeMap::new();
        for multiplier in multipliers.iter().filter(|multiplier| !multiplier.withdrawn) {
            let by_value = match multiplier.applies_to.as_str() {
                SPEED => &mut speed_multipliers,
                INFERENCE_REGION => &mut inference_region_multipliers,
                _ => return Err(WriteError::UnexpectedValue),
            };
            by_value.insert(multiplier.value.clone(), unsigned(multiplier.millionths)?);
        }
        Ok(Price {
            model,
            starts_at: self.starts_at,
            rates: self.rates.token_rates()?.ok_or(WriteError::UnexpectedValue)?,
            long_context,
            web_search_nanodollars: self.web_search.map(unsigned).transpose()?,
            speed_multipliers,
            inference_region_multipliers,
        })
    }

    pub fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            starts_at: row.get("starts_at")?,
            origin: row.get("origin")?,
            withdrawn: row.get("withdrawn")?,
            rates: Rates {
                input: row.get("input_nanodollars_per_million")?,
                output: row.get("output_nanodollars_per_million")?,
                cache_read: row.get("cache_read_nanodollars_per_million")?,
                cache_write_5m: row.get("cache_write_5m_nanodollars_per_million")?,
                cache_write_1h: row.get("cache_write_1h_nanodollars_per_million")?,
            },
            web_search: row.get("web_search_nanodollars")?,
            long_context_threshold: row.get("long_context_threshold_tokens")?,
            long_context_rates: Rates {
                input: row.get("long_input_nanodollars_per_million")?,
                output: row.get("long_output_nanodollars_per_million")?,
                cache_read: row.get("long_cache_read_nanodollars_per_million")?,
                cache_write_5m: row.get("long_cache_write_5m_nanodollars_per_million")?,
                cache_write_1h: row.get("long_cache_write_1h_nanodollars_per_million")?,
            },
        })
    }
}

/// Even if it has been withdrawn.
pub fn find(connection: &Connection, id: i64) -> rusqlite::Result<StoredPrice> {
    let mut statement = connection.prepare_cached("SELECT * FROM price WHERE id = ?1")?;
    let terms = statement.query_row([id], Terms::read)?;
    Ok(StoredPrice {
        id,
        terms,
        multipliers: load_multipliers(connection, id)?,
    })
}

pub fn load_multipliers(connection: &Connection, price_id: i64) -> rusqlite::Result<Vec<Multiplier>> {
    let mut statement = connection.prepare_cached("SELECT * FROM price_multiplier WHERE price_id = ?1")?;
    let rows = statement.query_map([price_id], |row| {
        Ok(Multiplier {
            applies_to: row.get("applies_to")?,
            value: row.get("value")?,
            millionths: row.get("multiplier_millionths")?,
            withdrawn: row.get("withdrawn")?,
        })
    })?;
    rows.collect()
}

fn unsigned(value: i64) -> Result<u64, WriteError> {
    u64::try_from(value).map_err(|_| WriteError::UnexpectedValue)
}
