use crate::{
    compare::{Compared, Comparison, Measure},
    import::Skipped,
};

/// Why one model of one session fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// More was computed than recorded.
    Exceeds {
        measure: Measure,
        computed: i128,
        recorded: i128,
    },
    /// The recorded usage has another cost at Lustrum's prices, or none.
    Price { ours: Option<i128>, recorded: i128 },
}

/// The largest part of all recorded usage, in thousandths, that may be missing from the computed usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortfallLimit {
    pub measure: Measure,
    pub thousandths: i128,
}

pub const SHORTFALL_LIMITS: [ShortfallLimit; 2] = [
    ShortfallLimit {
        measure: Measure::Output,
        thousandths: 16,
    },
    ShortfallLimit {
        measure: Measure::CacheRead,
        thousandths: 51,
    },
];

impl ShortfallLimit {
    pub fn is_met(&self, comparison: &Comparison) -> bool {
        let (missing, recorded) = shortfall(&comparison.compared, self.measure);
        missing * 1000 <= recorded * self.thousandths
    }
}

/// What is missing from the computed usage of each model of each session, and everything recorded. Where more was
/// computed than recorded, that makes up for nothing elsewhere.
pub fn shortfall<'a>(compared: impl IntoIterator<Item = &'a Compared>, measure: Measure) -> (i128, i128) {
    let numbers = compared.into_iter().filter_map(|compared| compared.numbers(measure));
    numbers.fold((0, 0), |(missing, all), (computed, recorded)| {
        (missing + (recorded - computed).max(0), all + recorded)
    })
}

pub fn sum<'a>(compared: impl IntoIterator<Item = &'a Compared>, measure: Measure) -> (i128, i128) {
    let numbers = compared.into_iter().filter_map(|compared| compared.numbers(measure));
    numbers.fold((0, 0), |(computed, recorded), one| (computed + one.0, recorded + one.1))
}

pub fn faults(compared: &Compared) -> impl Iterator<Item = Fault> {
    let exceeding = Measure::ALL.into_iter().filter_map(|measure| {
        let (computed, recorded) = compared.numbers(measure)?;
        (computed * 100 > recorded * 101).then_some(Fault::Exceeds {
            measure,
            computed,
            recorded,
        })
    });
    let ours = compared.recorded_usage_cost;
    let price = compared
        .cost_of_usage()
        .filter(|recorded| ours.is_none_or(|ours| (ours - recorded).abs() * 1000 > recorded * 5))
        .map(|recorded| Fault::Price { ours, recorded });
    exceeding.chain(price)
}

/// Whether at most one in ten of the sessions with a recorded total are left out because it isn't current.
pub fn are_enough_current(comparison: &Comparison) -> bool {
    comparison.outdated * 10 <= comparison.with_total()
}

pub fn is_everything_read(skipped: &Skipped) -> bool {
    (skipped.files, skipped.lines) == (0, 0)
}

/// Nothing to compare proves nothing, so it doesn't count as meeting them.
pub fn are_met(comparison: &Comparison, skipped: &Skipped) -> bool {
    are_enough_current(comparison)
        && is_everything_read(skipped)
        && !comparison.compared.is_empty()
        && comparison
            .compared
            .iter()
            .all(|compared| faults(compared).next().is_none())
        && SHORTFALL_LIMITS.iter().all(|limit| limit.is_met(comparison))
}
