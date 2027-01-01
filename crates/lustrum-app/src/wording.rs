//! Words that every page writes in one way.

use lustrum_format::{exact_count, exact_money};
use lustrum_model::{Cost, Weekday};

pub const NOT_KNOWN: &str = "Not known";
pub const UNTITLED: &str = "Untitled session";

/// Starts with "≥" if some of what was used has no price.
pub fn cost(cost: Cost, written: fn(u64) -> String) -> String {
    match cost.nanodollars {
        None => "No price".to_owned(),
        Some(nanodollars) if cost.unpriced_tokens > 0 => {
            let amount = written(nanodollars);
            // "At least less than a cent" says nothing.
            let amount = if amount.starts_with('<') { written(0) } else { amount };
            format!("≥ {amount}")
        }
        Some(nanodollars) => written(nanodollars),
    }
}

/// With every digit, and with what has no price.
pub fn exact_cost(spent: Cost) -> String {
    let unpriced = exact_count(spent.unpriced_tokens);
    match spent.nanodollars {
        None => format!("{unpriced} tokens have no price"),
        Some(_) if spent.unpriced_tokens > 0 => {
            format!(
                "{}, without {unpriced} tokens that have no price",
                cost(spent, exact_money)
            )
        }
        Some(_) => cost(spent, exact_money),
    }
}

pub fn weekday(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

#[cfg(test)]
mod tests {
    use lustrum_format::money;

    use super::*;

    fn spent(nanodollars: Option<u64>, unpriced_tokens: u64) -> Cost {
        Cost {
            nanodollars,
            unpriced_tokens,
        }
    }

    #[test]
    fn a_cost_without_all_prices_says_so() {
        assert_eq!(cost(spent(None, 10), money), "No price");
        assert_eq!(cost(spent(Some(1_500_000_000), 10), money), "≥ $1.50");
        assert_eq!(cost(spent(Some(1_500_000_000), 0), money), "$1.50");
        assert_eq!(cost(spent(Some(1_000_000), 10), money), "≥ $0.00");
        assert_eq!(cost(spent(Some(1_000_000), 0), money), "<$0.01");
    }

    #[test]
    fn the_exact_cost_names_what_has_no_price() {
        assert_eq!(exact_cost(spent(None, 1_234)), "1,234 tokens have no price");
        assert_eq!(
            exact_cost(spent(Some(1_000_000), 10)),
            "≥ $0.001, without 10 tokens that have no price"
        );
        assert_eq!(exact_cost(spent(Some(1_500_000_000), 0)), "$1.50");
    }
}
