use std::collections::{BTreeMap, BTreeSet};

use lustrum_model::{Price, Timestamp, TokenRates};
use lustrum_prices::{nanodollars, start_of_day};

use super::{
    ConfigError, Warning,
    file::{PriceEntry, Prices},
};

/// No call is older than this.
const ALL_DATES: Timestamp = 0;

/// `bundled` is what they come before.
pub fn overrides(prices: &Prices, bundled: &[Price]) -> Result<(Vec<Price>, Vec<Warning>), ConfigError> {
    let mut overrides: Vec<Price> = Vec::new();
    let mut warnings = Vec::new();
    for (model, entries) in &prices.models {
        if model.trim().is_empty() {
            return Err(ConfigError::NoModel);
        }
        for entry in &entries.0 {
            let price = entry.price(model)?;
            let is_same = |other: &Price| (&other.model, other.starts_at) == (&price.model, price.starts_at);
            if overrides.iter().any(is_same) {
                return Err(ConfigError::SameStart(model.clone()));
            }
            warnings.extend(entry.unknown_rates(model));
            overrides.push(price);
        }
        let of_model: Vec<_> = overrides.iter().filter(|price| price.model == *model).collect();
        for (entry, price) in entries.0.iter().zip(&of_model) {
            let later = of_model.iter().map(|other| other.starts_at);
            let end = later.filter(|start| *start > price.starts_at).min();
            let effects = effects_of_hiding(bundled, price, end.unwrap_or(Timestamp::MAX));
            if !effects.is_empty() {
                warnings.push(Warning::HiddenPrices {
                    model: model.clone(),
                    from: entry.from.as_ref().map(ToString::to_string),
                    effects,
                });
            }
        }
    }
    Ok((overrides, warnings))
}

impl PriceEntry {
    fn price(&self, model: &str) -> Result<Price, ConfigError> {
        let required = |rate, dollars| {
            known(model, rate, dollars)?.ok_or_else(|| ConfigError::NoRate {
                model: model.to_owned(),
                rate,
            })
        };
        let rates = TokenRates {
            input: required("input", self.input)?,
            output: required("output", self.output)?,
            cache_read: known(model, "cache_read", self.cache_read)?,
            cache_write_5m: known(model, "cache_write_5m", self.cache_write_5m)?,
            cache_write_1h: known(model, "cache_write_1h", self.cache_write_1h)?,
        };
        let starts_at = match &self.from {
            Some(from) => start_of_day(from).ok_or_else(|| ConfigError::NotADate(model.to_owned()))?,
            None => ALL_DATES,
        };
        Ok(Price {
            model: model.to_owned(),
            starts_at,
            rates,
            long_context: None,
            web_search_nanodollars: known(model, "web_search", self.web_search)?,
            speed_multipliers: BTreeMap::new(),
            inference_region_multipliers: BTreeMap::new(),
        })
    }

    fn unknown_rates(&self, model: &str) -> Option<Warning> {
        let optional = [
            ("cache_read", self.cache_read),
            ("cache_write_5m", self.cache_write_5m),
            ("cache_write_1h", self.cache_write_1h),
            ("web_search", self.web_search),
        ];
        let rates: Vec<_> = optional
            .into_iter()
            .filter_map(|(rate, dollars)| dollars.is_none().then_some(rate))
            .collect();
        (!rates.is_empty()).then(|| Warning::UnknownRates {
            model: model.to_owned(),
            from: self.from.as_ref().map(ToString::to_string),
            rates,
        })
    }
}

/// What changes for calls between the start of the override and that end, because it can't say all that a bundled price
/// does.
fn effects_of_hiding(bundled: &[Price], price: &Price, end: Timestamp) -> Vec<String> {
    let mut of_model: Vec<_> = bundled.iter().filter(|other| other.model == price.model).collect();
    of_model.sort_by_key(|other| other.starts_at);
    let mut long_contexts = BTreeSet::new();
    let mut speeds = BTreeSet::new();
    let mut regions = BTreeSet::new();
    for (index, hidden) in of_model.iter().enumerate() {
        // The first price also applies to every call before it.
        let starts_in_time = index == 0 || hidden.starts_at < end;
        let ends_in_time = of_model
            .get(index + 1)
            .is_none_or(|next| next.starts_at > price.starts_at);
        if starts_in_time && ends_in_time {
            long_contexts.extend(hidden.long_context.as_ref().map(|long| long.threshold_tokens));
            speeds.extend(hidden.speed_multipliers.keys());
            regions.extend(hidden.inference_region_multipliers.keys());
        }
    }
    let long = long_contexts.iter();
    let long = long.map(|tokens| format!("calls with over {tokens} tokens of input cost its normal rates"));
    let speeds = speeds
        .iter()
        .map(|speed| format!("calls at {speed} speed are left unpriced"));
    let regions = regions
        .iter()
        .map(|region| format!("calls in the {region} region are left unpriced"));
    long.chain(speeds).chain(regions).collect()
}

/// `None` if it isn't given. Something can be free, but only if that is said.
fn known(model: &str, rate: &'static str, dollars: Option<f64>) -> Result<Option<u64>, ConfigError> {
    let nanodollars = |dollars| if dollars == 0.0 { Some(0) } else { nanodollars(dollars) };
    dollars
        .map(|dollars| {
            nanodollars(dollars).ok_or_else(|| ConfigError::InvalidRate {
                model: model.to_owned(),
                rate,
            })
        })
        .transpose()
}
