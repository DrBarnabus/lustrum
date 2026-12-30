use serde::{Deserialize, Serialize};

use crate::{Filter, Group, Outcome, Period, Tool, ToolCallDetail, Totals, share};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRequest {
    pub filter: Filter,
    pub by: Dimension,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    Day,
    Project,
    Branch,
    Model,
    Tool,
    Skill,
    Subagent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Report {
    Usage(UsageReport),
    Tools(ToolReport),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReport {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    pub total: Totals,
    /// Days in order, including those without any usage. Anything else has the highest cost first.
    pub rows: Vec<UsageRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRow {
    pub group: Group,
    pub totals: Totals,
}

/// Has no cost, because one message can call several tools and its cost can't be divided between them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolReport {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    pub total: ToolTotals,
    /// The most calls first.
    pub rows: Vec<ToolRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolRow {
    pub tool: Tool,
    pub totals: ToolTotals,
}

/// `time` and `results` cover the calls that ran and finished, and so leave out denied and unfinished ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTotals {
    /// Every call, whatever became of it.
    pub calls: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub denied: u64,
    /// `None` if there was no such call.
    pub time: Option<ToolTime>,
    /// `None` if there was no such call, or if no result's size is known.
    pub results: Option<ResultSizes>,
}

impl ToolTotals {
    pub const ZERO: Self = Self {
        calls: 0,
        succeeded: 0,
        failed: 0,
        denied: 0,
        time: None,
        results: None,
    };

    pub fn of<'a>(calls: impl IntoIterator<Item = &'a ToolCallDetail>) -> Self {
        let mut totals = Self::ZERO;
        let mut times = Vec::new();
        let mut exact_times = Vec::new();
        for call in calls {
            totals.calls += 1;
            match call.outcome {
                Some(Outcome::Succeeded) => totals.succeeded += 1,
                Some(Outcome::Failed) => totals.failed += 1,
                Some(Outcome::Denied) => totals.denied += 1,
                None => {}
            }
            let Some(elapsed_ms) = call.elapsed_ms() else {
                continue;
            };
            times.push(elapsed_ms);
            if call.has_exact_start {
                exact_times.push(elapsed_ms);
            }
            if let Some(bytes) = call.result_bytes {
                let results = totals.results.get_or_insert(ResultSizes {
                    total_bytes: 0,
                    largest_bytes: 0,
                });
                results.total_bytes = results.total_bytes.saturating_add(bytes);
                results.largest_bytes = results.largest_bytes.max(bytes);
            }
        }
        times.sort_unstable();
        exact_times.sort_unstable();
        totals.time = percentile(&times, 50)
            .zip(percentile(&times, 95))
            .map(|(p50_ms, p95_ms)| ToolTime {
                total_ms: times.iter().fold(0, |total, time| total.saturating_add(*time)),
                p50_ms,
                p95_ms,
                exactly_timed_calls: exact_times.len() as u64,
                exact_p50_ms: percentile(&exact_times, 50),
                exact_p95_ms: percentile(&exact_times, 95),
            });
        totals
    }

    pub fn unfinished(&self) -> u64 {
        self.calls - self.succeeded - self.failed - self.denied
    }

    /// `None` if no call ran and finished.
    pub fn failure_rate(&self) -> Option<f64> {
        failure_rate(self.succeeded, self.failed)
    }
}

/// The smallest value that at least that many hundredths of them don't exceed.
fn percentile(sorted: &[u64], hundredths: usize) -> Option<u64> {
    let rank = (sorted.len() * hundredths).div_ceil(100);
    sorted.get(rank.checked_sub(1)?).copied()
}

pub fn failure_rate(succeeded: u64, failed: u64) -> Option<f64> {
    share(failed, succeeded + failed)
}

/// Each percentile is the time of a real call: the shortest that at least that share of the calls didn't exceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTime {
    pub total_ms: u64,
    pub p50_ms: u64,
    pub p95_ms: u64,
    /// How many of the calls have an exact start. The time of any other may include waiting for permission or for
    /// earlier calls.
    pub exactly_timed_calls: u64,
    /// Of the calls with an exact start alone, or `None` if there is none, as is `exact_p95_ms`.
    pub exact_p50_ms: Option<u64>,
    pub exact_p95_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultSizes {
    pub total_bytes: u64,
    pub largest_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_percentile_is_the_smallest_value_that_enough_do_not_exceed() {
        let up_to = |last: u64| (1..=last).collect::<Vec<_>>();
        for (count, p50, p95) in [(1, 1, 1), (2, 1, 2), (3, 2, 3), (20, 10, 19), (21, 11, 20)] {
            let values = up_to(count);
            assert_eq!(
                (percentile(&values, 50), percentile(&values, 95)),
                (Some(p50), Some(p95))
            );
        }
        assert_eq!(percentile(&[], 50), None);
    }

    #[test]
    fn exactly_timed_calls_have_percentiles_of_their_own() {
        let call = |seconds: i64, has_exact_start| ToolCallDetail {
            id: String::new(),
            tool: "Shell".to_owned(),
            descriptor: None,
            started_at: 0,
            has_exact_start,
            ended_at: Some(seconds * 1000),
            outcome: Some(Outcome::Succeeded),
            input_bytes: None,
            result_bytes: None,
        };
        let calls = [
            call(9, false),
            call(1, true),
            call(8, false),
            call(3, true),
            call(2, true),
        ];
        let time = ToolTotals::of(&calls).time.unwrap();

        assert_eq!((time.p50_ms, time.p95_ms), (3_000, 9_000));
        assert_eq!(time.exactly_timed_calls, 3);
        assert_eq!((time.exact_p50_ms, time.exact_p95_ms), (Some(2_000), Some(3_000)));

        let time = ToolTotals::of(&calls[..1]).time.unwrap();
        assert_eq!(
            (time.exactly_timed_calls, time.exact_p50_ms, time.exact_p95_ms),
            (0, None, None)
        );
    }

    #[test]
    fn a_call_without_any_outcome_is_unfinished() {
        let totals = ToolTotals {
            calls: 10,
            succeeded: 4,
            failed: 2,
            denied: 1,
            ..ToolTotals::ZERO
        };

        assert_eq!(totals.unfinished(), 3);
        assert_eq!(ToolTotals::ZERO.unfinished(), 0);
    }
}
