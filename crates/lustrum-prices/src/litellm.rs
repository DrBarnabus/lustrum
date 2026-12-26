use std::collections::{BTreeMap, BTreeSet};

use lustrum_model::{LongContext, Price, Timestamp, TokenRates};
use serde::Deserialize;
use serde_json::{Map, Value, value::RawValue};

use crate::{FAST, Ratio, US};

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
/// Comes before the threshold in the name of a long context rate.
const OVER: &str = " over ";
/// Kinds of request that Claude Code never makes.
const OTHER_REQUESTS: [&str; 3] = ["_batches", "_flex", "_priority"];

/// Everything that sets the price of a Claude model called through Anthropic's own API. Rates are in dollars per
/// million tokens. A field that isn't recognised keeps its own name and value, so that it is still noticed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry(pub BTreeMap<String, f64>);

/// By model name. `None` for an entry that can't be read.
pub type List = BTreeMap<String, Option<Entry>>;

#[derive(Deserialize)]
struct Owner {
    litellm_provider: String,
}

/// `None` if the text isn't a price list. A few versions are broken.
pub fn read(text: &[u8]) -> Option<List> {
    let list: BTreeMap<String, &RawValue> = serde_json::from_slice(text).ok()?;
    let own = list.into_iter().filter(|(name, entry)| {
        let owner = || serde_json::from_str::<Owner>(entry.get());
        name.contains("claude") && owner().is_ok_and(|owner| owner.litellm_provider == PROVIDER)
    });
    let read = |entry: &RawValue| Some(Entry::new(&serde_json::from_str(entry.get()).ok()?));
    Some(own.map(|(name, entry)| (name, read(entry))).collect())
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

    /// A rate of zero counts as missing. `None` without a normal input and output rate, or if the long context rates
    /// are incomplete or have several thresholds.
    pub fn price(&self, model: &str, starts_at: Timestamp) -> Option<Price> {
        let thresholds: BTreeSet<_> = self
            .0
            .keys()
            .filter_map(|name| Some(name.split_once(OVER)?.1))
            .collect();
        let long_context = match thresholds.first() {
            None => None,
            Some(_) if thresholds.len() > 1 => return None,
            Some(threshold) => Some(LongContext {
                threshold_tokens: threshold_tokens(threshold)?,
                rates: self.known_rates(&format!("{OVER}{threshold}"))?,
            }),
        };
        let nanodollars = |name: &str| Some(nanodollars(*self.0.get(name)?)).filter(|&price| price > 0);
        let multiplier = |value: &str| {
            let times = self.0.get(&format!("{value} multiplier"))?;
            Some((value.to_owned(), (times * 1e6).round() as u64)).filter(|&(_, millionths)| millionths > 0)
        };
        Some(Price {
            model: model.to_owned(),
            starts_at,
            rates: self.known_rates("")?,
            long_context,
            web_search_nanodollars: nanodollars("web_search"),
            speed_multipliers: multiplier(FAST).into_iter().collect(),
            inference_region_multipliers: multiplier(US).into_iter().collect(),
        })
    }

    fn known_rates(&self, context: &str) -> Option<TokenRates> {
        let rates = self.token_rates(context)?;
        let is_known = |rate: &u64| *rate > 0;
        (is_known(&rates.input) && is_known(&rates.output)).then(|| TokenRates {
            cache_read: rates.cache_read.filter(is_known),
            cache_write_5m: rates.cache_write_5m.filter(is_known),
            cache_write_1h: rates.cache_write_1h.filter(is_known),
            ..rates
        })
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
        let nanodollars = |name: &str| Some(nanodollars(*self.0.get(&format!("{name}{context}"))?));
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
            add(&long.rates, &format!("{OVER}{}k", long.threshold_tokens as f64 / 1e3));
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

fn threshold_tokens(text: &str) -> Option<u64> {
    let thousands: u64 = text.strip_suffix('k')?.parse().ok()?;
    thousands.checked_mul(1_000).filter(|&tokens| tokens > 0)
}

fn nanodollars(dollars: f64) -> u64 {
    (dollars * 1e9).round() as u64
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
        _ => format!("{OVER}{}", rest.strip_prefix("_above_")?.strip_suffix("_tokens")?),
    };
    let nanodollars = (dollars_per_token * 1e15).round();
    Some((format!("{name}{context}"), nanodollars / 1e9))
}
