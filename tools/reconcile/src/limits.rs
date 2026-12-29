use lustrum_model::Measure;
use lustrum_store::comparison::{Subject, excess};

use crate::{
    compare::{Compared, Comparison},
    import::Skipped,
};

/// What no single model or session may break.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// No model of a session may be computed over 1% above what was recorded.
    Excess,
    /// The recorded usage at Lustrum's prices must be within 0.5% of the recorded cost.
    Price,
    /// A session run through the SDK must be equal on every measure, apart from Haiku, whose requests for the
    /// client aren't always written to a file.
    SdkSession,
    /// An interactive session may lack as many cache reads as its main thread's context held whenever it finished.
    CacheRead,
    /// A session may lack 8% of its cache writes.
    CacheWrite,
    /// A model that wrote nothing on the main thread may lack no cache writes.
    CacheWriteOfSubagents,
}

/// One case that breaks a limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault<'a> {
    pub limit: Limit,
    /// Which of the compared sessions it is in, counted from 1.
    pub session: usize,
    /// `None` for all models of the session together.
    pub subject: Option<&'a Subject>,
    pub measure: Measure,
    pub recorded: i128,
    /// `None` if a price is missing.
    pub ours: Option<i128>,
    /// By how much it breaks the limit, rounded up, or `None` if a price is missing.
    pub beyond: Option<i128>,
}

/// A part of what was recorded, in thousandths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share(i128);

pub const CACHE_WRITES_OVERALL: Share = Share(10);
pub const CACHE_WRITES_IN_A_SESSION: Share = Share(80);
pub const OUTPUT_OVERALL: Share = Share(10);
const PRICE_DIFFERENCE: Share = Share(5);

impl Share {
    pub fn percent(self) -> f64 {
        self.0 as f64 / 10.0
    }

    /// By how much `part` is more than this share of `whole`, rounded up, or `None` if it isn't.
    fn beyond(self, part: i128, whole: i128) -> Option<i128> {
        let thousandths = part * 1000 - whole * self.0;
        (thousandths > 0).then_some((thousandths + 999) / 1000)
    }
}

/// What is missing from the computed usage, and everything recorded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shortfall {
    pub missing: i128,
    pub recorded: i128,
}

impl Shortfall {
    /// Where more was computed than recorded, that makes up for nothing elsewhere.
    pub fn of<'a>(compared: impl IntoIterator<Item = &'a Compared>, measure: Measure) -> Self {
        let numbers = compared.into_iter().filter_map(|compared| compared.numbers(measure));
        numbers.fold(Self::default(), |sum, (computed, recorded)| Self {
            missing: sum.missing + (recorded - computed).max(0),
            recorded: sum.recorded + recorded,
        })
    }

    pub fn is_within(self, share: Share) -> bool {
        share.beyond(self.missing, self.recorded).is_none()
    }
}

pub fn sum<'a>(compared: impl IntoIterator<Item = &'a Compared>, measure: Measure) -> (i128, i128) {
    let numbers = compared.into_iter().filter_map(|compared| compared.numbers(measure));
    numbers.fold((0, 0), |(computed, recorded), one| (computed + one.0, recorded + one.1))
}

pub fn output_shortfall(comparison: &Comparison, of_haiku: bool) -> Shortfall {
    let models = comparison.models().filter(|one| is_haiku(&one.subject) == of_haiku);
    Shortfall::of(models, Measure::Output)
}

fn is_haiku(subject: &Subject) -> bool {
    matches!(subject, Subject::Model(name) if name.contains("haiku"))
}

pub fn faults(comparison: &Comparison) -> Vec<Fault<'_>> {
    let mut faults = Vec::new();
    for (session, compared) in (1..).zip(&comparison.compared) {
        for one in &compared.models {
            faults.extend(faults_of_model(session, compared.is_sdk, one));
        }
        let mut check = |limit, measure, beyond: fn(Shortfall, i128) -> Option<i128>| {
            let shortfall = Shortfall::of(&compared.models, measure);
            let (computed, recorded) = sum(&compared.models, measure);
            faults.extend(beyond(shortfall, compared.finished_context).map(|beyond| Fault {
                limit,
                session,
                subject: None,
                measure,
                recorded,
                ours: Some(computed),
                beyond: Some(beyond),
            }));
        };
        if !compared.is_sdk {
            check(Limit::CacheRead, Measure::CacheRead, |shortfall, finished_context| {
                Some(shortfall.missing - finished_context).filter(|beyond| *beyond > 0)
            });
        }
        check(Limit::CacheWrite, Measure::CacheWrite, |shortfall, _| {
            CACHE_WRITES_IN_A_SESSION.beyond(shortfall.missing, shortfall.recorded)
        });
    }
    faults
}

fn faults_of_model(session: usize, is_sdk: bool, compared: &Compared) -> Vec<Fault<'_>> {
    let fault = |limit, measure, recorded, ours, beyond| Fault {
        limit,
        session,
        subject: Some(&compared.subject),
        measure,
        recorded,
        ours,
        beyond,
    };
    let mut faults = Vec::new();
    for measure in Measure::ALL {
        let Some((computed, recorded)) = compared.numbers(measure) else {
            continue;
        };
        if let Some(beyond) = excess(computed, recorded) {
            faults.push(fault(Limit::Excess, measure, recorded, Some(computed), Some(beyond)));
        }
        if is_sdk && !is_haiku(&compared.subject) && computed != recorded {
            let difference = (computed - recorded).abs();
            faults.push(fault(
                Limit::SdkSession,
                measure,
                recorded,
                Some(computed),
                Some(difference),
            ));
        }
        let is_unexplained = measure == Measure::CacheWrite && !compared.is_on_main_thread && computed < recorded;
        if is_unexplained {
            let missing = Some(recorded - computed);
            faults.push(fault(
                Limit::CacheWriteOfSubagents,
                measure,
                recorded,
                Some(computed),
                missing,
            ));
        }
    }
    if let Some(recorded) = compared.cost_of_usage() {
        let ours = compared.recorded_usage_cost;
        let beyond = ours.map(|ours| PRICE_DIFFERENCE.beyond((ours - recorded).abs(), recorded));
        if beyond != Some(None) {
            faults.push(fault(
                Limit::Price,
                Measure::CostNanodollars,
                recorded,
                ours,
                beyond.flatten(),
            ));
        }
    }
    faults
}

/// Whether at most one in ten of the sessions with a recorded total are left out because it doesn't cover all of them.
pub fn are_enough_covered(comparison: &Comparison) -> bool {
    (comparison.outdated + comparison.partial) * 10 <= comparison.with_total()
}

pub fn is_everything_read(skipped: &Skipped) -> bool {
    (skipped.files, skipped.lines) == (0, 0)
}

/// Nothing to compare proves nothing, so it doesn't count as meeting them.
pub fn are_met(comparison: &Comparison, skipped: &Skipped) -> bool {
    are_enough_covered(comparison)
        && is_everything_read(skipped)
        && comparison.models().next().is_some()
        && faults(comparison).is_empty()
        && Shortfall::of(comparison.models(), Measure::CacheWrite).is_within(CACHE_WRITES_OVERALL)
        && output_shortfall(comparison, false).is_within(OUTPUT_OVERALL)
}
