use std::iter;

use lustrum_format::{exact_count, money_with_cents};

const NANODOLLARS_PER_CENT: u128 = 10_000_000;
const NANODOLLARS_PER_DOLLAR: u128 = 100 * NANODOLLARS_PER_CENT;

/// Shares are counted in billionths, so that hardly two different ones are equal.
pub const PERCENT: u64 = 10_000_000;

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
/// Twice each is a round time too.
const ROUND_TIMES: [u64; 26] = [
    10,
    20,
    50,
    100,
    200,
    500,
    SECOND,
    2 * SECOND,
    3 * SECOND,
    5 * SECOND,
    10 * SECOND,
    15 * SECOND,
    20 * SECOND,
    30 * SECOND,
    MINUTE,
    2 * MINUTE,
    3 * MINUTE,
    5 * MINUTE,
    10 * MINUTE,
    15 * MINUTE,
    30 * MINUTE,
    HOUR,
    2 * HOUR,
    3 * HOUR,
    6 * HOUR,
    12 * HOUR,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
    start: u128,
    distance: u128,
    count: u128,
}

impl Scale {
    pub fn of_money(highest: u64) -> Self {
        Self::new(highest, 3, NANODOLLARS_PER_CENT)
    }

    pub fn of_counts(highest: u64) -> Self {
        Self::new(highest, 2, 1)
    }

    pub fn of_shares(highest: u64) -> Self {
        Self::new(highest, 2, u128::from(PERCENT / 10))
    }

    /// Up to 100%, from the highest of a few round shares that all of them are above.
    pub fn of_high_shares(lowest: Option<u64>) -> Self {
        let starts = [90, 80, 50].map(|percent| percent * PERCENT);
        let start = starts
            .into_iter()
            .find(|start| lowest.is_some_and(|lowest| *start < lowest));
        let start = start.unwrap_or(0);
        Self {
            start: start.into(),
            distance: u128::from(100 * PERCENT - start) / 2,
            count: 2,
        }
    }

    /// In milliseconds.
    pub fn of_times(highest: u64) -> Self {
        let days = iter::successors(Some(DAY), |time| time.checked_mul(2));
        let distance = ROUND_TIMES
            .into_iter()
            .chain(days)
            .find(|time| highest.div_ceil(2) <= *time);
        let distance = distance.unwrap_or(u64::MAX);
        Self {
            start: 0,
            distance: distance.into(),
            count: highest.div_ceil(distance).into(),
        }
    }

    fn new(highest: u64, most: u128, least_distance: u128) -> Self {
        const ROUND: [u128; 6] = [10, 20, 25, 30, 40, 50];
        let highest = u128::from(highest);
        let mut tenth = 1;
        loop {
            // The distances are tenfold, so that 2.5 is among them.
            let distances = ROUND.map(|round| round * tenth);
            let found = distances
                .into_iter()
                .filter(|distance| distance.is_multiple_of(10 * least_distance))
                .map(|distance| distance / 10)
                .find(|distance| highest <= most * distance);
            if let Some(distance) = found {
                return Self {
                    start: 0,
                    distance,
                    count: highest.div_ceil(distance),
                };
            }
            tenth *= 10;
        }
    }

    pub fn amounts(&self) -> impl Iterator<Item = u64> + use<> {
        let Self { start, distance, count } = *self;
        (0..=count).map(move |number| u64::try_from(start + number * distance).unwrap_or(u64::MAX))
    }

    pub fn share(&self, amount: u64) -> f64 {
        let height = self.distance * self.count;
        if height == 0 {
            0.0
        } else {
            (amount as f64 - self.start as f64) / height as f64
        }
    }
}

pub fn round_money(nanodollars: u64) -> String {
    if u128::from(nanodollars).is_multiple_of(NANODOLLARS_PER_DOLLAR) {
        format!("${}", exact_count(nanodollars / NANODOLLARS_PER_DOLLAR as u64))
    } else {
        money_with_cents(nanodollars)
    }
}

pub fn round_share(billionths: u64) -> String {
    format!("{}%", billionths as f64 / PERCENT as f64)
}

/// In its largest unit, of which there is a whole number unless it is less than a second.
pub fn round_time(milliseconds: u64) -> String {
    match milliseconds {
        0..SECOND => format!("{}s", milliseconds as f64 / SECOND as f64),
        SECOND..MINUTE => format!("{}s", milliseconds / SECOND),
        MINUTE..HOUR => format!("{}m", milliseconds / MINUTE),
        _ => format!("{}h", exact_count(milliseconds / HOUR)),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const CENT: u64 = NANODOLLARS_PER_CENT as u64;

    fn money(cents: f64) -> Vec<String> {
        let scale = Scale::of_money((cents * CENT as f64) as u64);
        scale.amounts().map(round_money).collect()
    }

    #[test]
    fn money_is_in_round_steps() {
        for (cents, amounts) in [
            (0.0, &["$0"][..]),
            (0.001, &["$0", "$0.01"]),
            (3.0, &["$0", "$0.01", "$0.02", "$0.03"]),
            (7.0, &["$0", "$0.03", "$0.06", "$0.09"]),
            (74.0, &["$0", "$0.25", "$0.50", "$0.75"]),
            (290.0, &["$0", "$1", "$2", "$3"]),
            (740.0, &["$0", "$2.50", "$5", "$7.50"]),
            (4_100.0, &["$0", "$20", "$40", "$60"]),
            (10_412.0, &["$0", "$40", "$80", "$120"]),
            (12_000.0, &["$0", "$40", "$80", "$120"]),
            (12_001.0, &["$0", "$50", "$100", "$150"]),
            (1_000_000.0, &["$0", "$4,000", "$8,000", "$12,000"]),
        ] {
            assert_eq!(money(cents), amounts, "{cents}");
        }
    }

    #[test]
    fn counts_are_whole() {
        for (highest, amounts) in [
            (0, &[0][..]),
            (1, &[0, 1]),
            (2, &[0, 1, 2]),
            (3, &[0, 2, 4]),
            (5, &[0, 3, 6]),
            (7, &[0, 4, 8]),
            (11, &[0, 10, 20]),
            (45, &[0, 25, 50]),
        ] {
            assert_eq!(
                Scale::of_counts(highest).amounts().collect::<Vec<_>>(),
                amounts,
                "{highest}"
            );
        }
    }

    #[test]
    fn shares_are_in_round_steps_from_zero() {
        for (percent, labels) in [
            (0.0, &["0%"][..]),
            (0.01, &["0%", "0.1%"]),
            (0.3, &["0%", "0.2%", "0.4%"]),
            (3.6, &["0%", "2%", "4%"]),
            (4.7, &["0%", "2.5%", "5%"]),
            (51.0, &["0%", "30%", "60%"]),
            (100.0, &["0%", "50%", "100%"]),
        ] {
            let scale = Scale::of_shares((percent * PERCENT as f64) as u64);
            let written: Vec<_> = scale.amounts().map(round_share).collect();
            assert_eq!(written, labels, "{percent}");
        }
    }

    #[test]
    fn a_high_share_is_measured_from_where_the_scale_starts() {
        let scale = Scale::of_high_shares(Some(846 * PERCENT / 10));
        assert!((scale.share(90 * PERCENT) - 0.5).abs() < 1e-9);
        assert_eq!((scale.share(80 * PERCENT), scale.share(100 * PERCENT)), (0.0, 1.0));
        let unknown = Scale::of_high_shares(None);
        assert_eq!(unknown.amounts().next(), Some(0));
    }

    #[test]
    fn times_are_in_round_steps_of_their_largest_unit() {
        for (milliseconds, labels) in [
            (0, &["0s"][..]),
            (3, &["0s", "0.01s"]),
            (310, &["0s", "0.2s", "0.4s"]),
            (1000, &["0s", "0.5s", "1s"]),
            (42_600, &["0s", "30s", "1m"]),
            (90_000, &["0s", "1m", "2m"]),
            (1_526_000, &["0s", "15m", "30m"]),
            (3_600_000, &["0s", "30m", "1h"]),
            (90_000_000, &["0s", "24h", "48h"]),
            (300_000_000, &["0s", "48h", "96h"]),
        ] {
            let written: Vec<_> = Scale::of_times(milliseconds).amounts().map(round_time).collect();
            assert_eq!(written, labels, "{milliseconds}");
        }
    }

    #[test]
    fn a_label_of_a_time_is_exact_and_no_shorter_step_is_passed_over() {
        let written = |label: &str| {
            let (number, unit) = label.split_at(label.len() - 1);
            let unit = match unit {
                "s" => SECOND,
                "m" => MINUTE,
                "h" => HOUR,
                other => panic!("{other} is no unit"),
            };
            number.replace(',', "").parse::<f64>().unwrap() * unit as f64
        };
        let many = iter::successors(Some(1_u64), |time| Some(time + time.div_ceil(10)));
        let many = many.take_while(|time| *time < 1000 * DAY);
        // So that each step is taken at least once.
        for longest in ROUND_TIMES.map(|time| 2 * time).into_iter().chain(many) {
            for amount in Scale::of_times(longest).amounts() {
                let label = round_time(amount);
                let is_exact = (written(&label) - amount as f64).abs() < 1e-6;
                assert!(is_exact, "{label} for {amount} of {longest}");
            }
        }
        assert!(ROUND_TIMES.is_sorted(), "the first that is long enough is taken");
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn the_highest_bar_fits_and_uses_most_of_the_height(highest in 1_u64..) {
            for (scale, least) in [(Scale::of_money(highest), 3 * CENT), (Scale::of_counts(highest), 2)] {
                let share = scale.share(highest);
                prop_assert!(share <= 1.0);
                prop_assert!(share > 0.49 || highest < least, "{share}");
                prop_assert!(scale.amounts().count() <= 4);
            }
        }

        #[test]
        fn the_longest_time_fits_and_uses_a_good_part_of_the_height(longest in 10_u64..u64::MAX / 4) {
            let scale = Scale::of_times(longest);
            let share = scale.share(longest);
            prop_assert!(share <= 1.0);
            prop_assert!(share > 0.39, "{share}");
            prop_assert!(scale.amounts().count() <= 3);
        }
    }
}
