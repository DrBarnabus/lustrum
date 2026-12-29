//! How Lustrum writes amounts. Large ones are shortened, and the functions called `exact_` leave nothing out.

use bytesize::ByteSize;

const NANODOLLARS_PER_DOLLAR: u64 = 1_000_000_000;
const UNITS: [&str; 4] = ["k", "M", "B", "T"];

pub fn money(nanodollars: u64) -> String {
    let dollars = in_dollars(nanodollars);
    if dollars < 999.995 {
        money_with_cents(nanodollars)
    } else {
        format!("${}", exact_count(dollars.round() as u64))
    }
}

/// Like [`money`], but with cents however much it is.
pub fn money_with_cents(nanodollars: u64) -> String {
    let dollars = in_dollars(nanodollars);
    if nanodollars > 0 && dollars < 0.005 {
        return "<$0.01".to_owned();
    }
    let amount = format!("{dollars:.2}");
    let (whole, cents) = amount.split_at(amount.len() - ".00".len());
    format!("${}{cents}", grouped(whole))
}

pub fn exact_money(nanodollars: u64) -> String {
    let fraction = format!("{:09}", nanodollars % NANODOLLARS_PER_DOLLAR);
    let (cents, smaller) = fraction.split_at(2);
    format!(
        "${}.{cents}{}",
        exact_count(nanodollars / NANODOLLARS_PER_DOLLAR),
        smaller.trim_end_matches('0')
    )
}

fn in_dollars(nanodollars: u64) -> f64 {
    nanodollars as f64 / NANODOLLARS_PER_DOLLAR as f64
}

pub fn count(count: u64) -> String {
    if count < 1000 {
        count.to_string()
    } else {
        shortened(count as f64)
    }
}

pub fn exact_count(count: u64) -> String {
    grouped(&count.to_string())
}

fn grouped(digits: &str) -> String {
    let mut grouped = String::new();
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn shortened(mut value: f64) -> String {
    let mut unit = "";
    for next in UNITS {
        // It would be shown as 1000.
        if value < 999.5 {
            break;
        }
        value /= 1000.0;
        unit = next;
    }
    let decimals = usize::from(value < 99.95);
    format!("{value:.decimals$}{unit}")
}

pub fn duration(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    if milliseconds < 1000 {
        format!("{milliseconds}ms")
    } else if seconds < 60 {
        format!("{seconds}.{}s", milliseconds % 1000 / 100)
    } else if seconds < 3600 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60)
    }
}

/// With all its units, down to the millisecond.
pub fn exact_duration(milliseconds: u64) -> String {
    let (hours, minutes) = (milliseconds / 3_600_000, milliseconds / 60_000 % 60);
    let (seconds, rest) = (milliseconds / 1000 % 60, milliseconds % 1000);
    if milliseconds < 1000 {
        format!("{milliseconds}ms")
    } else if milliseconds < 60_000 {
        format!("{seconds}.{rest:03}s")
    } else if milliseconds < 3_600_000 {
        format!("{minutes}m {seconds:02}.{rest:03}s")
    } else {
        format!("{}h {minutes:02}m {seconds:02}.{rest:03}s", exact_count(hours))
    }
}

/// In powers of 1000.
pub fn size(bytes: u64) -> String {
    ByteSize(bytes).display().si().to_string()
}

pub fn exact_size(bytes: u64) -> String {
    format!("{} B", exact_count(bytes))
}

/// A share from 0 to 1, or `-` if there is none. Only all of something is written as 100%, and only none of it as 0%.
pub fn percentage(share: Option<f64>) -> String {
    let Some(share) = share else {
        return "-".to_owned();
    };
    let percent = share * 100.0;
    if percent > 0.0 && percent < 0.05 {
        "<0.1%".to_owned()
    } else if (99.95..100.0).contains(&percent) {
        "99.9%".to_owned()
    } else {
        format!("{percent:.1}%")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_has_cents_below_a_thousand_dollars() {
        for (nanodollars, text) in [
            (0, "$0.00"),
            (1, "<$0.01"),
            (4_999_999, "<$0.01"),
            (5_000_000, "$0.01"),
            (12_340_000_000, "$12.34"),
            (999_990_000_000, "$999.99"),
            (999_995_000_000, "$1,000"),
            (1_044_400_000_000, "$1,044"),
            (123_456_000_000_000, "$123,456"),
            (1_234_567_500_000_000, "$1,234,568"),
        ] {
            assert_eq!(money(nanodollars), text, "{nanodollars}");
        }
    }

    #[test]
    fn a_headline_has_cents_however_much_it_is() {
        for (nanodollars, text) in [
            (0, "$0.00"),
            (4_999_999, "<$0.01"),
            (5_000_000, "$0.01"),
            (999_990_000_000, "$999.99"),
            (999_995_000_000, "$1,000.00"),
            (1_330_931_204_000, "$1,330.93"),
            (1_234_567_500_000_000, "$1,234,567.50"),
        ] {
            assert_eq!(money_with_cents(nanodollars), text, "{nanodollars}");
        }
    }

    #[test]
    fn exact_money_has_every_digit_and_at_least_cents() {
        for (nanodollars, text) in [
            (0, "$0.00"),
            (1, "$0.000000001"),
            (500_000_000, "$0.50"),
            (1_330_931_204_000, "$1,330.931204"),
            (u64::MAX, "$18,446,744,073.709551615"),
        ] {
            assert_eq!(exact_money(nanodollars), text, "{nanodollars}");
        }
    }

    #[test]
    fn a_large_count_is_shortened_to_at_most_three_digits() {
        for (number, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1.0k"),
            (12_345, "12.3k"),
            (99_949, "99.9k"),
            (99_950, "100k"),
            (999_499, "999k"),
            (999_500, "1.0M"),
            (2_500_000_000, "2.5B"),
            (u64::MAX, "18446744T"),
        ] {
            assert_eq!(count(number), text, "{number}");
        }
    }

    #[test]
    fn a_duration_has_its_two_largest_units() {
        for (milliseconds, text) in [
            (0, "0ms"),
            (999, "999ms"),
            (1000, "1.0s"),
            (59_999, "59.9s"),
            (60_000, "1m 00s"),
            (3_599_999, "59m 59s"),
            (3_600_000, "1h 00m"),
            (445_500_000, "123h 45m"),
        ] {
            assert_eq!(duration(milliseconds), text, "{milliseconds}");
        }
    }

    #[test]
    fn an_exact_duration_has_every_unit_down_to_the_millisecond() {
        for (milliseconds, text) in [
            (0, "0ms"),
            (999, "999ms"),
            (47_213, "47.213s"),
            (60_000, "1m 00.000s"),
            (3_599_999, "59m 59.999s"),
            (445_503_004, "123h 45m 03.004s"),
            (3_600_000_000, "1,000h 00m 00.000s"),
        ] {
            assert_eq!(exact_duration(milliseconds), text, "{milliseconds}");
        }
    }

    #[test]
    fn exact_counts_and_sizes_are_grouped_by_thousands() {
        for (number, text) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (3_029_799_624, "3,029,799,624"),
        ] {
            assert_eq!(exact_count(number), text);
            assert_eq!(exact_size(number), format!("{text} B"));
        }
    }

    #[test]
    fn a_share_is_never_rounded_to_all_or_nothing() {
        for (share, text) in [
            (None, "-"),
            (Some(0.0), "0.0%"),
            (Some(0.000_01), "<0.1%"),
            (Some(0.000_5), "0.1%"),
            (Some(0.934), "93.4%"),
            (Some(0.999_99), "99.9%"),
            (Some(1.0), "100.0%"),
        ] {
            assert_eq!(percentage(share), text, "{share:?}");
        }
    }

    #[test]
    fn a_size_is_in_powers_of_a_thousand() {
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1_500), "1.5 kB");
    }
}
