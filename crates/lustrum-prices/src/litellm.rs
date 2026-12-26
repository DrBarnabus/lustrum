use std::collections::{BTreeMap, BTreeSet};

use lustrum_model::{Price, TokenRates};
use serde_json::{Map, Value, value::RawValue};

use crate::Ratio;

const PROVIDER: &str = "anthropic";
const MULTIPLIERS: &str = "provider_specific_entry";
const WEB_SEARCH: &str = "search_context_cost_per_query";
const RATES: [(&str, &str); 5] = [
    ("input_cost_per_token", INPUT),
    ("output_cost_per_token", OUTPUT),
    ("cache_read_input_token_cost", CACHE_READ),
    ("cache_creation_input_token_cost_above_1hr", CACHE_WRITE_1H),
    ("cache_creation_input_token_cost", CACHE_WRITE_5M),
];
const INPUT: &str = "input";
const OUTPUT: &str = "output";
const CACHE_READ: &str = "cache_read";
const CACHE_WRITE_5M: &str = "cache_write_5m";
const CACHE_WRITE_1H: &str = "cache_write_1h";
/// Kinds of request that Claude Code never makes.
const OTHER_REQUESTS: [&str; 3] = ["_batches", "_flex", "_priority"];

/// Everything that sets the price of a Claude model called through Anthropic's own API. Rates are in dollars per
/// million tokens. A field that isn't recognised keeps its own name and value, so that it is still noticed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry(pub BTreeMap<String, f64>);

/// By model name.
pub type List = BTreeMap<String, Entry>;

/// `None` if the text isn't a price list. A few versions are broken.
pub fn read(text: &[u8]) -> Option<List> {
    let list: BTreeMap<String, &RawValue> = serde_json::from_slice(text).ok()?;
    let mut entries = List::new();
    for (name, value) in list.into_iter().filter(|(name, _)| name.contains("claude")) {
        let value: Value = serde_json::from_str(value.get()).ok()?;
        let Some(fields) = value.as_object() else {
            continue;
        };
        if fields.get("litellm_provider").and_then(Value::as_str) == Some(PROVIDER) {
            entries.insert(name, Entry::new(fields));
        }
    }
    Some(entries)
}

impl Entry {
    fn new(fields: &Map<String, Value>) -> Self {
        let mut prices = BTreeMap::new();
        for (field, value) in fields {
            if OTHER_REQUESTS.iter().any(|other| field.contains(other)) {
                continue;
            }
            match value {
                Value::Object(multipliers) if field == MULTIPLIERS => {
                    prices.extend(numbers(multipliers).map(|(value, times)| (format!("{value} multiplier"), times)));
                }
                Value::Object(sizes) if field == WEB_SEARCH => {
                    let sizes: Vec<_> = numbers(sizes).collect();
                    match sizes.as_slice() {
                        [(_, first), others @ ..] if others.iter().all(|(_, price)| price == first) => {
                            prices.insert("web_search".to_owned(), *first);
                        }
                        _ => prices.extend(sizes.into_iter().map(|(size, price)| (size.clone(), price))),
                    }
                }
                _ if field.contains("cost") => {
                    if let Some(price) = value.as_f64() {
                        let (name, price) = rate(field, price).unwrap_or_else(|| (field.clone(), price));
                        prices.insert(name, price);
                    }
                }
                _ => {}
            }
        }
        Self(prices)
    }

    /// The rates that don't follow from the input rate as usual.
    pub fn unusual(&self) -> Vec<String> {
        let contexts: BTreeSet<_> = self.0.keys().filter_map(|name| name.strip_prefix(INPUT)).collect();
        contexts
            .into_iter()
            .filter_map(|context| Some((context, self.token_rates(context)?)))
            .flat_map(|(context, rates)| {
                let broken = Ratio::broken_by(&rates).into_iter();
                broken.map(move |ratio| format!("{}{context}", ratio.name()))
            })
            .collect()
    }

    fn token_rates(&self, context: &str) -> Option<TokenRates> {
        let nanodollars = |name: &str| {
            let dollars = self.0.get(&format!("{name}{context}"))?;
            Some((dollars * 1e9).round() as u64)
        };
        Some(TokenRates {
            input: nanodollars(INPUT)?,
            output: nanodollars(OUTPUT)?,
            cache_read: nanodollars(CACHE_READ),
            cache_write_5m: nanodollars(CACHE_WRITE_5M),
            cache_write_1h: nanodollars(CACHE_WRITE_1H),
        })
    }
}

impl From<&Price> for Entry {
    fn from(price: &Price) -> Self {
        let mut prices = BTreeMap::new();
        let mut add = |rates: &TokenRates, context: &str| {
            let rates = [
                (INPUT, Some(rates.input)),
                (OUTPUT, Some(rates.output)),
                (CACHE_READ, rates.cache_read),
                (CACHE_WRITE_5M, rates.cache_write_5m),
                (CACHE_WRITE_1H, rates.cache_write_1h),
            ];
            for (name, rate) in rates {
                prices.extend(rate.map(|rate| (format!("{name}{context}"), rate as f64 / 1e9)));
            }
        };
        add(&price.rates, "");
        if let Some(long) = &price.long_context {
            add(&long.rates, &format!(" over {}k", long.threshold_tokens as f64 / 1e3));
        }
        let web_search = price.web_search_nanodollars;
        prices.extend(web_search.map(|price| ("web_search".to_owned(), price as f64 / 1e9)));
        for (value, &millionths) in price
            .speed_multipliers
            .iter()
            .chain(&price.inference_region_multipliers)
        {
            prices.insert(format!("{value} multiplier"), millionths as f64 / 1e6);
        }
        Self(prices)
    }
}

fn numbers(fields: &Map<String, Value>) -> impl Iterator<Item = (&String, f64)> {
    fields
        .iter()
        .filter_map(|(field, value)| Some((field, value.as_f64()?)))
}

fn rate(field: &str, dollars_per_token: f64) -> Option<(String, f64)> {
    let (name, rest) = RATES
        .iter()
        .find_map(|(theirs, ours)| Some((ours, field.strip_prefix(theirs)?)))?;
    let context = match rest {
        "" => String::new(),
        _ => format!(" over {}", rest.strip_prefix("_above_")?.strip_suffix("_tokens")?),
    };
    let nanodollars = (dollars_per_token * 1e15).round();
    Some((format!("{name}{context}"), nanodollars / 1e9))
}
