use lustrum_format::{exact_count, money_with_cents};

const NANODOLLARS_PER_CENT: u128 = 10_000_000;
const NANODOLLARS_PER_DOLLAR: u128 = 100 * NANODOLLARS_PER_CENT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale {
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
                    distance,
                    count: highest.div_ceil(distance),
                };
            }
            tenth *= 10;
        }
    }

    pub fn amounts(&self) -> impl Iterator<Item = u64> + use<> {
        let distance = self.distance;
        (0..=self.count).map(move |number| u64::try_from(number * distance).unwrap_or(u64::MAX))
    }

    pub fn share(&self, amount: u64) -> f64 {
        let top = self.distance * self.count;
        if top == 0 { 0.0 } else { amount as f64 / top as f64 }
    }
}

pub fn round_money(nanodollars: u64) -> String {
    if u128::from(nanodollars).is_multiple_of(NANODOLLARS_PER_DOLLAR) {
        format!("${}", exact_count(nanodollars / NANODOLLARS_PER_DOLLAR as u64))
    } else {
        money_with_cents(nanodollars)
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
    }
}
