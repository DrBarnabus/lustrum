use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use lustrum_model::{LongContext, Price, PriceOrigin, TokenRates};
use lustrum_store::Store;
use serde_json::{Value, json};

use crate::{ListError, PriceFile, Update, file::read};

const FILE: &str = r#"
litellm_commit = "0123456789abcdef0123456789abcdef01234567"
compared = 2026-12-01
web_search = 0.01

[[model]]
names = ["claude-pear-1", "claude-pear-1-20260101"]
speeds = { fast = 2 }
regions = { us = 1.1 }

[[model.price]]
from = 2026-01-01
source = "https://example.com/pear"
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }

[[model]]
names = ["claude-plum-2"]

[model.unlike_litellm]
reason = "LiteLLM doesn't know the coming price."
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }

[[model.price]]
from = 2026-01-01
source = "https://example.com/plum"
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }

[[model.price]]
from = 2027-02-01
source = "https://example.com/dearer-plum"
rates = { input = 5, output = 25, cache_read = 0.5, cache_write_5m = 6.25, cache_write_1h = 10 }

[[model]]
names = ["claude-quince-3"]
speeds = { fast = 2 }

[model.unlike_litellm]
reason = "LiteLLM has no fast rate."
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }

[[model.price]]
from = 2026-01-01
source = "https://example.com/quince"
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }

[[model]]
names = ["claude-fig-4"]

[model.unlike_litellm]
reason = "LiteLLM lists the price of another fig."
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }

[[model.price]]
from = 2026-01-01
source = "https://example.com/fig"
rates = { input = 6, output = 30, cache_read = 0.6, cache_write_5m = 7.5, cache_write_1h = 12 }
long_context = { over = 200000, rates = { input = 12, output = 60, cache_read = 1.2, cache_write_5m = 15, cache_write_1h = 24 } }

[[model]]
names = ["claude-sloe-5"]

[[model.price]]
from = 2026-01-01
source = "https://example.com/sloe"
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }
long_context = { over = 200000, rates = { input = 6, output = 30, cache_read = 0.6, cache_write_5m = 7.5, cache_write_1h = 12 } }
"#;

const PEAR: &str = "claude-pear-1";
const PLUM: &str = "claude-plum-2";
const QUINCE: &str = "claude-quince-3";
const FIG: &str = "claude-fig-4";
const SLOE: &str = "claude-sloe-5";
const NEW: &str = "claude-medlar-6";

const NOTHING_NEW: Update = Update {
    prices: Vec::new(),
    skipped: Vec::new(),
};

fn at(time: &str) -> i64 {
    time.parse::<Timestamp>().unwrap().as_millisecond()
}

fn day(date: &str) -> i64 {
    at(&format!("{date}T00:00:00Z"))
}

fn usual_rates(input: f64) -> TokenRates {
    let nanodollars = |dollars: f64| (dollars * 1e9).round() as u64;
    TokenRates {
        input: nanodollars(input),
        output: nanodollars(input * 5.0),
        cache_read: Some(nanodollars(input / 10.0)),
        cache_write_5m: Some(nanodollars(input * 1.25)),
        cache_write_1h: Some(nanodollars(input * 2.0)),
    }
}

/// At so many dollars per million input tokens, with the other rates as usual.
fn price(model: &str, date: &str, input: f64) -> Price {
    Price {
        model: model.to_owned(),
        starts_at: day(date),
        rates: usual_rates(input),
        long_context: None,
        web_search_nanodollars: Some(10_000_000),
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

fn pear(date: &str, input: f64) -> Price {
    Price {
        speed_multipliers: [("fast".to_owned(), 2_000_000)].into(),
        inference_region_multipliers: [("us".to_owned(), 1_100_000)].into(),
        ..price(PEAR, date, input)
    }
}

/// As LiteLLM writes it, at the same price.
fn entry(price: &Price) -> Value {
    let mut entry = json!({
        "litellm_provider": "anthropic",
        "max_input_tokens": 1_000_000,
        "mode": "chat",
        "input_cost_per_token_batches": 7e-7,
        "search_context_cost_per_query": {},
        "source": "https://example.com/prices",
        "supports_vision": true,
    });
    let mut add = |rates: &TokenRates, context: &str| {
        for (field, rate) in [
            ("input_cost_per_token", Some(rates.input)),
            ("output_cost_per_token", Some(rates.output)),
            ("cache_read_input_token_cost", rates.cache_read),
            ("cache_creation_input_token_cost", rates.cache_write_5m),
            ("cache_creation_input_token_cost_above_1hr", rates.cache_write_1h),
        ] {
            if let Some(rate) = rate {
                entry[format!("{field}{context}")] = json!(rate as f64 / 1e15);
            }
        }
    };
    add(&price.rates, "");
    if let Some(long) = &price.long_context {
        add(
            &long.rates,
            &format!("_above_{}k_tokens", long.threshold_tokens / 1_000),
        );
    }
    if let Some(web_search) = price.web_search_nanodollars {
        for size in ["high", "low", "medium"] {
            entry["search_context_cost_per_query"][format!("search_context_size_{size}")] =
                json!(web_search as f64 / 1e9);
        }
    }
    let multipliers = price
        .speed_multipliers
        .iter()
        .chain(&price.inference_region_multipliers);
    for (value, &millionths) in multipliers {
        entry["provider_specific_entry"][value] = json!(millionths as f64 / 1e6);
    }
    entry
}

/// LiteLLM's list as it was when the file was compared with it.
fn compared_list(file: &PriceFile) -> BTreeMap<String, Value> {
    let mut latest = BTreeMap::new();
    for price in &file.prices {
        latest.insert(price.model.clone(), entry(price));
    }
    for (name, unlike) in &file.unlike_litellm {
        latest.insert(name.clone(), entry(&unlike.price));
    }
    latest
}

fn text(list: &BTreeMap<String, Value>) -> Vec<u8> {
    serde_json::to_vec(list).unwrap()
}

/// The same with these entries instead.
fn list(changes: &[(&str, Value)]) -> Vec<u8> {
    let mut list = compared_list(&read(FILE).unwrap());
    for (name, entry) in changes {
        list.insert((*name).to_owned(), entry.clone());
    }
    text(&list)
}

fn priced(prices: &[Price]) -> Vec<u8> {
    let changes: Vec<_> = prices
        .iter()
        .map(|price| (price.model.as_str(), entry(price)))
        .collect();
    list(&changes)
}

fn try_update(stored: &[Price], list: &[u8], now: &str) -> Result<Update, ListError> {
    read(FILE)
        .unwrap()
        .update_downloaded(stored.to_vec(), list, at(&format!("{now}T15:30:00Z")))
}

/// From a list where every price can be right.
fn update(stored: &[Price], list: &[u8], now: &str) -> Vec<Price> {
    let update = try_update(stored, list, now).unwrap();
    assert_eq!(update.skipped, [""; 0]);
    update.prices
}

#[test]
fn a_list_that_has_not_changed_since_the_comparison_gives_nothing_new() {
    for file in [read(FILE).unwrap(), PriceFile::bundled().unwrap()] {
        let list = text(&compared_list(&file));
        let days = [0, 1, 40, 70, 400].map(|days| file.compared_at + days * 86_400_000);
        for now in days {
            assert_eq!(file.update_downloaded(Vec::new(), &list, now), Ok(NOTHING_NEW), "{now}");
        }
    }
}

#[test]
fn a_new_price_starts_at_midnight_utc_on_the_day_it_was_first_downloaded() {
    let list = priced(&[pear("2026-12-10", 4.0)]);

    let first = update(&[], &list, "2026-12-10");

    assert_eq!(first, [pear("2026-12-10", 4.0)]);
    for later in ["2026-12-10", "2026-12-11", "2027-06-01"] {
        assert_eq!(update(&first, &list, later), first, "{later}");
    }
}

#[test]
fn every_kind_of_rate_can_change() {
    let mut rates: Vec<Price> = Vec::new();
    let mut change = |change: fn(&mut Price)| {
        let mut price = pear("2026-12-10", 3.0);
        change(&mut price);
        rates.push(price);
    };
    change(|price| price.rates.output += 1);
    change(|price| price.rates.cache_read = Some(200_000_000));
    change(|price| price.rates.cache_write_5m = Some(4_000_000_000));
    change(|price| price.rates.cache_write_1h = Some(7_000_000_000));
    change(|price| price.web_search_nanodollars = Some(20_000_000));
    change(|price| price.speed_multipliers = [("fast".to_owned(), 3_000_000)].into());
    change(|price| price.inference_region_multipliers = [("us".to_owned(), 1_200_000)].into());
    change(|price| {
        price.long_context = Some(LongContext {
            threshold_tokens: 100_000,
            rates: usual_rates(6.0),
        });
    });

    for price in rates {
        let list = priced(std::slice::from_ref(&price));
        assert_eq!(update(&[], &list, "2026-12-10"), [price]);
    }
}

#[test]
fn a_change_that_is_already_known_is_not_new_before_or_after_it_starts() {
    let listed_early = priced(&[price(PLUM, "2026-12-10", 5.0)]);
    let still_the_old_one = list(&[]);

    for (list, now) in [
        (&listed_early, "2026-12-10"),
        (&listed_early, "2027-02-01"),
        (&listed_early, "2027-02-02"),
        (&still_the_old_one, "2027-02-01"),
        (&still_the_old_one, "2027-02-02"),
    ] {
        assert_eq!(update(&[], list, now), [], "{now}");
    }
}

#[test]
fn a_known_change_replaces_an_older_download_that_is_still_listed() {
    let list = priced(&[price(PLUM, "2026-12-10", 4.0)]);
    let downloaded = [price(PLUM, "2026-12-10", 4.0)];

    for now in ["2027-01-31", "2027-02-01", "2027-02-02"] {
        assert_eq!(update(&downloaded, &list, now), downloaded, "{now}");
    }
}

#[test]
fn a_price_that_would_start_with_a_bundled_one_waits_a_day() {
    let list = priced(&[price(PLUM, "2027-02-01", 6.0)]);

    assert_eq!(update(&[], &list, "2027-02-01"), []);
    assert_eq!(update(&[], &list, "2027-02-02"), [price(PLUM, "2027-02-02", 6.0)]);
}

#[test]
fn a_deliberate_difference_stays_when_something_else_changes() {
    let mut fig = price(FIG, "2026-12-10", 3.0);
    fig.web_search_nanodollars = Some(20_000_000);
    let list = priced(&[price(QUINCE, "2026-12-10", 4.0), fig.clone()]);

    let updated = update(&[], &list, "2026-12-10");

    let bundled = read(FILE).unwrap().prices;
    let bundled_fig = bundled.iter().find(|price| price.model == FIG).unwrap();
    let expected_fig = Price {
        rates: bundled_fig.rates,
        long_context: bundled_fig.long_context,
        ..fig
    };
    let expected_quince = Price {
        speed_multipliers: [("fast".to_owned(), 2_000_000)].into(),
        ..price(QUINCE, "2026-12-10", 4.0)
    };
    assert_eq!(updated, [expected_fig, expected_quince]);
}

#[test]
fn a_price_that_is_meant_to_differ_changes_when_litellms_does() {
    let mut fig = price(FIG, "2026-12-10", 4.0);
    fig.long_context = Some(LongContext {
        threshold_tokens: 200_000,
        rates: usual_rates(8.0),
    });

    assert_eq!(update(&[], &priced(std::slice::from_ref(&fig)), "2026-12-10"), [fig]);
}

/// LiteLLM's list for the bundled prices, with one entry changed.
fn real_list(model: &str, change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut list = compared_list(&PriceFile::bundled().unwrap());
    change(list.get_mut(model).unwrap());
    text(&list)
}

/// After each of these lists in turn, a day apart. Gives the price that then applies.
fn after(model: &str, lists: &[Vec<u8>]) -> Price {
    let bundled = PriceFile::bundled().unwrap();
    let mut downloaded = Vec::new();
    for (days, list) in (1..).zip(lists) {
        let now = bundled.compared_at + days * 86_400_000;
        let update = bundled.update_downloaded(downloaded, list, now).unwrap();
        assert_eq!(update.skipped, [""; 0]);
        downloaded = update.prices;
    }
    let all = bundled.prices.iter().chain(&downloaded);
    let of_model = all.filter(|price| price.model == model);
    of_model.max_by_key(|price| price.starts_at).unwrap().clone()
}

#[test]
fn one_changed_rate_leaves_the_others_that_a_person_checked() {
    let model = "claude-mythos-preview";
    let list = real_list(model, |entry| entry["cache_read_input_token_cost"] = json!(5e-7));
    let expected = TokenRates {
        cache_read: Some(500_000_000),
        ..usual_rates(25.0)
    };
    assert_eq!(after(model, &[list]).rates, expected);

    let model = "claude-sonnet-4-5";
    let list = real_list(model, |entry| entry["cache_read_input_token_cost"] = json!(2e-7));
    let bundled = after(model, &[]);
    assert_eq!(bundled.long_context.unwrap().threshold_tokens, 200_000);
    let changed = after(model, &[list]);
    assert_eq!(changed.rates.cache_read, Some(200_000_000));
    assert_eq!(changed.long_context, bundled.long_context);
}

#[test]
fn a_multiplier_that_is_taken_back_brings_back_the_bundled_one() {
    let model = "claude-opus-5-6";
    let wrong = real_list(model, |entry| entry["provider_specific_entry"]["fast"] = json!(6));
    let right = real_list(model, |_| {});
    let fast = |lists: &[Vec<u8>]| after(model, lists).speed_multipliers["fast"];

    assert_eq!(fast(std::slice::from_ref(&wrong)), 6_000_000);
    assert_eq!(fast(&[wrong, right]), 2_000_000);
}

#[test]
fn a_rate_that_changed_and_is_then_left_out_stays_changed() {
    const CACHE_READ: &str = "cache_read_input_token_cost";
    let model = "claude-sonnet-5-6";
    let changed = real_list(model, |entry| entry[CACHE_READ] = json!(5e-8));
    let left_out = real_list(model, |entry| {
        entry.as_object_mut().unwrap().remove(CACHE_READ).unwrap();
    });

    let first = after(model, std::slice::from_ref(&changed));
    assert_eq!(first.rates.cache_read, Some(50_000_000));
    assert_eq!(after(model, &[changed, left_out]), first);
}

/// Everything about this model is bundled at another value than LiteLLM lists.
const ALL_DIFFERENT: &str = r#"
litellm_commit = "0123456789abcdef0123456789abcdef01234567"
compared = 2026-12-01
web_search = 0.01

[[model]]
names = ["claude-pear-1"]
speeds = { fast = 3 }
regions = { us = 1.2 }

[model.unlike_litellm]
reason = "LiteLLM is wrong."
speeds = { fast = 2 }
regions = { us = 1.1 }
web_search = 0.02
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }
long_context = { over = 300000, rates = { input = 6, output = 30, cache_read = 0.6, cache_write_5m = 7.5, cache_write_1h = 12 } }

[[model.price]]
from = 2026-01-01
source = "https://example.com/pear"
rates = { input = 4, output = 20, cache_read = 0.4, cache_write_5m = 5, cache_write_1h = 8 }
long_context = { over = 200000, rates = { input = 8, output = 40, cache_read = 0.8, cache_write_5m = 10, cache_write_1h = 16 } }
"#;

fn long(price: &mut Price) -> &mut LongContext {
    price.long_context.as_mut().unwrap()
}

#[test]
fn every_part_of_a_price_is_settled_by_itself() {
    type Set = fn(&mut Price, Option<u64>);
    let required: [(Set, u64); 5] = [
        (|price, value| price.rates.input = value.unwrap(), 3_500_000_000),
        (|price, value| price.rates.output = value.unwrap(), 18_000_000_000),
        (|price, value| long(price).threshold_tokens = value.unwrap(), 250_000),
        (|price, value| long(price).rates.input = value.unwrap(), 7_000_000_000),
        (|price, value| long(price).rates.output = value.unwrap(), 35_000_000_000),
    ];
    let optional: [(Set, u64); 9] = [
        (|price, value| price.rates.cache_read = value, 350_000_000),
        (|price, value| price.rates.cache_write_5m = value, 4_500_000_000),
        (|price, value| price.rates.cache_write_1h = value, 7_000_000_000),
        (|price, value| long(price).rates.cache_read = value, 700_000_000),
        (|price, value| long(price).rates.cache_write_5m = value, 9_000_000_000),
        (|price, value| long(price).rates.cache_write_1h = value, 14_000_000_000),
        (|price, value| price.web_search_nanodollars = value, 30_000_000),
        (
            |price, value| {
                price.speed_multipliers = value.map(|value| ("fast".to_owned(), value)).into_iter().collect()
            },
            4_000_000,
        ),
        (
            |price, value| {
                price.inference_region_multipliers = value.map(|value| ("us".to_owned(), value)).into_iter().collect();
            },
            1_300_000,
        ),
    ];
    let file = read(ALL_DIFFERENT).unwrap();
    let (compared, bundled) = (&file.unlike_litellm[PEAR].price, &file.prices[0]);
    let update = |stored: &[Price], listed: &Price, date: &str| {
        let list = text(&[(PEAR.to_owned(), entry(listed))].into());
        let update = file.update_downloaded(stored.to_vec(), &list, day(date)).unwrap();
        assert_eq!(update.skipped, [""; 0]);
        update.prices
    };
    let starting = |date: &str, price: &Price| Price {
        starts_at: day(date),
        ..price.clone()
    };
    assert_eq!(update(&[], compared, "2026-12-10"), []);

    let parts = required.iter().map(|part| (part, false));
    let parts = parts.chain(optional.iter().map(|part| (part, true)));
    for (index, (&(set, value), can_be_left_out)) in parts.enumerate() {
        let with = |price: &Price, value| {
            let mut price = price.clone();
            set(&mut price, value);
            price
        };
        let changed = starting("2026-12-10", &with(bundled, Some(value)));
        let first = update(&[], &with(compared, Some(value)), "2026-12-10");
        assert_eq!(first, std::slice::from_ref(&changed), "{index}");

        let taken_back = starting("2026-12-12", bundled);
        let second = update(&first, compared, "2026-12-12");
        assert_eq!(second, [changed.clone(), taken_back], "{index}");

        if can_be_left_out {
            let left_out = with(compared, None);
            assert_eq!(update(&[], &left_out, "2026-12-10"), [], "{index}");
            assert_eq!(update(&first, &left_out, "2026-12-12"), first, "{index}");
        }
    }

    let without_long = Price {
        long_context: None,
        ..compared.clone()
    };
    let expected = Price {
        long_context: None,
        ..starting("2026-12-10", bundled)
    };
    assert_eq!(update(&[], &without_long, "2026-12-10"), [expected]);
}

#[test]
fn a_long_context_that_a_person_rejected_stays_away_while_any_of_its_rates_is_listed() {
    let (before, bundled) = ALL_DIFFERENT.split_once("[[model.price]]").unwrap();
    let bundled: Vec<_> = bundled.lines().filter(|line| !line.starts_with("long")).collect();
    let file = read(&format!("{before}[[model.price]]{}", bundled.join("\n"))).unwrap();
    let compared = &file.unlike_litellm[PEAR].price;
    assert_eq!(file.prices[0].long_context, None);
    let long_context_with = |change: &dyn Fn(&mut LongContext)| {
        let mut listed = compared.clone();
        change(long(&mut listed));
        listed.web_search_nanodollars = Some(30_000_000);
        let list = text(&[(PEAR.to_owned(), entry(&listed))].into());
        let update = file.update_downloaded(Vec::new(), &list, day("2026-12-10")).unwrap();
        assert_eq!(update.skipped, [""; 0]);
        update.prices[0].long_context
    };

    let still_rejected: [&dyn Fn(&mut LongContext); 9] = [
        &|_| {},
        &|long| long.threshold_tokens = 250_000,
        &|long| long.rates.input = 7_000_000_000,
        &|long| long.rates.output = 35_000_000_000,
        &|long| long.rates.cache_read = Some(700_000_000),
        &|long| long.rates.cache_read = None,
        &|long| long.rates.cache_write_5m = None,
        &|long| long.rates.cache_write_1h = None,
        &|long| {
            long.rates = TokenRates {
                output: 30_000_000_000,
                ..usual_rates(7.0)
            };
        },
    ];
    for (index, change) in still_rejected.into_iter().enumerate() {
        assert_eq!(long_context_with(change), None, "{index}");
    }
    let changed = LongContext {
        threshold_tokens: 300_000,
        rates: usual_rates(7.0),
    };
    assert_eq!(long_context_with(&|long| *long = changed), Some(changed));
    let without_1h = TokenRates {
        cache_write_1h: None,
        ..changed.rates
    };
    let as_today = TokenRates {
        cache_write_1h: file.prices[0].rates.cache_write_1h,
        ..changed.rates
    };
    assert_eq!(
        long_context_with(&|long| long.rates = without_1h).unwrap().rates,
        as_today
    );
}

#[test]
fn long_context_rates_that_are_taken_back_no_longer_apply() {
    let mut wrong = pear("2026-12-10", 3.0);
    wrong.long_context = Some(LongContext {
        threshold_tokens: 200_000,
        rates: usual_rates(6.0),
    });

    let first = update(&[], &priced(std::slice::from_ref(&wrong)), "2026-12-10");
    let second = update(&first, &list(&[]), "2026-12-12");

    assert_eq!(second, [wrong, pear("2026-12-12", 3.0)]);
}

#[test]
fn a_known_change_replaces_an_older_download_of_one_rate_that_is_still_listed() {
    let mut dear = price(PLUM, "2026-12-10", 3.0);
    dear.rates.cache_read = Some(400_000_000);
    let list = priced(std::slice::from_ref(&dear));

    for now in ["2027-01-31", "2027-02-01", "2027-02-02"] {
        assert_eq!(update(std::slice::from_ref(&dear), &list, now), [dear.clone()], "{now}");
    }
}

#[test]
fn a_change_that_is_taken_back_brings_back_the_bundled_price() {
    let (dear, back) = (priced(&[price(QUINCE, "2026-12-10", 4.0)]), list(&[]));
    let quince = |date, input| Price {
        speed_multipliers: [("fast".to_owned(), 2_000_000)].into(),
        ..price(QUINCE, date, input)
    };

    let first = update(&[], &dear, "2026-12-10");
    let second = update(&first, &back, "2026-12-12");
    let third = update(&second, &dear, "2026-12-14");

    let expected = [
        quince("2026-12-10", 4.0),
        quince("2026-12-12", 3.0),
        quince("2026-12-14", 4.0),
    ];
    assert_eq!(second, expected[..2]);
    assert_eq!(third, expected);
    assert_eq!(update(&third, &dear, "2026-12-15"), expected);
}

#[test]
fn the_bundled_price_comes_back_however_far_away_it_is() {
    let first = update(&[], &priced(&[pear("2026-12-10", 29.0)]), "2026-12-10");
    let second = update(&first, &priced(&[pear("2026-12-11", 280.0)]), "2026-12-11");
    let third = update(&second, &list(&[]), "2026-12-12");

    let expected = [
        pear("2026-12-10", 29.0),
        pear("2026-12-11", 280.0),
        pear("2026-12-12", 3.0),
    ];
    assert_eq!(third, expected);
}

#[test]
fn of_several_changes_on_one_day_the_last_counts() {
    let first = update(&[], &priced(&[pear("2026-12-10", 4.0)]), "2026-12-10");
    let second = update(&first, &priced(&[pear("2026-12-10", 5.0)]), "2026-12-10");
    assert_eq!(second, [pear("2026-12-10", 5.0)]);

    assert_eq!(update(&second, &list(&[]), "2026-12-10"), []);

    let older = [pear("2026-12-05", 4.0)];
    let changed = update(&older, &priced(&[pear("2026-12-10", 5.0)]), "2026-12-10");
    assert_eq!(changed.len(), 2);
    assert_eq!(update(&changed, &priced(&older), "2026-12-10"), older);
}

#[test]
fn a_rate_that_was_listed_earlier_on_the_same_day_is_not_forgotten() {
    let without_cache_reads = |price: &Price| {
        let mut entry = entry(price);
        entry.as_object_mut().unwrap().remove("cache_read_input_token_cost");
        list(&[(&price.model, entry)])
    };
    let mut cheap_reads = pear("2026-12-10", 4.0);
    cheap_reads.rates.cache_read = Some(200_000_000);
    let older = [pear("2026-12-05", 4.0)];

    for (stored, listed) in [
        (&[][..], price(NEW, "2026-12-10", 4.0)),
        (&[], cheap_reads.clone()),
        (&older, cheap_reads),
    ] {
        let expected = [stored, std::slice::from_ref(&listed)].concat();
        let morning = update(stored, &priced(std::slice::from_ref(&listed)), "2026-12-10");
        assert_eq!(morning, expected);
        assert_eq!(update(&morning, &without_cache_reads(&listed), "2026-12-10"), expected);
    }
}

#[test]
fn a_known_change_that_is_listed_early_keeps_a_download_of_the_same_day() {
    let morning = [price(PLUM, "2026-12-05", 4.0), price(PLUM, "2026-12-10", 4.5)];
    let listed_early = priced(&[price(PLUM, "2026-12-10", 5.0)]);

    assert_eq!(update(&morning, &listed_early, "2026-12-10"), morning);
}

#[test]
fn prices_up_to_the_day_of_the_comparison_are_dropped() {
    let file = read(FILE).unwrap();
    let old = [pear("2026-12-01", 4.0), price(SLOE, "2026-11-02", 4.0)];
    let newer = [pear("2026-12-02", 5.0), pear("2026-12-05", 6.0)];
    let stored = [&old[..], &newer].concat();

    assert_eq!(file.without_judged(stored.clone()), newer);
    let list = priced(&newer[1..]);
    assert_eq!(update(&stored, &list, "2026-12-10"), newer);
}

#[test]
fn a_model_that_is_not_bundled_keeps_its_price_however_old_that_is() {
    let file = read(FILE).unwrap();
    let old = [price(NEW, "2026-01-02", 4.0), price(NEW, "2026-11-02", 5.0)];

    assert_eq!(file.without_judged(old.to_vec()), old);
    assert_eq!(update(&old, &list(&[]), "2026-12-10"), old);
    assert_eq!(update(&old, &priced(&old[1..]), "2026-12-10"), old);
    let changed = price(NEW, "2026-12-10", 6.0);
    assert_eq!(
        update(&old, &priced(std::slice::from_ref(&changed)), "2026-12-10"),
        [&old[..], &[changed]].concat()
    );
}

#[test]
fn a_model_that_is_no_longer_listed_keeps_its_price() {
    let stored = [price(NEW, "2026-12-05", 4.0), pear("2026-12-05", 4.0)];
    let mut without = compared_list(&read(FILE).unwrap());
    without.remove(PEAR);

    assert_eq!(update(&stored, &text(&without), "2026-12-10"), stored);
}

#[test]
fn a_rate_that_is_left_out_stays_as_it_is() {
    const FIELDS: [&str; 5] = [
        "cache_read_input_token_cost",
        "cache_creation_input_token_cost",
        "cache_creation_input_token_cost_above_1hr",
        "search_context_cost_per_query",
        "provider_specific_entry",
    ];
    let mut unchanged = entry(&pear("2026-12-10", 3.0));
    let mut changed = entry(&pear("2026-12-10", 4.0));
    for entry in [&mut unchanged, &mut changed] {
        for field in FIELDS {
            entry.as_object_mut().unwrap().remove(field).unwrap();
        }
    }
    assert_eq!(update(&[], &list(&[(PEAR, unchanged)]), "2026-12-10"), []);

    let list = list(&[(PEAR, changed)]);
    let mut expected = pear("2026-12-10", 3.0);
    (expected.rates.input, expected.rates.output) = (4_000_000_000, 20_000_000_000);
    assert_eq!(update(&[], &list, "2026-12-10"), [expected]);
    let downloaded = [pear("2026-12-05", 4.0)];
    assert_eq!(update(&downloaded, &list, "2026-12-10"), downloaded);
}

#[test]
fn a_rate_of_zero_is_not_known_rather_than_free() {
    let mut partly = entry(&pear("2026-12-10", 3.0));
    for field in [
        "cache_read_input_token_cost",
        "cache_creation_input_token_cost",
        "cache_creation_input_token_cost_above_1hr",
    ] {
        partly[field] = json!(0.0);
    }
    for size in ["high", "low", "medium"] {
        partly["search_context_cost_per_query"][format!("search_context_size_{size}")] = json!(0.0);
    }
    partly["provider_specific_entry"]["fast"] = json!(0);
    let mut free = entry(&price(NEW, "2026-12-10", 3.0));
    free["input_cost_per_token"] = json!(0.0);

    let list = list(&[(PEAR, partly), (NEW, free)]);

    assert_eq!(update(&[], &list, "2026-12-10"), []);
}

#[test]
fn a_model_that_can_no_longer_be_priced_keeps_its_price_and_is_named() {
    let changed = entry(&pear("2026-12-10", 4.0));
    let without = |field: &str| {
        let mut entry = changed.clone();
        entry.as_object_mut().unwrap().remove(field).unwrap();
        entry
    };
    let with = |fields: &[&str]| {
        let mut entry = changed.clone();
        for field in fields {
            entry[*field] = json!(1e-5);
        }
        entry
    };
    let stored = [pear("2026-12-05", 5.0)];

    for entry in [
        without("input_cost_per_token"),
        without("output_cost_per_token"),
        with(&["input_cost_per_token_above_200k_tokens"]),
        with(&[
            "input_cost_per_token_above_200k_tokens",
            "output_cost_per_token_above_200k_tokens",
            "input_cost_per_token_above_500k_tokens",
            "output_cost_per_token_above_500k_tokens",
        ]),
        with(&[
            "input_cost_per_token_above_many_tokens",
            "output_cost_per_token_above_many_tokens",
        ]),
        with(&[
            "input_cost_per_token_above_0k_tokens",
            "output_cost_per_token_above_0k_tokens",
        ]),
    ] {
        let list = list(&[(PEAR, entry.clone()), (NEW, entry.clone())]);
        let updated = try_update(&stored, &list, "2026-12-10").unwrap();
        assert_eq!(updated.prices, stored, "{entry}");
        assert_eq!(updated.skipped, [PEAR], "{entry}");

        let downloaded = [price(NEW, "2026-12-05", 4.0)];
        let updated = try_update(&downloaded, &list, "2026-12-10").unwrap();
        assert_eq!(updated.prices, downloaded, "{entry}");
        assert_eq!(updated.skipped, [NEW, PEAR], "{entry}");
    }
}

#[test]
fn an_entry_that_cannot_be_read_skips_only_its_own_model() {
    let list = |name: &str, entry: &str| {
        let list = String::from_utf8(priced(&[pear("2026-12-10", 5.0), price(SLOE, "2026-12-10", 4.0)])).unwrap();
        format!("{},\"{name}\":{entry}}}", list.strip_suffix('}').unwrap()).into_bytes()
    };
    let nested = format!("{}{}", "[".repeat(200), "]".repeat(200));
    let stored = [pear("2026-12-05", 5.0)];
    let expected = [pear("2026-12-05", 5.0), price(SLOE, "2026-12-10", 4.0)];

    for value in ["1e400", &nested] {
        let entry = |provider: &str| {
            format!(r#"{{"input_cost_per_token":{value},"output_cost_per_token":2e-05,"litellm_provider":{provider}}}"#)
        };
        for (name, provider, skipped) in [
            (PEAR, r#""anthropic""#, &[PEAR][..]),
            (NEW, r#""anthropic""#, &[NEW]),
            ("claude-medlar-7", r#""bedrock""#, &[]),
            ("claude-medlar-7", "7", &[]),
            ("medlar-7", r#""anthropic""#, &[]),
        ] {
            let updated = try_update(&stored, &list(name, &entry(provider)), "2026-12-10").unwrap();
            assert_eq!(updated.skipped, skipped, "{name} {provider}");
            assert_eq!(updated.prices, expected, "{name} {provider}");
        }
    }
}

#[test]
fn a_long_context_rate_that_is_left_out_costs_what_it_does_today() {
    let long = |rates| {
        Some(LongContext {
            threshold_tokens: 200_000,
            rates,
        })
    };
    let without_1h = TokenRates {
        cache_write_1h: None,
        ..usual_rates(8.0)
    };
    let listed = |model| {
        let mut price = price(model, "2026-12-10", 3.0);
        price.long_context = long(without_1h);
        entry(&price)
    };

    let list = list(&[(SLOE, listed(SLOE)), (PLUM, listed(PLUM)), (NEW, listed(NEW))]);
    let updated = update(&[], &list, "2026-12-10");

    let one_hour_writes: BTreeMap<_, _> = updated
        .iter()
        .map(|price| (price.model.as_str(), price.long_context.unwrap().rates.cache_write_1h))
        .collect();
    let expected = [
        (SLOE, usual_rates(6.0).cache_write_1h),
        (PLUM, usual_rates(3.0).cache_write_1h),
        (NEW, None),
    ];
    assert_eq!(one_hour_writes, expected.into());
}

#[test]
fn long_context_rates_that_are_no_longer_listed_no_longer_apply() {
    let list = priced(&[price(SLOE, "2026-12-10", 3.0)]);

    assert_eq!(update(&[], &list, "2026-12-10"), [price(SLOE, "2026-12-10", 3.0)]);
}

#[test]
fn only_new_claude_models_of_anthropics_own_are_added() {
    let medlar = entry(&price(NEW, "2026-12-10", 4.0));
    let mut elsewhere = medlar.clone();
    elsewhere["litellm_provider"] = json!("bedrock");
    let mut unknown_rate = medlar.clone();
    unknown_rate
        .as_object_mut()
        .unwrap()
        .remove("cache_read_input_token_cost");

    let list = list(&[
        (NEW, medlar.clone()),
        ("claude-medlar-6.1", unknown_rate),
        ("claude-medlar-7", elsewhere.clone()),
        ("anthropic.claude-medlar-6-v1:0", elsewhere),
        ("fast/claude-medlar-6", medlar.clone()),
        ("claude-medlar-6[1m]", medlar.clone()),
        ("claude-medlar-6@20261210", medlar.clone()),
        (&format!("claude-{}", "medlar".repeat(20)), medlar.clone()),
        ("medlar-6", medlar),
    ]);

    let mut without_cache_reads = price("claude-medlar-6.1", "2026-12-10", 4.0);
    without_cache_reads.rates.cache_read = None;
    assert_eq!(
        update(&[], &list, "2026-12-10"),
        [price(NEW, "2026-12-10", 4.0), without_cache_reads]
    );
}

#[test]
fn each_name_of_a_model_has_the_price_listed_for_it() {
    let list = priced(&[pear("2026-12-10", 4.0)]);

    let names: BTreeSet<_> = update(&[], &list, "2026-12-10")
        .into_iter()
        .map(|price| price.model)
        .collect();

    assert_eq!(names, [PEAR.to_owned()].into());
}

#[test]
fn a_download_starts_on_the_day_after_the_comparison_at_the_earliest() {
    let list = priced(&[pear("2026-12-02", 4.0)]);

    for now in ["2020-01-01", "2026-11-30", "2026-12-01", "2026-12-02"] {
        let updated = update(&[], &list, now);
        assert_eq!(updated, [pear("2026-12-02", 4.0)], "{now}");
        assert_eq!(read(FILE).unwrap().without_judged(updated.clone()), updated);
        assert_eq!(update(&updated, &list, "2026-12-03"), updated, "{now}");
    }
}

#[test]
fn a_price_from_a_day_that_has_not_come_yet_is_judged_again() {
    let list = priced(&[pear("2026-12-10", 4.0)]);
    let stored = [pear("2030-01-01", 4.0)];

    assert_eq!(update(&stored, &list, "2026-12-10"), [pear("2026-12-10", 4.0)]);
}

#[test]
fn what_is_not_a_price_list_is_refused() {
    let whole = list(&[]);
    let cut_off = &whole[..whole.len() / 2];
    for text in [
        &b""[..],
        b"<!DOCTYPE html><title>Sign in</title>",
        b"404: Not Found",
        b"[]",
        b"\"claude-pear-1\"",
        cut_off,
    ] {
        assert_eq!(try_update(&[], text, "2026-12-10"), Err(ListError::NotAList));
    }
}

#[test]
fn a_list_with_an_absurd_number_of_models_is_refused() {
    let known = compared_list(&read(FILE).unwrap()).len();
    let of_length = |length| {
        let new = (known..length).map(|number| price(&format!("claude-medlar-{number}"), "2026-12-10", 3.0));
        priced(&new.collect::<Vec<_>>())
    };

    assert_eq!(update(&[], &of_length(1_000), "2026-12-10").len(), 1_000 - known);
    assert_eq!(
        try_update(&[], &of_length(1_001), "2026-12-10"),
        Err(ListError::NotAList)
    );
}

#[test]
fn a_list_without_most_of_its_models_is_refused() {
    let whole = compared_list(&read(FILE).unwrap());
    let first = |count| text(&whole.clone().into_iter().take(count).collect());
    let elsewhere = String::from_utf8(text(&whole)).unwrap().replace("anthropic", "pears");
    let renamed = String::from_utf8(text(&whole))
        .unwrap()
        .replace("_cost_per", "_price_per");
    for list in [
        b"{}".to_vec(),
        br#"{"message": "Not Found"}"#.to_vec(),
        first(1),
        elsewhere.into(),
        renamed.into(),
    ] {
        assert_eq!(try_update(&[], &list, "2026-12-10"), Err(ListError::TooFewModels));
    }
    assert_eq!(update(&[], &first(2), "2026-12-10"), []);
}

#[test]
fn a_price_that_cannot_be_right_skips_only_its_own_model() {
    let changed = |model: &str, field: &str, value: f64| {
        let mut entry = entry(&pear("2026-12-10", 3.0));
        entry[field] = json!(value);
        (model.to_owned(), entry)
    };
    let multiplied = |value: &str, times: f64| {
        let mut entry = entry(&pear("2026-12-10", 3.0));
        entry["provider_specific_entry"][value] = json!(times);
        (PEAR.to_owned(), entry)
    };
    let searches = |dollars: u64| {
        let mut price = pear("2026-12-10", 3.0);
        price.web_search_nanodollars = Some(dollars * 1_000_000_000);
        (PEAR.to_owned(), entry(&price))
    };
    let long = |input| {
        let mut price = pear("2026-12-10", 3.0);
        price.long_context = Some(LongContext {
            threshold_tokens: 200_000,
            rates: usual_rates(input),
        });
        (PEAR.to_owned(), entry(&price))
    };

    let mut tiny_threshold = long(6.0);
    for kind in ["input", "output"] {
        tiny_threshold.1[format!("{kind}_cost_per_token_above_1k_tokens")] =
            tiny_threshold.1[format!("{kind}_cost_per_token_above_200k_tokens")].take();
    }
    let stored = [pear("2026-12-05", 3.0), pear("2026-12-10", 3.1)];
    let sloe = price(SLOE, "2026-12-10", 3.5);
    for (what, (model, entry)) in [
        ("negative", changed(PEAR, "input_cost_per_token", -3e-6)),
        (
            "reads dearer than input",
            changed(NEW, "cache_read_input_token_cost", 3.1e-6),
        ),
        (
            "input dearer than output",
            changed(PEAR, "input_cost_per_token", 1.6e-5),
        ),
        ("ten times the output", changed(PEAR, "output_cost_per_token", 1.5e-4)),
        ("a tenth of a read", changed(PEAR, "cache_read_input_token_cost", 3e-8)),
        (
            "ten times a write",
            changed(PEAR, "cache_creation_input_token_cost", 3.75e-5),
        ),
        (
            "ten times a long write",
            changed(PEAR, "cache_creation_input_token_cost_above_1hr", 6e-5),
        ),
        (
            "a new model per million",
            (NEW.to_owned(), entry(&price(NEW, "2026-12-10", 3e6))),
        ),
        ("a huge rate", changed(NEW, "output_cost_per_token", 1e300)),
        ("ten times the long context", long(30.0)),
        ("a tiny threshold", tiny_threshold),
        ("a discount", multiplied("fast", 0.5)),
        ("eleven times", multiplied("us", 11.0)),
        ("a dollar a search", searches(1)),
    ] {
        let list = list(&[(&model, entry), (SLOE, self::entry(&sloe))]);
        let updated = try_update(&stored, &list, "2026-12-10").unwrap();
        assert_eq!(updated.skipped, [model.as_str()], "{what}");
        let kept: Vec<_> = updated.prices.iter().filter(|price| price.model == PEAR).collect();
        if model == PEAR {
            assert_eq!(kept, stored.iter().collect::<Vec<_>>(), "{what}");
        }
        assert!(updated.prices.contains(&sloe), "{what}");
        assert!(updated.prices.iter().all(|price| price.model != NEW), "{what}");
    }
}

#[test]
fn long_context_rates_are_compared_with_long_context_rates() {
    let model = "claude-haiku-5-5";
    let normal = after(model, &[]);
    let changed = |change: &dyn Fn(&mut Price)| {
        let mut price = normal.clone();
        change(&mut price);
        real_list(model, |listed| *listed = entry(&price))
    };
    let bundled = PriceFile::bundled().unwrap();
    let now = day("2026-12-27");

    for (what, list) in [
        ("ten times", changed(&|price| price.rates = usual_rates(1.0))),
        ("forty times", changed(&|price| price.rates = usual_rates(4.0))),
        (
            "a tenth of the long rates",
            changed(&|price| long(price).rates = usual_rates(0.05)),
        ),
        (
            "a hundredth of the threshold",
            changed(&|price| long(price).threshold_tokens = 1_000),
        ),
        (
            "ten times the threshold",
            changed(&|price| long(price).threshold_tokens = 1_000_000),
        ),
    ] {
        let update = bundled.update_downloaded(Vec::new(), &list, now).unwrap();
        assert_eq!(
            (update.prices, update.skipped),
            (Vec::new(), vec![model.to_owned()]),
            "{what}"
        );
    }
    for change in [
        &(|price: &mut Price| price.rates = usual_rates(0.9)) as &dyn Fn(&mut Price),
        &|price| long(price).rates = usual_rates(4.9),
        &|price| long(price).threshold_tokens = 11_000,
        &|price| long(price).threshold_tokens = 999_000,
    ] {
        let mut expected = normal.clone();
        change(&mut expected);
        assert_eq!(
            after(model, &[changed(change)]),
            Price {
                starts_at: day("2026-12-26"),
                ..expected
            }
        );
    }
}

#[test]
fn a_list_where_most_prices_cannot_be_right_is_refused() {
    let with_usable = |count| {
        let names = [PEAR, "claude-pear-1-20260101", PLUM, QUINCE, FIG, SLOE];
        let wrong: Vec<_> = names[count..]
            .iter()
            .map(|name| price(name, "2026-12-10", 3e6))
            .collect();
        try_update(&[], &priced(&wrong), "2026-12-10")
    };

    assert_eq!(with_usable(1), Err(ListError::TooFewModels));
    assert_eq!(with_usable(2).unwrap().skipped, [FIG, PLUM, QUINCE, SLOE]);

    let mut four_models = read(FILE).unwrap();
    four_models
        .prices
        .retain(|price| ![FIG, SLOE].contains(&price.model.as_str()));
    let only_pear = text(&[(PEAR.to_owned(), entry(&pear("2026-12-10", 3.0)))].into());
    let one_in_four = four_models.update_downloaded(Vec::new(), &only_pear, day("2026-12-10"));
    assert_eq!(one_in_four, Ok(NOTHING_NEW));
}

#[test]
fn a_large_change_can_be_right() {
    let mut dear = pear("2026-12-10", 29.0);
    dear.rates.cache_read = Some(2_900_000_000);
    dear.speed_multipliers.insert("fast".to_owned(), 10_000_000);
    dear.inference_region_multipliers.insert("us".to_owned(), 1_000_000);
    dear.web_search_nanodollars = Some(99_000_000);
    let cheap = price(SLOE, "2026-12-10", 0.31);
    let mut flat = price(NEW, "2026-12-10", 0.2);
    flat.rates.output = flat.rates.input;
    flat.rates.cache_read = Some(flat.rates.input);

    let updated = update(&[], &priced(&[dear.clone(), cheap.clone(), flat.clone()]), "2026-12-10");

    assert_eq!(updated, [flat, dear, cheap]);
}

#[test]
fn a_price_that_a_person_has_judged_is_never_impossible() {
    let (before, plum) = FILE.split_once("LiteLLM doesn't know the coming price.").unwrap();
    let odd_rates = r#"rates = { input = 300, output = 15, unusual = ["output"] }"#;
    let usual_rates = plum.lines().find(|line| line.starts_with("rates")).unwrap();
    let odd = format!("{before}LiteLLM is wrong.{}", plum.replacen(usual_rates, odd_rates, 1));
    let file = read(&odd).unwrap();
    let list = text(&compared_list(&file));

    assert_eq!(file.unlike_litellm[PLUM].price.rates.input, 300_000_000_000);
    assert_eq!(
        file.update_downloaded(Vec::new(), &list, day("2026-12-10")),
        Ok(NOTHING_NEW)
    );
}

#[test]
fn why_a_list_is_refused_never_quotes_it() {
    for (error, expected) in [
        (ListError::NotAList, "what was downloaded isn't a price list"),
        (
            ListError::TooFewModels,
            "the price list lacks a usable price for most Claude models",
        ),
    ] {
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn downloaded_prices_are_the_same_after_they_were_stored() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("prices.db");
    let mut sloe = price(SLOE, "2026-12-10", 4.0);
    sloe.long_context = Some(LongContext {
        threshold_tokens: 200_000,
        rates: usual_rates(8.0),
    });
    let list = priced(&[pear("2026-12-10", 4.0), sloe]);
    let downloaded = update(&[], &list, "2026-12-10");
    assert_eq!(downloaded.len(), 2);
    let mut store = Store::open(&path).unwrap();
    store.replace_prices(PriceOrigin::Downloaded, &downloaded).unwrap();
    drop(store);

    let stored = Store::open(&path).unwrap().prices(PriceOrigin::Downloaded).unwrap();

    assert_eq!(stored, downloaded);
    assert_eq!(update(&stored, &list, "2026-12-12"), downloaded);
}
