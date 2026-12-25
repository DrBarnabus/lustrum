use lustrum_model::{LongContext, ModelCall, Price, PriceOrigin, TokenRates};

use super::*;

const MODEL: &str = "model-a";

fn cost_at(prices: &[(PriceOrigin, Price)], call: &ModelCall, occurred_at: i64) -> Option<i64> {
    let mut store = empty_store();
    for origin in [PriceOrigin::Override, PriceOrigin::Downloaded, PriceOrigin::Bundled] {
        let of_origin = prices.iter().filter(|(listed, _)| *listed == origin);
        let listed: Vec<_> = of_origin.map(|(_, price)| price.clone()).collect();
        store.replace_prices(origin, &listed).unwrap();
    }
    let mut batch = batch("item-1");
    batch.messages.push(Message {
        model_calls: vec![call.clone()],
        ..message("message-1", 0, occurred_at)
    });
    store.apply(&batch).unwrap();
    value(&store, "SELECT cost_nanodollars FROM model_call")
}

fn cost(price: Price, call: &ModelCall) -> Option<i64> {
    cost_at(&[(PriceOrigin::Bundled, price)], call, 100)
}

fn bundled() -> Price {
    price(MODEL, 0)
}

fn input_only(price: Price, dollars: u64) -> Price {
    Price {
        rates: TokenRates {
            input: dollars * DOLLAR,
            ..price.rates
        },
        ..price
    }
}

#[test]
fn every_kind_of_token_and_web_searches_are_added_up() {
    let mut call = model_call(MODEL, 1_000, 200);
    call.tokens.thinking = Some(150);
    call.tokens.cache_read = 10_000;
    call.tokens.cache_write_5m = 400;
    call.tokens.cache_write_1h = 500;
    call.web_searches = 2;

    // 3,000,000 + 3,000,000 + 3,000,000 + 1,500,000 + 3,000,000 + 20,000,000
    assert_eq!(cost(bundled(), &call), Some(33_500_000));
}

#[test]
fn the_sum_is_rounded_once_with_halves_rounded_up() {
    let mut price = bundled();
    price.rates.input = 500_000;
    price.rates.output = 250_000;

    assert_eq!(cost(price.clone(), &model_call(MODEL, 1, 0)), Some(1));
    assert_eq!(cost(price.clone(), &model_call(MODEL, 0, 1)), Some(0));
    assert_eq!(cost(price.clone(), &model_call(MODEL, 1, 1)), Some(1));
    assert_eq!(cost(price, &model_call(MODEL, 1, 3)), Some(1));
}

#[test]
fn multipliers_apply_together_to_tokens_but_not_to_web_searches() {
    let mut price = bundled();
    price.speed_multipliers.insert("fast".to_owned(), 6_000_000);
    price
        .inference_region_multipliers
        .insert("region-a".to_owned(), 1_100_000);
    let mut call = model_call(MODEL, 1_000, 200);
    call.web_searches = 1;
    call.speed = Some("fast".to_owned());

    assert_eq!(cost(price.clone(), &call), Some(46_000_000));
    call.inference_region = Some("region-a".to_owned());
    assert_eq!(cost(price, &call), Some(49_600_000));
}

#[test]
fn a_speed_and_a_region_with_the_same_name_have_their_own_multipliers() {
    let mut price = bundled();
    price.speed_multipliers.insert("express".to_owned(), 2_000_000);
    price
        .inference_region_multipliers
        .insert("express".to_owned(), 3_000_000);
    let plain = model_call(MODEL, 1_000, 0);
    let by_speed = ModelCall {
        speed: Some("express".to_owned()),
        ..plain.clone()
    };
    let by_region = ModelCall {
        inference_region: Some("express".to_owned()),
        ..plain
    };

    assert_eq!(cost(price.clone(), &by_speed), Some(6_000_000));
    assert_eq!(cost(price, &by_region), Some(9_000_000));
}

#[test]
fn a_call_that_needs_a_missing_rate_is_unpriced() {
    let mut cache_read = model_call(MODEL, 1_000, 200);
    cache_read.tokens.cache_read = 1;
    let mut web_search = model_call(MODEL, 1_000, 200);
    web_search.web_searches = 1;
    let mut fast = model_call(MODEL, 1_000, 200);
    fast.speed = Some("fast".to_owned());
    let mut elsewhere = model_call(MODEL, 1_000, 200);
    elsewhere.inference_region = Some("region-a".to_owned());
    let mut price = bundled();
    price.rates.cache_read = None;
    price.web_search_nanodollars = None;

    for call in [cache_read, web_search, fast, elsewhere] {
        assert_eq!(cost(price.clone(), &call), None, "{call:?}");
    }
    assert_eq!(cost(price.clone(), &model_call(MODEL, 1_000, 200)), Some(6_000_000));
    assert_eq!(cost(price.clone(), &model_call("model-b", 1_000, 200)), None);
    let nameless = ModelCall {
        model: None,
        ..model_call(MODEL, 1_000, 200)
    };
    assert_eq!(cost(price, &nameless), None);
}

#[test]
fn long_context_rates_apply_to_each_step_from_its_own_input() {
    let mut price = bundled();
    price.long_context = Some(LongContext {
        threshold_tokens: 100_000,
        rates: TokenRates {
            input: 6 * DOLLAR,
            output: 30 * DOLLAR,
            cache_read: Some(DOLLAR),
            cache_write_5m: Some(2 * DOLLAR),
            cache_write_1h: Some(3 * DOLLAR),
        },
    });
    let mut at_threshold = model_call(MODEL, 10_000, 1_000);
    at_threshold.tokens.cache_read = 90_000;
    let mut over = at_threshold.clone();
    over.tokens.input += 1;
    let mut over_by_5m_writes = model_call(MODEL, 90_000, 0);
    over_by_5m_writes.tokens.cache_write_5m = 10_001;
    let mut over_by_1h_writes = model_call(MODEL, 90_000, 0);
    over_by_1h_writes.tokens.cache_write_1h = 10_001;

    let mut store = empty_store();
    store.replace_prices(PriceOrigin::Bundled, &[price]).unwrap();
    let mut batch = batch("item-1");
    batch.messages.push(Message {
        model_calls: vec![at_threshold, over, over_by_5m_writes, over_by_1h_writes],
        ..message("message-1", 0, 100)
    });
    store.apply(&batch).unwrap();

    // 30,000,000 + 15,000,000 + 27,000,000, then 60,006,000 + 30,000,000 + 90,000,000,
    // then 540,000,000 + 20,002,000 and 540,000,000 + 30,003,000
    assert_eq!(
        column::<Option<i64>>(&store, "SELECT cost_nanodollars FROM model_call ORDER BY position"),
        [
            Some(72_000_000),
            Some(180_006_000),
            Some(560_002_000),
            Some(570_003_000)
        ]
    );
}

#[test]
fn a_missing_long_context_rate_is_not_replaced_by_the_ordinary_one() {
    let mut price = bundled();
    price.long_context = Some(LongContext {
        threshold_tokens: 100_000,
        rates: TokenRates {
            cache_read: None,
            ..price.rates
        },
    });
    let mut call = model_call(MODEL, 0, 0);
    call.tokens.cache_read = 100_000;
    assert_eq!(cost(price.clone(), &call), Some(30_000_000));

    call.tokens.cache_read = 100_001;
    assert_eq!(cost(price, &call), None);
}

#[test]
fn the_price_in_force_when_the_call_was_made_is_used() {
    let of = |origin| move |starts_at, dollars| (origin, input_only(price(MODEL, starts_at), dollars));
    let bundled = of(PriceOrigin::Bundled);
    let downloaded = of(PriceOrigin::Downloaded);
    let overridden = of(PriceOrigin::Override);
    let call = &model_call(MODEL, 1_000, 0);
    let millions = |prices: &[(PriceOrigin, Price)], at| cost_at(prices, call, at).map(|cost| cost / 1_000_000);

    let dated = [bundled(100, 1), bundled(200, 2), downloaded(300, 3)];
    for (at, expected) in [(50, 1), (100, 1), (199, 1), (200, 2), (299, 2), (300, 3), (900, 3)] {
        assert_eq!(millions(&dated, at), Some(expected), "{at}");
    }
    assert_eq!(millions(&[downloaded(100, 3), bundled(100, 1)], 100), Some(1));
    assert_eq!(millions(&[bundled(300, 1), downloaded(200, 3)], 900), Some(1));
    assert_eq!(millions(&[overridden(100, 9), bundled(300, 1)], 900), Some(9));
    assert_eq!(millions(&[overridden(500, 9), bundled(100, 1)], 300), Some(1));
    assert_eq!(millions(&[overridden(500, 9), bundled(600, 1)], 300), Some(9));
    let same_start = [downloaded(100, 3), bundled(100, 1), overridden(100, 9)];
    assert_eq!(millions(&same_start, 50), Some(9));
    assert_eq!(millions(&same_start[..2], 50), Some(1));
    assert_eq!(millions(&[bundled(100, 1), bundled(100, 2)], 100), Some(2));
}

#[test]
fn a_cost_too_large_to_store_is_unpriced() {
    let most = i64::MAX.unsigned_abs();
    let mut price = bundled();
    price.rates.input = most;
    price.speed_multipliers.insert("fast".to_owned(), most);
    let mut call = model_call(MODEL, most, 0);

    assert_eq!(cost(price.clone(), &call), None);
    call.speed = Some("fast".to_owned());
    assert_eq!(cost(price, &call), None);
}

#[test]
fn a_known_cost_stays_until_something_that_sets_it_changes() {
    let mut store = empty_store();
    store.replace_prices(PriceOrigin::Bundled, &[bundled()]).unwrap();
    let mut first = batch("item-1");
    first.messages.push(Message {
        model_calls: vec![model_call(MODEL, 1_000, 0)],
        ..message("message-1", 0, 100)
    });
    store.apply(&first).unwrap();
    let cost = |store: &Store| value::<Option<i64>>(store, "SELECT cost_nanodollars FROM model_call");
    assert_eq!(cost(&store), Some(3_000_000));

    store
        .replace_prices(PriceOrigin::Bundled, &[input_only(bundled(), 5)])
        .unwrap();
    let before = change_number(&store);
    store.apply(&first).unwrap();
    assert_eq!((cost(&store), change_number(&store)), (Some(3_000_000), before));

    first.reading = 2;
    first.messages[0].model_calls[0].tokens.thinking = Some(0);
    store.apply(&first).unwrap();
    assert_eq!(cost(&store), Some(3_000_000));

    first.reading = 3;
    first.messages[0].occurred_at = 101;
    store.apply(&first).unwrap();
    assert_eq!(cost(&store), Some(5_000_000));

    first.reading = 4;
    first.messages[0].model_calls[0].tokens.input = 2_000;
    store.apply(&first).unwrap();
    assert_eq!(cost(&store), Some(10_000_000));
}

#[test]
fn an_unpriced_call_is_priced_when_it_is_applied_again_after_its_price_arrives() {
    let mut store = empty_store();
    let mut batch = batch("item-1");
    batch.messages.push(Message {
        model_calls: vec![model_call(MODEL, 1_000, 0)],
        ..message("message-1", 0, 100)
    });
    store.apply(&batch).unwrap();
    assert_eq!(
        value::<Option<i64>>(&store, "SELECT cost_nanodollars FROM model_call"),
        None
    );

    store.replace_prices(PriceOrigin::Bundled, &[bundled()]).unwrap();
    store.apply(&batch).unwrap();

    assert_eq!(
        value::<Option<i64>>(&store, "SELECT cost_nanodollars FROM model_call"),
        Some(3_000_000)
    );
}

#[test]
fn storing_the_same_prices_again_changes_nothing_and_dropped_multipliers_stop_counting() {
    let mut store = empty_store();
    let mut price = bundled();
    price.speed_multipliers.insert("fast".to_owned(), 6_000_000);
    store.replace_prices(PriceOrigin::Bundled, &[price.clone()]).unwrap();
    let before = dump(&store);
    store.replace_prices(PriceOrigin::Bundled, &[price.clone()]).unwrap();
    assert_eq!(dump(&store), before);

    price.speed_multipliers.clear();
    store.replace_prices(PriceOrigin::Bundled, &[price.clone()]).unwrap();
    assert_eq!(value::<i64>(&store, "SELECT withdrawn FROM price_multiplier"), 1);
    let mut batch = batch("item-1");
    let fast = ModelCall {
        speed: Some("fast".to_owned()),
        ..model_call(MODEL, 1_000, 0)
    };
    batch.messages.push(Message {
        model_calls: vec![fast],
        ..message("message-1", 0, 100)
    });
    store.apply(&batch).unwrap();
    assert_eq!(
        value::<Option<i64>>(&store, "SELECT cost_nanodollars FROM model_call"),
        None
    );
}

#[test]
fn a_price_that_is_no_longer_listed_is_withdrawn_until_it_is_listed_again() {
    let mut store = empty_store();
    let (first, second) = (input_only(price(MODEL, 0), 1), input_only(price(MODEL, 50), 2));
    let other = price("model-b", 0);
    let overridden = input_only(price(MODEL, 60), 9);
    store.replace_prices(PriceOrigin::Override, &[overridden]).unwrap();
    let all = [first.clone(), second, other];
    store.replace_prices(PriceOrigin::Bundled, &all).unwrap();
    let listed = "SELECT name || ' ' || starts_at || ' ' || origin FROM price JOIN model ON model.id = model_id
                  WHERE NOT withdrawn ORDER BY name, starts_at";
    let everything = [
        "model-a 0 bundled",
        "model-a 50 bundled",
        "model-a 60 override",
        "model-b 0 bundled",
    ];
    assert_eq!(column::<String>(&store, listed), everything);

    store.replace_prices(PriceOrigin::Bundled, &[first]).unwrap();
    assert_eq!(
        column::<String>(&store, listed),
        ["model-a 0 bundled", "model-a 60 override"]
    );
    assert_eq!(value::<i64>(&store, "SELECT count(*) FROM price"), 4);

    store.replace_prices(PriceOrigin::Bundled, &all).unwrap();
    assert_eq!(column::<String>(&store, listed), everything);
    assert_eq!(value::<i64>(&store, "SELECT count(*) FROM price"), 4);

    store.replace_prices(PriceOrigin::Override, &[]).unwrap();
    assert_eq!(
        column::<String>(&store, listed),
        ["model-a 0 bundled", "model-a 50 bundled", "model-b 0 bundled"]
    );
}
