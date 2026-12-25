use std::collections::{BTreeMap, BTreeSet};

use jiff::{civil::Date, tz::TimeZone};
use lustrum_model::{LongContext, Price, Timestamp, TokenRates};
use serde::Deserialize;
use toml::value::Datetime;

use crate::PriceFile;

const NANODOLLARS: f64 = 1_000_000_000.0;
const MILLION: u64 = 1_000_000;
const COMMIT_LENGTH: usize = 40;

#[derive(Debug, thiserror::Error)]
pub enum PriceFileError {
    #[error("the price file can't be read: {0}")]
    Format(#[from] toml::de::Error),
    #[error("the LiteLLM commit isn't a full commit ID")]
    Commit,
    #[error("a web search needs a price above zero, to the nano-dollar")]
    WebSearch,
    #[error("a model has no name")]
    NoName,
    #[error("{0} is listed twice")]
    ListedTwice(String),
    #[error("{0} has no price")]
    NoPrice(String),
    #[error("{model}: {value} isn't a multiplier above one")]
    Multiplier { model: String, value: String },
    #[error("{model}: {from} isn't a plain date")]
    NotADate { model: String, from: String },
    #[error("{model}: the price from {from} doesn't come after the one before it")]
    OutOfOrder { model: String, from: String },
    #[error("{model}: the price from {from} has no source on the web")]
    NoSource { model: String, from: String },
    #[error("{model}: the price from {from} has a rate that isn't above zero, to the nano-dollar")]
    Rate { model: String, from: String },
    #[error("{model}: the price from {from} has a long context that starts at nothing")]
    Threshold { model: String, from: String },
    #[error("{model}: the price from {from} should name these rates as unusual: [{unusual}]")]
    Unusual {
        model: String,
        from: String,
        unusual: String,
    },
}

/// A rate that is normally a fixed multiple of the input rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub enum Ratio {
    #[serde(rename = "output")]
    Output,
    #[serde(rename = "cache_read")]
    CacheRead,
    #[serde(rename = "cache_write_5m")]
    CacheWrite5m,
    #[serde(rename = "cache_write_1h")]
    CacheWrite1h,
}

impl Ratio {
    pub fn name(self) -> &'static str {
        match self {
            Self::Output => "output",
            Self::CacheRead => "cache_read",
            Self::CacheWrite5m => "cache_write_5m",
            Self::CacheWrite1h => "cache_write_1h",
        }
    }

    /// Those that these rates break.
    pub fn broken_by(rates: &TokenRates) -> BTreeSet<Self> {
        [
            (Self::Output, Some(rates.output), 5_000),
            (Self::CacheRead, rates.cache_read, 100),
            (Self::CacheWrite5m, rates.cache_write_5m, 1_250),
            (Self::CacheWrite1h, rates.cache_write_1h, 2_000),
        ]
        .into_iter()
        .filter(|&(_, rate, thousandths)| {
            rate.is_some_and(|rate| u128::from(rate) * 1_000 != u128::from(rates.input) * thousandths)
        })
        .map(|(ratio, ..)| ratio)
        .collect()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    litellm_commit: String,
    web_search: f64,
    model: Vec<Model>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    names: Vec<String>,
    #[serde(default)]
    speeds: Speeds,
    #[serde(default)]
    regions: Regions,
    unlike_litellm: Option<String>,
    price: Vec<DatedRates>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Speeds {
    fast: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Regions {
    us: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DatedRates {
    from: Datetime,
    source: String,
    rates: Rates,
    long_context: Option<LongRates>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LongRates {
    over: u64,
    rates: Rates,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rates {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write_5m: f64,
    cache_write_1h: f64,
    #[serde(default)]
    unusual: BTreeSet<Ratio>,
}

pub fn read(text: &str) -> Result<PriceFile, PriceFileError> {
    let file: File = toml::from_str(text)?;
    let is_commit = file.litellm_commit.len() == COMMIT_LENGTH
        && file
            .litellm_commit
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if !is_commit {
        return Err(PriceFileError::Commit);
    }
    let web_search = nanodollars(file.web_search).ok_or(PriceFileError::WebSearch)?;
    let mut names = BTreeSet::new();
    let mut prices = Vec::new();
    let mut unlike_litellm = BTreeMap::new();
    for model in &file.model {
        let model_prices = model.prices(web_search)?;
        for name in &model.names {
            if !names.insert(name) {
                return Err(PriceFileError::ListedTwice(name.clone()));
            }
            prices.extend(model_prices.iter().map(|price| Price {
                model: name.clone(),
                ..price.clone()
            }));
            unlike_litellm.extend(model.unlike_litellm.iter().map(|reason| (name.clone(), reason.clone())));
        }
    }
    Ok(PriceFile {
        litellm_commit: file.litellm_commit,
        unlike_litellm,
        prices,
    })
}

impl Model {
    fn prices(&self, web_search: u64) -> Result<Vec<Price>, PriceFileError> {
        let name = self
            .names
            .first()
            .filter(|_| self.names.iter().all(|name| !name.trim().is_empty()))
            .ok_or(PriceFileError::NoName)?;
        if self.price.is_empty() {
            return Err(PriceFileError::NoPrice(name.clone()));
        }
        let speed_multipliers = multipliers(name, "fast", self.speeds.fast)?;
        let inference_region_multipliers = multipliers(name, "us", self.regions.us)?;
        let mut prices: Vec<Price> = Vec::with_capacity(self.price.len());
        for dated in &self.price {
            let price = Price {
                model: name.clone(),
                starts_at: dated.starts_at(name)?,
                rates: dated.token_rates(name, &dated.rates)?,
                long_context: dated.long_context(name)?,
                web_search_nanodollars: Some(web_search),
                speed_multipliers: speed_multipliers.clone(),
                inference_region_multipliers: inference_region_multipliers.clone(),
            };
            if prices.last().is_some_and(|last| last.starts_at >= price.starts_at) {
                return Err(PriceFileError::OutOfOrder {
                    model: name.clone(),
                    from: dated.from.to_string(),
                });
            }
            if !dated.source.starts_with("https://") {
                return Err(PriceFileError::NoSource {
                    model: name.clone(),
                    from: dated.from.to_string(),
                });
            }
            prices.push(price);
        }
        Ok(prices)
    }
}

impl DatedRates {
    fn starts_at(&self, model: &str) -> Result<Timestamp, PriceFileError> {
        start_of_day(&self.from).ok_or_else(|| PriceFileError::NotADate {
            model: model.to_owned(),
            from: self.from.to_string(),
        })
    }

    fn long_context(&self, model: &str) -> Result<Option<LongContext>, PriceFileError> {
        let Some(long) = &self.long_context else {
            return Ok(None);
        };
        if long.over == 0 {
            return Err(PriceFileError::Threshold {
                model: model.to_owned(),
                from: self.from.to_string(),
            });
        }
        Ok(Some(LongContext {
            threshold_tokens: long.over,
            rates: self.token_rates(model, &long.rates)?,
        }))
    }

    fn token_rates(&self, model: &str, rates: &Rates) -> Result<TokenRates, PriceFileError> {
        let nanodollars = |dollars: f64| {
            nanodollars(dollars).ok_or_else(|| PriceFileError::Rate {
                model: model.to_owned(),
                from: self.from.to_string(),
            })
        };
        let token_rates = TokenRates {
            input: nanodollars(rates.input)?,
            output: nanodollars(rates.output)?,
            cache_read: Some(nanodollars(rates.cache_read)?),
            cache_write_5m: Some(nanodollars(rates.cache_write_5m)?),
            cache_write_1h: Some(nanodollars(rates.cache_write_1h)?),
        };
        let unusual = Ratio::broken_by(&token_rates);
        if unusual != rates.unusual {
            return Err(PriceFileError::Unusual {
                model: model.to_owned(),
                from: self.from.to_string(),
                unusual: unusual.into_iter().map(Ratio::name).collect::<Vec<_>>().join(", "),
            });
        }
        Ok(token_rates)
    }
}

fn multipliers(model: &str, value: &str, times: Option<f64>) -> Result<BTreeMap<String, u64>, PriceFileError> {
    let Some(times) = times else {
        return Ok(BTreeMap::new());
    };
    let millionths = whole(times * MILLION as f64)
        .filter(|&millionths| millionths > MILLION)
        .ok_or_else(|| PriceFileError::Multiplier {
            model: model.to_owned(),
            value: value.to_owned(),
        })?;
    Ok([(value.to_owned(), millionths)].into())
}

/// 00:00 UTC on that date, which is when a price starts. `None` unless it is a plain date.
pub fn start_of_day(date: &Datetime) -> Option<Timestamp> {
    let (Some(date), None, None) = (date.date, date.time, date.offset) else {
        return None;
    };
    let year = i16::try_from(date.year).ok()?;
    let month = i8::try_from(date.month).ok()?;
    let date = Date::new(year, month, i8::try_from(date.day).ok()?).ok()?;
    Some(date.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp().as_millisecond())
}

/// `None` unless it is above zero and has no part smaller than a nano-dollar.
pub fn nanodollars(dollars: f64) -> Option<u64> {
    whole(dollars * NANODOLLARS)
}

/// The whole number above zero that this stands for, allowing for the inexactness of a decimal fraction.
fn whole(value: f64) -> Option<u64> {
    const LARGEST: f64 = (1_u64 << 50) as f64;
    let rounded = value.round();
    ((1.0..=LARGEST).contains(&rounded) && (value - rounded).abs() < 0.001).then_some(rounded as u64)
}
