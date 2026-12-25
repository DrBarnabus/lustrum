use lustrum_model::{LongContext, TokenRates};

use crate::file::read;

const FILE: &str = r#"
litellm_commit = "0123456789abcdef0123456789abcdef01234567"
web_search = 0.01

[[model]]
names = ["model-a", "model-a-20250101"]
speeds = { fast = 2 }
regions = { us = 1.1 }
unlike_litellm = "Pears are cheaper here."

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
    let reason = || "Pears are cheaper here.".to_owned();
    assert_eq!(
        file.unlike_litellm,
        [
            ("model-a".to_owned(), reason()),
            ("model-a-20250101".to_owned(), reason())
        ]
        .into()
    );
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
        ("cache_read = 0.3, ", "", "missing field `cache_read`"),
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
