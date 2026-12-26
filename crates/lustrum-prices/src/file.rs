use std::{
    collections::{BTreeMap, BTreeSet},
    iter,
};

use jiff::{civil::Date, tz::TimeZone};
use lustrum_model::{LongContext, Price, Timestamp, TokenRates};
use serde::Deserialize;
use toml::value::Datetime;

use crate::{FAST, PriceFile, US, UnlikeLitellm, costs_the_same};

const NANODOLLARS: f64 = 1_000_000_000.0;
const MILLION: u64 = 1_000_000;
const COMMIT_LENGTH: usize = 40;

#[derive(Debug, thiserror::Error)]
pub enum PriceFileError {
    #[error("the price file can't be read: {0}")]
    Format(#[from] toml::de::Error),
    #[error("the LiteLLM commit isn't a full commit ID")]
    Commit,
    #[error("the day of the comparison isn't a plain date")]
    Compared,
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
    #[error("{model}: the price from {from} has no {rate} rate")]
    MissingRate {
        model: String,
        from: String,
        rate: &'static str,
    },
    #[error("{model}: the price from {from} has a long context that starts at nothing")]
    Threshold { model: String, from: String },
    #[error("{model}: the price from {from} should name these rates as unusual: [{unusual}]")]
    Unusual {
        model: String,
        from: String,
        unusual: String,
    },
    #[error("{0}: LiteLLM's price is recorded, but it is the same")]
    LikeLitellm(String),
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
    compared: Datetime,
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
    unlike_litellm: Option<LitellmRates>,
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
struct LitellmRates {
    reason: String,
    #[serde(default)]
    speeds: Speeds,
    #[serde(default)]
    regions: Regions,
    web_search: Option<f64>,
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
    cache_read: Option<f64>,
    cache_write_5m: Option<f64>,
    cache_write_1h: Option<f64>,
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
    let compared_at = start_of_day(&file.compared).ok_or(PriceFileError::Compared)?;
    let web_search = nanodollars(file.web_search).ok_or(PriceFileError::WebSearch)?;
    let mut names = BTreeSet::new();
    let mut prices = Vec::new();
    let mut unlike_litellm = BTreeMap::new();
    for model in &file.model {
        let model_prices = model.prices(web_search)?;
        let litellm_price = model.litellm_price(compared_at, web_search, model_prices.last())?;
        for name in &model.names {
            if !names.insert(name) {
                return Err(PriceFileError::ListedTwice(name.clone()));
            }
            let named = |price: &Price| Price {
                model: name.clone(),
                ..price.clone()
            };
            prices.extend(model_prices.iter().map(named));
            unlike_litellm.extend(litellm_price.iter().map(|unlike| {
                let unlike = UnlikeLitellm {
                    reason: unlike.reason.clone(),
                    price: named(&unlike.price),
                };
                (name.clone(), unlike)
            }));
        }
    }
    Ok(PriceFile {
        litellm_commit: file.litellm_commit,
        compared_at,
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
        let speed_multipliers = multipliers(name, FAST, self.speeds.fast)?;
        let inference_region_multipliers = multipliers(name, US, self.regions.us)?;
        let mut prices: Vec<Price> = Vec::with_capacity(self.price.len());
        for dated in &self.price {
            let from = dated.from.to_string();
            let Some(starts_at) = start_of_day(&dated.from) else {
                return Err(PriceFileError::NotADate {
                    model: name.clone(),
                    from,
                });
            };
            for rates in iter::once(&dated.rates).chain(dated.long_context.as_ref().map(|long| &long.rates)) {
                if let Some(rate) = rates.missing() {
                    return Err(PriceFileError::MissingRate {
                        model: name.clone(),
                        from,
                        rate: rate.name(),
                    });
                }
            }
            let price = Price {
                model: name.clone(),
                starts_at,
                rates: dated.rates.read(name, &from)?,
                long_context: long_context(name, &from, dated.long_context.as_ref())?,
                web_search_nanodollars: Some(web_search),
                speed_multipliers: speed_multipliers.clone(),
                inference_region_multipliers: inference_region_multipliers.clone(),
            };
            if prices.last().is_some_and(|last| last.starts_at >= price.starts_at) {
                return Err(PriceFileError::OutOfOrder {
                    model: name.clone(),
                    from,
                });
            }
            if !dated.source.starts_with("https://") {
                return Err(PriceFileError::NoSource {
                    model: name.clone(),
                    from,
                });
            }
            prices.push(price);
        }
        Ok(prices)
    }

    fn litellm_price(
        &self,
        compared_at: Timestamp,
        web_search: u64,
        latest: Option<&Price>,
    ) -> Result<Option<UnlikeLitellm>, PriceFileError> {
        const FROM: &str = "LiteLLM";
        let (Some(theirs), Some(latest)) = (&self.unlike_litellm, latest) else {
            return Ok(None);
        };
        let model = &latest.model;
        let price = Price {
            model: model.clone(),
            starts_at: compared_at,
            rates: theirs.rates.read(model, FROM)?,
            long_context: long_context(model, FROM, theirs.long_context.as_ref())?,
            web_search_nanodollars: match theirs.web_search {
                Some(price) => Some(nanodollars(price).ok_or(PriceFileError::WebSearch)?),
                None => Some(web_search),
            },
            speed_multipliers: multipliers(model, FAST, theirs.speeds.fast)?,
            inference_region_multipliers: multipliers(model, US, theirs.regions.us)?,
        };
        if costs_the_same(&price, latest) {
            return Err(PriceFileError::LikeLitellm(model.clone()));
        }
        Ok(Some(UnlikeLitellm {
            reason: theirs.reason.clone(),
            price,
        }))
    }
}

impl Rates {
    fn missing(&self) -> Option<Ratio> {
        [
            (Ratio::CacheRead, self.cache_read),
            (Ratio::CacheWrite5m, self.cache_write_5m),
            (Ratio::CacheWrite1h, self.cache_write_1h),
        ]
        .into_iter()
        .find_map(|(ratio, rate)| rate.is_none().then_some(ratio))
    }

    fn read(&self, model: &str, from: &str) -> Result<TokenRates, PriceFileError> {
        let nanodollars = |dollars: f64| {
            nanodollars(dollars).ok_or_else(|| PriceFileError::Rate {
                model: model.to_owned(),
                from: from.to_owned(),
            })
        };
        let token_rates = TokenRates {
            input: nanodollars(self.input)?,
            output: nanodollars(self.output)?,
            cache_read: self.cache_read.map(nanodollars).transpose()?,
            cache_write_5m: self.cache_write_5m.map(nanodollars).transpose()?,
            cache_write_1h: self.cache_write_1h.map(nanodollars).transpose()?,
        };
        let unusual = Ratio::broken_by(&token_rates);
        if unusual != self.unusual {
            return Err(PriceFileError::Unusual {
                model: model.to_owned(),
                from: from.to_owned(),
                unusual: unusual.into_iter().map(Ratio::name).collect::<Vec<_>>().join(", "),
            });
        }
        Ok(token_rates)
    }
}

fn long_context(model: &str, from: &str, long: Option<&LongRates>) -> Result<Option<LongContext>, PriceFileError> {
    let Some(long) = long else {
        return Ok(None);
    };
    if long.over == 0 {
        return Err(PriceFileError::Threshold {
            model: model.to_owned(),
            from: from.to_owned(),
        });
    }
    Ok(Some(LongContext {
        threshold_tokens: long.over,
        rates: long.rates.read(model, from)?,
    }))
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
