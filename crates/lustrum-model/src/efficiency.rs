use serde::{Deserialize, Serialize};

use crate::{
    BucketSize, Filter, Finding, FirstOf, Period, Project, Rule, SessionKey, ThreadId, Timestamp, Tokens, Tool, report,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EfficiencyRequest {
    pub filter: Filter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Efficiency {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    pub bucket_size: BucketSize,
    /// In order, including those in which nothing happened.
    pub buckets: Vec<EfficiencyBucket>,
    pub compactions: Compactions,
    /// What was inefficient in the sessions that count under the filter, for each rule in the order of [`Rule::ALL`]. Each
    /// session is judged as a whole, and has the same findings as when it is asked for by itself. Those that ended before
    /// the period or began after it are left out, and so are those with nothing involved that passes the rest of the
    /// filter.
    pub by_rule: Vec<RuleFindings>,
    /// How many sessions have a finding. One can have those of several rules.
    pub sessions_with_findings: u64,
    /// Each tool that a listed finding names, in the order of their names.
    pub tools: Vec<Tool>,
    /// Each session of the findings and compactions that are listed, in the order of their keys.
    pub sessions: Vec<NamedSession>,
}

impl Efficiency {
    /// Those of all rules in the order of [`Finding::compare`]. Lists no more than each rule does by itself, because the
    /// next one could be missing from its rule's list.
    pub fn findings(&self) -> FirstOf<&Finding> {
        let mut first: Vec<_> = self
            .by_rule
            .iter()
            .flat_map(|of_rule| &of_rule.findings.first)
            .collect();
        first.sort_by(|one, other| one.compare(other));
        first.truncate(FirstOf::<Finding>::MOST);
        FirstOf {
            total: self.by_rule.iter().map(|of_rule| of_rule.findings.total).sum(),
            first,
        }
    }
}

/// Every number is of all findings of the rule, listed or not. Each counts as a whole, with what is outside the period or
/// doesn't pass the filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleFindings {
    pub rule: Rule,
    /// In the order of [`Finding::compare`].
    pub findings: FirstOf<Finding>,
    pub sessions: u64,
    /// `None` if the rule can't tell what could have been saved.
    pub avoidable: Option<Avoidable>,
}

impl RuleFindings {
    pub fn none(rule: Rule) -> Self {
        Self {
            rule,
            findings: FirstOf::new([].into_iter()),
            sessions: 0,
            avoidable: rule.has_cost().then(Avoidable::default),
        }
    }
}

/// The most that could have been saved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Avoidable {
    /// Of those whose prices are known.
    pub nanodollars: u64,
    /// How many findings aren't in the sum, because a price isn't known.
    pub unpriced_findings: u64,
}

/// Those of the period that pass the filter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compactions {
    pub total: u64,
    /// Always the size at one of them, never one between two. `None` if no size is known.
    pub median_tokens_before: Option<u64>,
    /// In the order of time.
    pub latest: Vec<SessionCompaction>,
}

impl Compactions {
    pub const MOST: usize = 1_000;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCompaction {
    pub session: SessionKey,
    pub thread: ThreadId,
    /// The agent's own ID for it.
    pub id: String,
    pub occurred_at: Timestamp,
    pub triggered_by: Option<String>,
    pub tokens_before: Option<u64>,
    pub tokens_after: Option<u64>,
}

/// What a person knows a session by, as in its own answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedSession {
    pub session: SessionKey,
    pub title: Option<String>,
    pub project: Option<Project>,
    /// Those that the listed findings, compactions or calls are of or involve, in the order of their IDs.
    pub subagents: Vec<NamedSubagent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedSubagent {
    /// As in [`ThreadId::Subagent`](crate::ThreadId::Subagent).
    pub id: String,
    /// `None` if it isn't known.
    pub subagent_type: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EfficiencyBucket {
    pub starts_at: Timestamp,
    /// Shows the cache hit rate.
    pub tokens: Tokens,
    /// Of the calls that started in the bucket, as is `failed_tool_calls`.
    pub succeeded_tool_calls: u64,
    pub failed_tool_calls: u64,
}

impl EfficiencyBucket {
    /// `None` if no call ran and finished.
    pub fn failure_rate(&self) -> Option<f64> {
        report::failure_rate(self.succeeded_tool_calls, self.failed_tool_calls)
    }
}
