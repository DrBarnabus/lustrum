//! How Lustrum writes amounts and other text. Large amounts are shortened, and the functions called `exact_` leave
//! nothing out.

mod problems;
mod release;
mod text;

pub use problems::{Problem, ProblemKind, problems, sentence};
pub use release::{UPGRADE_COMMAND, UPGRADE_SHELL, release_page};
pub use text::{is_hidden, one_line};

const NANODOLLARS_PER_DOLLAR: u64 = 1_000_000_000;
const COUNT_UNITS: [Unit; 4] = [
    Unit::new("K", 0, 0),
    Unit::new("M", 1, 1),
    Unit::new("B", 2, 1),
    Unit::new("T", 2, 1),
];
const SIZE_UNITS: [Unit; 4] = [
    Unit::new(" KB", 1, 0),
    Unit::new(" MB", 1, 1),
    Unit::new(" GB", 1, 1),
    Unit::new(" TB", 1, 1),
];

/// The larger a unit is, the more of its decimals matter. From 100 on, there are none.
struct Unit {
    name: &'static str,
    decimals_below_10: usize,
    decimals_below_100: usize,
}

impl Unit {
    const fn new(name: &'static str, decimals_below_10: usize, decimals_below_100: usize) -> Self {
        Self {
            name,
            decimals_below_10,
            decimals_below_100,
        }
    }

    fn write(&self, value: f64) -> String {
        let decimals = if is_shown_below(10.0, value, self.decimals_below_10) {
            self.decimals_below_10
        } else if is_shown_below(100.0, value, self.decimals_below_100) {
            self.decimals_below_100
        } else {
            0
        };
        format!("{value:.decimals$}{}", self.name)
    }
}

fn is_shown_below(limit: f64, value: f64, decimals: usize) -> bool {
    value < limit - 0.5 / 10_f64.powi(decimals as i32)
}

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

/// An amount, such as of tokens. How many there are of something, such as calls or files, is an [`exact_count`].
pub fn count(count: u64) -> String {
    if count < 1000 {
        count.to_string()
    } else if count < 9_995 {
        let thousands = format!("{:.2}", count as f64 / 1000.0);
        format!("{}K", thousands.trim_end_matches('0').trim_end_matches('.'))
    } else {
        shortened(count, &COUNT_UNITS)
    }
}

pub fn exact_count(count: u64) -> String {
    grouped(&count.to_string())
}

/// How many there are of something whose plural only takes an s.
pub fn counted(count: u64, thing: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {thing}{plural}", exact_count(count))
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

fn shortened(amount: u64, [smallest, larger @ ..]: &[Unit; 4]) -> String {
    let amount = amount as f64;
    let (mut size, mut unit) = (1000.0, smallest);
    for next in larger {
        // It would be shown as 1000.
        if amount / size < 999.5 {
            break;
        }
        size *= 1000.0;
        unit = next;
    }
    unit.write(amount / size)
}

/// In seconds below a minute, then with its two largest units.
pub fn duration(milliseconds: u64) -> String {
    let seconds = milliseconds as f64 / 1000.0;
    match milliseconds {
        0 => "0s".to_owned(),
        1..5 => "<0.01s".to_owned(),
        5..9_995 => format!("{seconds:.2}s"),
        9_995..59_950 => format!("{seconds:.1}s"),
        _ => {
            let seconds = seconds.round() as u64;
            let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
            if hours == 0 {
                format!("{minutes}m {}s", seconds % 60)
            } else {
                format!("{hours}h {minutes}m")
            }
        }
    }
}

/// With all its units, down to the millisecond.
pub fn exact_duration(milliseconds: u64) -> String {
    let (hours, minutes) = (milliseconds / 3_600_000, milliseconds / 60_000 % 60);
    let seconds = format!("{}.{:03}s", milliseconds / 1000 % 60, milliseconds % 1000);
    if milliseconds < 60_000 {
        seconds
    } else if hours == 0 {
        format!("{minutes}m {seconds}")
    } else {
        format!("{}h {minutes}m {seconds}", exact_count(hours))
    }
}

/// In powers of 1000.
pub fn size(bytes: u64) -> String {
    if bytes < 1000 {
        format!("{bytes} B")
    } else {
        shortened(bytes, &SIZE_UNITS)
    }
}

pub fn exact_size(bytes: u64) -> String {
    format!("{} B", exact_count(bytes))
}

/// A branch as it is shown. A detached checkout says that its branch is `HEAD`.
pub fn branch_name(branch: &str) -> &str {
    if branch == "HEAD" { "detached" } else { branch }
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
    fn only_a_detached_checkout_is_named_otherwise() {
        assert_eq!(branch_name("HEAD"), "detached");
        assert_eq!(branch_name("main"), "main");
        assert_eq!(branch_name("HEADER"), "HEADER");
    }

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
            (980, "980"),
            (999, "999"),
            (1000, "1K"),
            (1_004, "1K"),
            (1_420, "1.42K"),
            (9_800, "9.8K"),
            (9_994, "9.99K"),
            (9_995, "10K"),
            (23_400, "23K"),
            (64_000, "64K"),
            (980_000, "980K"),
            (999_499, "999K"),
            (999_500, "1.0M"),
            (999_950, "1.0M"),
            (1_200_000, "1.2M"),
            (9_500_000, "9.5M"),
            (12_000_000, "12.0M"),
            (28_700_000, "28.7M"),
            (99_949_999, "99.9M"),
            (99_950_000, "100M"),
            (121_000_000, "121M"),
            (999_499_999, "999M"),
            (999_500_000, "1.00B"),
            (3_029_799_624, "3.03B"),
            (9_994_999_999, "9.99B"),
            (9_995_000_000, "10.0B"),
            (12_340_000_000, "12.3B"),
            (1_200_000_000_000, "1.20T"),
            (u64::MAX, "18446744T"),
        ] {
            assert_eq!(count(number), text, "{number}");
        }
    }

    #[test]
    fn a_duration_is_in_seconds_or_has_its_two_largest_units() {
        for (milliseconds, text) in [
            (0, "0s"),
            (1, "<0.01s"),
            (4, "<0.01s"),
            (5, "0.01s"),
            (20, "0.02s"),
            (500, "0.50s"),
            (2_340, "2.34s"),
            (9_994, "9.99s"),
            (9_995, "10.0s"),
            (19_500, "19.5s"),
            (59_949, "59.9s"),
            (59_950, "1m 0s"),
            (186_000, "3m 6s"),
            (3_085_000, "51m 25s"),
            (3_480_000, "58m 0s"),
            (3_599_499, "59m 59s"),
            (3_599_500, "1h 0m"),
            (4_020_000, "1h 7m"),
            (7_199_000, "1h 59m"),
            (11_760_000, "3h 16m"),
            (420_060_000, "116h 41m"),
        ] {
            assert_eq!(duration(milliseconds), text, "{milliseconds}");
        }
    }

    #[test]
    fn an_exact_duration_has_every_unit_down_to_the_millisecond() {
        for (milliseconds, text) in [
            (0, "0.000s"),
            (999, "0.999s"),
            (47_213, "47.213s"),
            (60_000, "1m 0.000s"),
            (3_599_999, "59m 59.999s"),
            (445_503_004, "123h 45m 3.004s"),
            (3_600_000_000, "1,000h 0m 0.000s"),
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
        for (bytes, text) in [
            (0, "0 B"),
            (112, "112 B"),
            (999, "999 B"),
            (1_000, "1.0 KB"),
            (2_600, "2.6 KB"),
            (9_949, "9.9 KB"),
            (9_950, "10 KB"),
            (18_000, "18 KB"),
            (333_000, "333 KB"),
            (999_499, "999 KB"),
            (999_500, "1.0 MB"),
            (1_400_000, "1.4 MB"),
            (412_000_000, "412 MB"),
            (3_500_000_000, "3.5 GB"),
        ] {
            assert_eq!(size(bytes), text, "{bytes}");
        }
    }
}
