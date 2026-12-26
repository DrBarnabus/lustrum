use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
};

use lustrum_model::{LongContext, Price, Timestamp, TokenRates};

use crate::{FAST, PriceFile, US, costs_the_same, litellm};

const DAY_MILLISECONDS: i64 = 24 * 60 * 60 * 1_000;
/// At least one in this many bundled models must have a usable price. LiteLLM drops retired ones.
const BUNDLED_PER_LISTED: usize = 4;
const LONGEST_NAME: usize = 100;
/// A list with more names of Claude models can't be right.
const MOST_MODELS: usize = 1_000;
const LARGEST_CHANGE: u64 = 10;
const LARGEST_DIFFERENCE_BETWEEN_MODELS: u64 = 100;
const MULTIPLIER_MILLIONTHS: RangeInclusive<u64> = 1_000_000..=10_000_000;

const KINDS_OF_RATE: [fn(&TokenRates) -> Option<u64>; 5] = [
    |rates| Some(rates.input),
    |rates| Some(rates.output),
    |rates| rates.cache_read,
    |rates| rates.cache_write_5m,
    |rates| rates.cache_write_1h,
];

/// Says only in general what is wrong with a list, and never quotes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ListError {
    #[error("what was downloaded isn't a price list")]
    NotAList,
    #[error("the price list lacks a usable price for most Claude models")]
    TooFewModels,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// Every downloaded price to keep, new or not.
    pub prices: Vec<Price>,
    /// The models that kept what they had, because the price listed for them can't be read or can't be right.
    pub skipped: Vec<String>,
}

struct UnusablePrice;

impl PriceFile {
    /// Leaves out those of bundled models up to the day of the comparison, because a person has judged them.
    pub fn without_judged(&self, mut downloaded: Vec<Price>) -> Vec<Price> {
        let bundled = self.model_names();
        downloaded.retain(|price| price.starts_at > self.compared_at || !bundled.contains(price.model.as_str()));
        downloaded
    }

    /// Takes the downloaded prices stored so far and what LiteLLM lists now.
    pub fn update_downloaded(&self, stored: Vec<Price>, list: &[u8], now: Timestamp) -> Result<Update, ListError> {
        let list = litellm::read(list).ok_or(ListError::NotAList)?;
        if list.keys().filter(|name| is_model_name(name)).count() > MOST_MODELS {
            return Err(ListError::NotAList);
        }
        let today = (now - now.rem_euclid(DAY_MILLISECONDS)).max(self.compared_at + DAY_MILLISECONDS);
        let bundled = self.model_names();
        let mut usable_bundled = 0;
        let mut prices = self.without_judged(stored);
        let mut skipped = Vec::new();
        for (name, entry) in list.iter().filter(|(name, _)| is_model_name(name)) {
            let Some(entry) = entry else {
                skipped.push(name.clone());
                continue;
            };
            let listed = entry.price(name, today);
            let has_price = bundled.contains(name.as_str()) || prices.iter().any(|price| price.model == *name);
            if listed.is_none() && !has_price {
                continue;
            }
            let is_negative = entry.0.values().any(|&price| price < 0.0);
            let new = listed
                .filter(|_| !is_negative)
                .ok_or(UnusablePrice)
                .and_then(|listed| self.new_price(&listed, &prices));
            let Ok(new) = new else {
                skipped.push(name.clone());
                continue;
            };
            usable_bundled += usize::from(bundled.contains(name.as_str()));
            prices.retain(|price| price.model != *name || price.starts_at < today);
            prices.extend(new);
        }
        if usable_bundled * BUNDLED_PER_LISTED < bundled.len() {
            return Err(ListError::TooFewModels);
        }
        Ok(Update { prices, skipped })
    }

    fn model_names(&self) -> BTreeSet<&str> {
        self.prices.iter().map(|price| price.model.as_str()).collect()
    }

    fn new_price(&self, listed: &Price, downloaded: &[Price]) -> Result<Option<Price>, UnusablePrice> {
        let today = listed.starts_at;
        let of_model = |price: &&Price| price.model == listed.model;
        let bundled = || self.prices.iter().filter(of_model);
        let downloaded = || downloaded.iter().filter(of_model);
        let earlier = || downloaded().filter(|price| price.starts_at < today);
        let from_today = downloaded().find(|price| price.starts_at == today);

        // A bundled price wins over a downloaded one with the same start, so one stored today would never apply.
        if bundled().any(|price| price.starts_at == today) {
            return Ok(None);
        }
        let unlike = self.unlike_litellm.get(&listed.model).map(|unlike| &unlike.price);
        let compared = unlike.or_else(|| latest(bundled()));
        let in_use_before = in_force(earlier().chain(bundled()), today);
        let bundled_today = in_force(bundled(), today);
        let price = Known {
            compared,
            bundled: bundled_today,
            in_use: from_today.or(in_use_before),
        }
        .settle(listed);
        let is_unchanged_since = |last: &Price| {
            let then = Known {
                compared,
                bundled: in_force(bundled(), last.starts_at),
                in_use: from_today.or(Some(last)),
            };
            costs_the_same(&then.settle(listed), last)
        };
        let is_same = |known: &Price| costs_the_same(known, &price);
        if in_use_before.is_some_and(is_same) || latest(earlier()).is_some_and(is_unchanged_since) {
            Ok(None)
        } else if bundled().any(|price| price.starts_at > today && is_same(price)) {
            Ok(from_today.cloned())
        } else if bundled_today.is_some_and(is_same) || self.is_possible(&price, in_use_before) {
            Ok(Some(price))
        } else {
            Err(UnusablePrice)
        }
    }

    fn is_possible(&self, price: &Price, in_use: Option<&Price>) -> bool {
        let (known, times): (Vec<_>, _) = match in_use {
            Some(in_use) => (vec![in_use], LARGEST_CHANGE),
            None => (self.prices.iter().collect(), LARGEST_DIFFERENCE_BETWEEN_MODELS),
        };
        let mut known_long: Vec<_> = known.iter().filter_map(|price| price.long_context).collect();
        let normal_rates: Vec<_> = known.iter().map(|price| price.rates).collect();
        let long_rates = match known_long.as_slice() {
            [] => normal_rates.clone(),
            known_long => known_long.iter().map(|long| long.rates).collect(),
        };
        if known_long.is_empty() {
            known_long.extend(self.prices.iter().filter_map(|price| price.long_context));
        }
        let thresholds = known_long.iter().map(|long| long.threshold_tokens);
        let is_long_context_possible = price.long_context.is_none_or(|long| {
            are_possible(&long.rates, &long_rates, times) && is_near(Some(long.threshold_tokens), thresholds, times)
        });
        let known_web_searches = known.iter().filter_map(|price| price.web_search_nanodollars);
        let mut multipliers = price
            .speed_multipliers
            .values()
            .chain(price.inference_region_multipliers.values());
        are_possible(&price.rates, &normal_rates, times)
            && is_long_context_possible
            && is_near(price.web_search_nanodollars, known_web_searches, times)
            && multipliers.all(|times| MULTIPLIER_MILLIONTHS.contains(times))
    }
}

fn are_possible(rates: &TokenRates, known: &[TokenRates], times: u64) -> bool {
    rates.cache_read.is_none_or(|cache_read| cache_read <= rates.input)
        && rates.input <= rates.output
        && KINDS_OF_RATE
            .iter()
            .all(|kind| is_near(kind(rates), known.iter().filter_map(kind), times))
}

fn is_near(value: Option<u64>, known: impl Iterator<Item = u64>, times: u64) -> bool {
    let Some(value) = value.map(u128::from) else {
        return true;
    };
    let times = u128::from(times);
    let mut known = known.map(u128::from).peekable();
    known.peek().is_none() || known.any(|known| value < known * times && known < value * times)
}

struct Known<'a> {
    /// What LiteLLM listed when the bundled prices were compared with it.
    compared: Option<&'a Price>,
    /// What applies today without any download.
    bundled: Option<&'a Price>,
    in_use: Option<&'a Price>,
}

impl Known<'_> {
    fn settle(&self, listed: &Price) -> Price {
        let part = |part: fn(&Price) -> Option<u64>| {
            settle(
                part(listed),
                self.compared.and_then(part),
                self.bundled.and_then(part),
                self.in_use.and_then(part),
            )
        };
        let rates = |price: Option<&Price>| price.map(|price| price.rates);
        Price {
            model: listed.model.clone(),
            starts_at: listed.starts_at,
            rates: settle_rates(
                &listed.rates,
                rates(self.compared),
                rates(self.bundled),
                rates(self.in_use),
            ),
            long_context: self.settle_long_context(listed.long_context),
            web_search_nanodollars: part(|price| price.web_search_nanodollars),
            speed_multipliers: named(FAST, part(|price| price.speed_multipliers.get(FAST).copied())),
            inference_region_multipliers: named(US, part(|price| price.inference_region_multipliers.get(US).copied())),
        }
    }

    /// Unlike other parts, one that is left out isn't unknown: then the normal rates apply to every call. Where a
    /// person left out one that LiteLLM lists, it stays away for as long as any of its rates is listed.
    fn settle_long_context(&self, listed: Option<LongContext>) -> Option<LongContext> {
        let long = |price: Option<&Price>| price.and_then(|price| price.long_context);
        let (compared, bundled) = (long(self.compared), long(self.bundled));
        if listed == compared {
            return bundled;
        }
        let listed = listed?;
        let is_rejected = |rejected: LongContext| {
            let is_rejected = |kind: &fn(&TokenRates) -> Option<u64>| {
                kind(&listed.rates).is_some_and(|rate| kind(&rejected.rates) == Some(rate))
            };
            KINDS_OF_RATE.iter().any(is_rejected)
        };
        if bundled.is_none() && compared.is_some_and(is_rejected) {
            return None;
        }
        let threshold = |long: LongContext| long.threshold_tokens;
        let rates = |long: LongContext| long.rates;
        let in_use = self.in_use.map(|price| price.long_context.map_or(price.rates, rates));
        Some(LongContext {
            threshold_tokens: settle(
                Some(listed.threshold_tokens),
                compared.map(threshold),
                bundled.map(threshold),
                None,
            )
            .unwrap_or(listed.threshold_tokens),
            rates: settle_rates(&listed.rates, compared.map(rates), bundled.map(rates), in_use),
        })
    }
}

fn settle_rates(
    listed: &TokenRates,
    compared: Option<TokenRates>,
    bundled: Option<TokenRates>,
    in_use: Option<TokenRates>,
) -> TokenRates {
    let rate = |rate: fn(&TokenRates) -> Option<u64>| {
        settle(
            rate(listed),
            compared.as_ref().and_then(rate),
            bundled.as_ref().and_then(rate),
            in_use.as_ref().and_then(rate),
        )
    };
    TokenRates {
        input: rate(|rates| Some(rates.input)).unwrap_or(listed.input),
        output: rate(|rates| Some(rates.output)).unwrap_or(listed.output),
        cache_read: rate(|rates| rates.cache_read),
        cache_write_5m: rate(|rates| rates.cache_write_5m),
        cache_write_1h: rate(|rates| rates.cache_write_1h),
    }
}

/// What a person decided counts for as long as LiteLLM says what it did at the comparison, or as little.
fn settle(listed: Option<u64>, compared: Option<u64>, bundled: Option<u64>, in_use: Option<u64>) -> Option<u64> {
    if listed == compared {
        bundled.or(in_use)
    } else {
        listed.or(in_use)
    }
}

fn named(name: &str, times: Option<u64>) -> BTreeMap<String, u64> {
    times.map(|times| (name.to_owned(), times)).into_iter().collect()
}

fn latest<'a>(prices: impl Iterator<Item = &'a Price>) -> Option<&'a Price> {
    prices.max_by_key(|price| price.starts_at)
}

/// The last one to have started, or else the first. Of two with the same start, the later in the list.
fn in_force<'a>(prices: impl Iterator<Item = &'a Price> + Clone, at: Timestamp) -> Option<&'a Price> {
    latest(prices.clone().filter(|price| price.starts_at <= at)).or_else(|| prices.min_by_key(|price| price.starts_at))
}

/// Names of other forms belong to other providers, or to rates that Lustrum works out itself.
fn is_model_name(name: &str) -> bool {
    name.len() <= LONGEST_NAME
        && name.starts_with("claude-")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
}
