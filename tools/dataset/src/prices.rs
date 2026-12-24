use std::collections::BTreeMap;

use lustrum_model::{LongContext, ModelCall, Price, PriceOrigin, Timestamp, TokenRates};

use crate::DAY_MS;

const MILLION: u128 = 1_000_000;
const DOLLAR: u64 = 1_000_000_000;

/// Plausible rather than real, in thousandths of a dollar per million tokens of input.
const INPUT_MILLIDOLLARS: &[(&str, u64, u64)] = &[
    ("claude-opus-5-5", 6_000, 5_000),
    ("claude-opus-5-6", 5_000, 5_000),
    ("claude-fable-5-2", 12_000, 10_000),
    ("claude-sonnet-5-5", 3_000, 3_000),
    ("claude-sonnet-5-6", 3_000, 2_000),
    ("claude-haiku-5-5", 1_000, 800),
];
const LONG_CONTEXT_MODEL: &str = "claude-sonnet-5-6";

fn rates(input_millidollars: u64) -> TokenRates {
    let input = input_millidollars * (DOLLAR / 1_000);
    TokenRates {
        input,
        output: input * 5,
        cache_read: Some(input / 10),
        cache_write_5m: Some(input * 5 / 4),
        cache_write_1h: Some(input * 2),
    }
}

/// Each model has an early price and, from a year before the end, a later one.
pub fn prices(end: Timestamp) -> Vec<Price> {
    INPUT_MILLIDOLLARS
        .iter()
        .flat_map(|&(model, early, late)| {
            [(end - 1_100 * DAY_MS, early), (end - 365 * DAY_MS, late)].map(|(starts_at, input)| Price {
                model: model.to_owned(),
                starts_at,
                origin: PriceOrigin::Bundled,
                withdrawn: false,
                rates: rates(input),
                long_context: (model == LONG_CONTEXT_MODEL).then(|| LongContext {
                    threshold_tokens: 200_000,
                    rates: rates(input * 2),
                }),
                web_search_nanodollars: Some(DOLLAR / 100),
                speed_multipliers: BTreeMap::from([("fast".to_owned(), 6_000_000)]),
                inference_region_multipliers: BTreeMap::from([("us".to_owned(), 1_100_000)]),
            })
        })
        .collect()
}

/// What the store will compute for a call, or `None` if it will be unpriced.
pub fn cost(prices: &[Price], call: &ModelCall, at: Timestamp) -> Option<u64> {
    let of_model = || prices.iter().filter(|price| Some(&price.model) == call.model.as_ref());
    let price = of_model()
        .filter(|price| price.starts_at <= at)
        .max_by_key(|price| price.starts_at)
        .or_else(|| of_model().min_by_key(|price| price.starts_at))?;
    let tokens = &call.tokens;
    let context = tokens.input + tokens.cache_read + tokens.cache_write_5m + tokens.cache_write_1h;
    let rates = match &price.long_context {
        Some(long) if context > long.threshold_tokens => &long.rates,
        _ => &price.rates,
    };
    let charge = |count: u64, rate: Option<u64>| match count {
        0 => Some(0),
        _ => rate.map(|rate| u128::from(count) * u128::from(rate)),
    };
    let charged = charge(tokens.input, Some(rates.input))?
        + charge(tokens.output, Some(rates.output))?
        + charge(tokens.cache_read, rates.cache_read)?
        + charge(tokens.cache_write_5m, rates.cache_write_5m)?
        + charge(tokens.cache_write_1h, rates.cache_write_1h)?;
    let multiplier = |multipliers: &BTreeMap<String, u64>, value: &Option<String>| match value {
        None => Some(MILLION),
        Some(value) => multipliers.get(value).map(|&millionths| u128::from(millionths)),
    };
    let searches = charge(call.web_searches, price.web_search_nanodollars)?;
    let scale = MILLION * MILLION * MILLION;
    let total = charged
        * multiplier(&price.speed_multipliers, &call.speed)?
        * multiplier(&price.inference_region_multipliers, &call.inference_region)?
        + searches * scale;
    u64::try_from((total + scale / 2) / scale).ok()
}
