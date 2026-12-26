use std::collections::BTreeMap;

use lustrum_model::{LongContext, Price, TokenRates};

use crate::file::read;

const FILE: &str = r#"
litellm_commit = "0123456789abcdef0123456789abcdef01234567"
compared = 2025-07-01
web_search = 0.01

[[model]]
names = ["model-a", "model-a-20250101"]
speeds = { fast = 2 }
regions = { us = 1.1 }

[model.unlike_litellm]
reason = "Pears are cheaper here."
speeds = { fast = 4 }
rates = { input = 7, output = 35, cache_read = 0.7, cache_write_1h = 14 }
long_context = { over = 100000, rates = { input = 8, output = 40 } }

[[model.price]]
from = 2025-01-01
source = "https://example.com/first"
rates = { input = 3, output = 15, cache_read = 0.3, cache_write_5m = 3.75, cache_write_1h = 6 }

[[model.price]]
from = 2025-06-01
source = "https://example.com/second"
rates = { input = 2, output = 10, cache_read = 0.1, cache_write_5m = 2.5, cache_write_1h = 4, unusual = ["cache_read"] }
long_context = { over = 200000, rates = { input = 4, output = 20, cache_read = 0.4, cache_write_5m = 5, cache_write_1h = 8 } }

[[model]]
names = ["model-b"]

[[model.price]]
from = 2025-01-01
source = "https://example.com/other"
rates = { input = 1, output = 5, cache_read = 0.1, cache_write_5m = 1.25, cache_write_1h = 2 }
"#;

#[test]
fn a_file_without_mistakes_is_read() {
    let file = read(FILE).unwrap();

    let starts: Vec<_> = file
        .prices
        .iter()
        .map(|price| (price.model.as_str(), price.starts_at))
        .collect();
    let (january, june) = (1_735_689_600_000, 1_748_736_000_000);
    assert_eq!(
        starts,
        [
            ("model-a", january),
            ("model-a", june),
            ("model-a-20250101", january),
            ("model-a-20250101", june),
            ("model-b", january),
        ]
    );
    let changed = &file.prices[1];
    assert_eq!(
        changed.rates,
        TokenRates {
            input: 2_000_000_000,
            output: 10_000_000_000,
            cache_read: Some(100_000_000),
            cache_write_5m: Some(2_500_000_000),
            cache_write_1h: Some(4_000_000_000),
        }
    );
    assert_eq!(
        changed.long_context,
        Some(LongContext {
            threshold_tokens: 200_000,
            rates: TokenRates {
                input: 4_000_000_000,
                output: 20_000_000_000,
                cache_read: Some(400_000_000),
                cache_write_5m: Some(5_000_000_000),
                cache_write_1h: Some(8_000_000_000),
            },
        })
    );
    assert_eq!(changed.web_search_nanodollars, Some(10_000_000));
    assert_eq!(changed.speed_multipliers, [("fast".to_owned(), 2_000_000)].into());
    assert_eq!(
        changed.inference_region_multipliers,
        [("us".to_owned(), 1_100_000)].into()
    );
    assert!(file.prices[4].speed_multipliers.is_empty());
    assert_eq!(file.compared_at, 1_751_328_000_000);
    let unlike: Vec<_> = file.unlike_litellm.iter().collect();
    let [(first, one), (second, other)] = unlike.as_slice() else {
        panic!("{unlike:?}");
    };
    assert_eq!([first.as_str(), second], ["model-a", "model-a-20250101"]);
    assert_eq!(one.reason, "Pears are cheaper here.");
    let theirs = Price {
        model: "model-a".to_owned(),
        starts_at: file.compared_at,
        rates: TokenRates {
            input: 7_000_000_000,
            output: 35_000_000_000,
            cache_read: Some(700_000_000),
            cache_write_5m: None,
            cache_write_1h: Some(14_000_000_000),
        },
        long_context: Some(LongContext {
            threshold_tokens: 100_000,
            rates: TokenRates {
                input: 8_000_000_000,
                output: 40_000_000_000,
                cache_read: None,
                cache_write_5m: None,
                cache_write_1h: None,
            },
        }),
        web_search_nanodollars: Some(10_000_000),
        speed_multipliers: [("fast".to_owned(), 4_000_000)].into(),
        inference_region_multipliers: BTreeMap::new(),
    };
    assert_eq!(one.price, theirs);
    let model = (*second).clone();
    assert_eq!(other.price, Price { model, ..theirs });
}

#[test]
fn every_mistake_is_refused() {
    for (right, wrong, problem) in [
        ("2025-06-01", "2025-01-01", "2025-01-01 doesn't come after"),
        ("2025-06-01", "2024-12-31", "2024-12-31 doesn't come after"),
        ("2025-06-01", "2025-06-01T09:30:00Z", "isn't a plain date"),
        ("2025-06-01", "09:30:00", "isn't a plain date"),
        ("2025-06-01", "2025-06-31", "can't be read"),
        (r#""model-a-20250101""#, r#""model-a""#, "model-a is listed twice"),
        (
            r#""model-b""#,
            r#""model-a-20250101""#,
            "model-a-20250101 is listed twice",
        ),
        (r#""model-b""#, r#""""#, "has no name"),
        (r#""model-b""#, "", "has no name"),
        (
            "source = \"https://example.com/second\"\n",
            "",
            "missing field `source`",
        ),
        ("https://example.com/second", "", "has no source"),
        ("https://example.com/second", "LiteLLM", "has no source"),
        (
            "cache_write_1h = 6 ",
            "cache_write_1h = 60 ",
            "as unusual: [cache_write_1h]",
        ),
        ("output = 15", "output = 1.5", "as unusual: [output]"),
        (r#", unusual = ["cache_read"]"#, "", "as unusual: [cache_read]"),
        (
            "cache_read = 0.1, cache_write_5m = 2.5",
            "cache_read = 0.2, cache_write_5m = 2.5",
            "as unusual: []",
        ),
        ("cache_read = 0.4", "cache_read = 0.04", "as unusual: [cache_read]"),
        (
            r#"["cache_read"]"#,
            r#"["cache_reads"]"#,
            "unknown variant `cache_reads`",
        ),
        ("cache_read = 0.3, ", "", "2025-01-01 has no cache_read rate"),
        ("cache_write_1h = 8 ", "", "2025-06-01 has no cache_write_1h rate"),
        ("cache_write_5m = 3.75, ", "", "2025-01-01 has no cache_write_5m rate"),
        ("input = 3, ", "", "missing field `input`"),
        ("2025-07-01", "2025-07-01T09:30:00Z", "comparison isn't a plain date"),
        ("compared = 2025-07-01\n", "", "missing field `compared`"),
        ("reason = \"Pears are cheaper here.\"\n", "", "missing field `reason`"),
        (
            "input = 7",
            "input = 0",
            "from LiteLLM has a rate that isn't above zero",
        ),
        (
            "over = 100000",
            "over = 0",
            "from LiteLLM has a long context that starts at nothing",
        ),
        ("fast = 4", "fast = 0.4", "fast isn't a multiplier above one"),
        ("speeds = { fast = 4 }", "web_search = 0", "a web search needs a price"),
        ("input = 3", "input = 0", "a rate that isn't above zero"),
        ("input = 3", "input = -3", "a rate that isn't above zero"),
        ("input = 3", "input = nan", "a rate that isn't above zero"),
        ("input = 3", "input = 0.0000000015", "a rate that isn't above zero"),
        ("over = 200000", "over = 0", "starts at nothing"),
        ("fast = 2", "fast = 1", "fast isn't a multiplier above one"),
        ("us = 1.1", "us = 0.11", "us isn't a multiplier above one"),
        ("web_search = 0.01", "web_search = 0", "a web search needs a price"),
        ("speeds =", "speed =", "unknown field `speed`"),
        ("fast = 2", "fats = 2", "unknown field `fats`"),
        ("us = 1.1", "eu = 1.1", "unknown field `eu`"),
        (
            "web_search = 0.01",
            "web_search = 0.01\ncurrency = \"USD\"",
            "unknown field `currency`",
        ),
        ("over = 200000", "above = 200000", "unknown field `above`"),
        (
            "0123456789abcdef0123456789abcdef01234567",
            "0123456",
            "isn't a full commit ID",
        ),
        (
            "0123456789abcdef0123456789abcdef01234567",
            "0123456789ABCDEF0123456789ABCDEF01234567",
            "isn't a full commit ID",
        ),
    ] {
        assert!(FILE.contains(right), "{right}");
        let error = read(&FILE.replacen(right, wrong, 1)).unwrap_err().to_string();
        assert!(error.contains(problem), "{right} -> {wrong}: {error}");
    }
}

#[test]
fn a_model_needs_a_price() {
    let start = FILE.rfind("[[model.price]]").unwrap();
    let without = FILE[..start].replace(r#"names = ["model-b"]"#, "names = [\"model-b\"]\nprice = []");

    assert_eq!(read(&without).unwrap_err().to_string(), "model-b has no price");
}

#[test]
fn a_recorded_price_of_litellms_must_differ() {
    let start = FILE.find("speeds = { fast = 4 }").unwrap();
    let end = FILE.find("[[model.price]]").unwrap();
    let june = FILE.find("rates = { input = 2,").unwrap();
    let same = &FILE[june..FILE.rfind("[[model]]").unwrap()];
    let recorded = |more: &str| {
        let theirs = format!("speeds = {{ fast = 2 }}\nregions = {{ us = 1.1 }}\n{more}{same}");
        read(&format!("{}{theirs}{}", &FILE[..start], &FILE[end..]))
    };

    assert_eq!(
        recorded("").unwrap_err().to_string(),
        "model-a: LiteLLM's price is recorded, but it is the same"
    );
    let differs = recorded("web_search = 0.02\n").unwrap();
    let theirs = &differs.unlike_litellm["model-a"].price;
    assert_eq!(theirs.web_search_nanodollars, Some(20_000_000));
}
