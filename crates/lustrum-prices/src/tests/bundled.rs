use jiff::Timestamp;
use lustrum_model::{
    Batch, Message, ModelCall, ModelCallKind, Positions, PriceOrigin, Source, SourceMode, SourceState, ThreadId,
    ThreadKey, Tokens,
};
use lustrum_store::{ReadError, ReadOnlyStore, Store, rows};
use toml::{Table, Value};

use crate::{BUNDLED, PriceFile};

fn at(time: &str) -> i64 {
    time.parse::<Timestamp>().unwrap().as_millisecond()
}

#[test]
fn every_price_in_the_file_is_read_for_every_name() {
    let table: Table = BUNDLED.parse().unwrap();
    let mut listed = Vec::new();
    for model in table["model"].as_array().unwrap() {
        for name in model["names"].as_array().unwrap() {
            for price in model["price"].as_array().unwrap() {
                let starts_at = at(&format!("{}T00:00:00Z", price["from"].as_datetime().unwrap()));
                let long = price.get("long_context").map(|long| long["over"].as_integer().unwrap());
                listed.push((name.as_str().unwrap(), starts_at, dollars(&price["rates"]), long));
            }
        }
    }

    let file = PriceFile::bundled().unwrap();

    let read: Vec<_> = file
        .prices
        .iter()
        .map(|price| {
            let long = price.long_context.map(|long| long.threshold_tokens as i64);
            let output = price.rates.output as f64 / 1e9;
            (price.model.as_str(), price.starts_at, output, long)
        })
        .collect();
    assert!(!read.is_empty());
    assert_eq!(read, listed);
    assert_eq!(table["litellm_commit"].as_str(), Some(file.litellm_commit.as_str()));
}

fn dollars(rates: &Value) -> f64 {
    let output = &rates["output"];
    output.as_float().unwrap_or_else(|| output.as_integer().unwrap() as f64)
}

fn call(model: &str, tokens: Tokens) -> ModelCall {
    ModelCall {
        kind: ModelCallKind::Message,
        model: Some(model.to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens,
    }
}

/// In nano-dollars, as stored with the bundled prices.
fn cost(call: ModelCall, time: &str) -> Option<i64> {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("prices.db");
    let mut store = Store::open(&path).unwrap();
    let prices = PriceFile::bundled().unwrap().prices;
    store.replace_prices(PriceOrigin::Bundled, &prices).unwrap();
    store
        .register_source(&Source {
            name: "home".to_owned(),
            path: "/home/sam".to_owned(),
            agent_type: "agent-a".to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        })
        .unwrap();
    let message = Message {
        id: "message-1".to_owned(),
        thread: ThreadKey {
            session: "session-1".to_owned(),
            thread: ThreadId::Main,
        },
        positions: Positions { first: 0, last: 0 },
        occurred_at: at(time),
        ended_at: at(time),
        turn: None,
        location: None,
        stop_reason: None,
        skill: None,
        effort: None,
        context_tokens: None,
        model_calls: vec![call],
        tool_calls: Vec::new(),
    };
    store
        .apply(&Batch {
            source: "home".to_owned(),
            item: "item-1".to_owned(),
            parser_version: 1,
            messages: vec![message],
            ..Batch::default()
        })
        .unwrap();
    let mut costs = Vec::new();
    let mut reader = ReadOnlyStore::open(&path).unwrap();
    let snapshot = reader.snapshot().unwrap();
    snapshot
        .all(|call: rows::ModelCall| {
            costs.push(call.cost_nanodollars);
            Ok::<_, ReadError>(())
        })
        .unwrap();
    assert_eq!(costs.len(), 1);
    costs[0]
}

#[test]
fn a_changed_price_applies_from_midnight_utc() {
    let cached = |time| {
        let tokens = Tokens {
            cache_read: 1_000_000,
            ..Tokens::default()
        };
        cost(call("claude-sonnet-5-5", tokens), time)
    };

    assert_eq!(cached("2026-10-06T23:59:59.999Z"), Some(200_000_000));
    assert_eq!(cached("2026-10-07T00:00:00Z"), Some(100_000_000));
}

#[test]
fn a_call_over_the_threshold_costs_more_while_the_model_has_one() {
    let cached = |input| Tokens {
        input,
        output: 1_000,
        cache_read: 100_000,
        ..Tokens::default()
    };
    let haiku = |input| cost(call("claude-haiku-5-5", cached(input)), "2026-12-01T00:00:00Z");
    // 100,000 x 10 + 1,000 x 500, then 500 + 100,000 x 50 + 1,000 x 2,500
    assert_eq!(haiku(0), Some(1_500_000));
    assert_eq!(haiku(1), Some(7_500_500));

    let opus = |time| {
        let tokens = Tokens {
            input: 250_000,
            ..Tokens::default()
        };
        cost(call("claude-opus-4-6", tokens), time)
    };
    assert_eq!(opus("2026-03-12T12:00:00Z"), Some(2_500_000_000));
    assert_eq!(opus("2026-03-13T12:00:00Z"), Some(1_250_000_000));
}

#[test]
fn a_fast_call_costs_a_multiple() {
    let fast = |model| {
        let tokens = Tokens {
            input: 1_000,
            output: 100,
            ..Tokens::default()
        };
        let call = ModelCall {
            speed: Some("fast".to_owned()),
            ..call(model, tokens)
        };
        cost(call, "2026-12-22T00:00:00Z")
    };

    // (1,000 x 4,000 + 100 x 20,000) x 2, and (1,000 x 5,000 + 100 x 25,000) x 6
    assert_eq!(fast("claude-opus-5-5"), Some(12_000_000));
    assert_eq!(fast("claude-opus-4-6"), Some(45_000_000));
    assert_eq!(fast("claude-sonnet-5-6"), None);
}

#[test]
fn a_call_kept_in_the_us_costs_a_tenth_more_but_its_web_searches_do_not() {
    let tokens = Tokens {
        cache_write_1h: 10_000,
        ..Tokens::default()
    };
    let call = ModelCall {
        inference_region: Some("us".to_owned()),
        web_searches: 1,
        ..call("claude-opus-5-6", tokens)
    };

    // 10,000 x 8,000 x 1.1 + 10,000,000
    assert_eq!(cost(call, "2026-12-22T00:00:00Z"), Some(98_000_000));
}
