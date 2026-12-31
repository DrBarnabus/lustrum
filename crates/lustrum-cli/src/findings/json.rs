//! What `findings --json` prints. It is converted from the model's types, so that a change to the protocol doesn't
//! change it by itself.
//!
//! Dates are local to `time_zone`, and times are in UTC, as RFC 3339.

use lustrum_model::{self as model, SessionKey, ThreadId, ToolKind};
use serde::Serialize;

use crate::{
    filters::Chosen,
    finding::{Findings, Session},
    project::Project,
    selection::Selection,
    spent,
};

const COST_BASIS: &str = "api_equivalent";

#[derive(Debug, Serialize)]
pub struct Report {
    #[serde(flatten)]
    pub selected: Selected,
    /// The session that was asked for, or `None` under a filter.
    pub session: Option<Session>,
    /// `false` if the latest calls of the session may be missing, and `None` unless one session was asked for.
    pub is_synced: Option<bool>,
    pub cost_basis: &'static str,
    /// Those of the findings that are listed, each once, in the order of the first finding of each. The one that was
    /// asked for is there even without a finding.
    pub sessions: Vec<NamedSession>,
    /// Of each rule that found something, listed or not. `None` for a session that was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by_rule: Option<Vec<OfRule>>,
    #[serde(flatten)]
    pub findings: Findings,
    /// Whether there was no usage at all in what was asked about.
    #[serde(skip)]
    pub has_nothing_recorded: bool,
}

#[derive(Debug, Serialize)]
pub struct NamedSession {
    #[serde(flatten)]
    pub session: Session,
    pub title: Option<String>,
    pub project: Option<Project>,
}

/// What the findings of a rule add up to. Each counts as a whole, with what is outside the period or the filter.
#[derive(Debug, PartialEq, Serialize)]
pub struct OfRule {
    pub rule: &'static str,
    pub findings: u64,
    /// How many have one. A session can count for several rules.
    pub sessions: u64,
    /// The most that could have been saved. `None` if the rule has no cost, or if no price is known.
    pub max_avoidable_cost_usd: Option<f64>,
    /// How many findings aren't in the cost, because a price isn't known. `None` if the rule has no cost.
    pub unpriced_findings: Option<u64>,
    #[serde(skip)]
    pub avoidable_nanodollars: Option<u64>,
}

impl OfRule {
    pub fn of(found: &model::RuleFindings) -> Self {
        let findings = found.findings.total;
        let avoidable_nanodollars = found
            .avoidable
            .filter(|avoidable| avoidable.unpriced_findings < findings)
            .map(|avoidable| avoidable.nanodollars);
        Self {
            rule: found.rule.name(),
            findings,
            sessions: found.sessions,
            max_avoidable_cost_usd: avoidable_nanodollars.map(|nanodollars| spent::dollars(nanodollars as f64)),
            unpriced_findings: found.avoidable.map(|avoidable| avoidable.unpriced_findings),
            avoidable_nanodollars,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Selected {
    Filter(Box<Selection>),
    /// It has no period and no filter, which are written as `null`.
    Session {
        period: (),
        time_zone: String,
        filter: (),
        is_importing: bool,
    },
}

impl Report {
    pub fn of_filter(efficiency: model::Efficiency, chosen: Chosen, is_importing: bool, limit: usize) -> Self {
        let model::FirstOf { total, first } = efficiency.findings();
        let findings = model::FirstOf {
            total,
            first: first.into_iter().cloned().collect(),
        };
        let with_findings = efficiency.by_rule.iter().filter(|of_rule| of_rule.findings.total > 0);
        let by_rule = with_findings.map(OfRule::of).collect();
        let model::Efficiency {
            period,
            buckets,
            compactions,
            tools,
            sessions,
            ..
        } = efficiency;
        let has_usage = buckets
            .iter()
            .any(|bucket| bucket.tokens.total() > 0 || bucket.succeeded_tool_calls > 0 || bucket.failed_tool_calls > 0);
        let has_nothing_recorded = !has_usage && compactions.total == 0 && findings.total == 0;
        let named = |key: &SessionKey| sessions.iter().find(|named| named.session == *key);
        let is_shell = |name: &str| {
            tools
                .iter()
                .any(|tool| tool.name == name && tool.kind == ToolKind::Shell)
        };
        let mut findings = Findings::new(findings, limit, is_shell, |session, thread| {
            let ThreadId::Subagent(id) = thread else {
                return None;
            };
            let subagent = named(session)?.subagents.iter().find(|subagent| subagent.id == *id);
            subagent.and_then(|subagent| subagent.subagent_type.clone())
        });
        findings.name_sessions();
        let listed = findings
            .session_keys()
            .into_iter()
            .map(|key| {
                let named = named(key);
                NamedSession {
                    session: Session {
                        agent_type: key.agent_type.clone(),
                        id: key.id.clone(),
                    },
                    title: named.and_then(|named| named.title.clone()),
                    project: named.and_then(|named| named.project.as_ref()).map(Project::of),
                }
            })
            .collect();
        Self {
            selected: Selected::Filter(Box::new(Selection::new(chosen, period, is_importing))),
            session: None,
            is_synced: None,
            cost_basis: COST_BASIS,
            sessions: listed,
            by_rule: Some(by_rule),
            findings,
            has_nothing_recorded,
        }
    }

    pub fn of_session(detail: model::SessionDetail, time_zone: String, is_importing: bool, limit: usize) -> Self {
        let model::SessionDetail {
            summary,
            is_synced,
            tools,
            threads,
            findings,
            ..
        } = detail;
        let kind_of = |id: &ThreadId| {
            let found = threads.iter().find(|thread| thread.thread == *id);
            found.and_then(|thread| thread.subagent_type.clone())
        };
        let is_shell = |name: &str| {
            tools
                .iter()
                .any(|row| row.tool.name == name && row.tool.kind == ToolKind::Shell)
        };
        let mut findings = Findings::new(findings, limit, is_shell, |_, thread| kind_of(thread));
        findings.name_sessions();
        let session = Session {
            agent_type: summary.session.agent_type,
            id: summary.session.id,
        };
        let named = NamedSession {
            session: session.clone(),
            title: summary.title,
            project: summary.project.as_ref().map(Project::of),
        };
        Self {
            selected: Selected::Session {
                period: (),
                time_zone,
                filter: (),
                is_importing,
            },
            session: Some(session),
            is_synced,
            cost_basis: COST_BASIS,
            sessions: vec![named],
            by_rule: None,
            findings,
            has_nothing_recorded: false,
        }
    }

    /// Whether nothing at all matched.
    pub fn is_empty(&self) -> bool {
        self.has_nothing_recorded
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{
        BucketSize, Compactions, DateRange, Efficiency, EfficiencyBucket, Evidence, Filter, Finding, FirstOf, Rule,
        RuleFindings, Tokens,
    };

    use super::*;

    fn is_empty(buckets: Vec<EfficiencyBucket>, compactions: u64, findings: Vec<Finding>) -> bool {
        let efficiency = Efficiency {
            period: None,
            bucket_size: BucketSize::Day,
            buckets,
            compactions: Compactions {
                total: compactions,
                ..Compactions::default()
            },
            by_rule: vec![RuleFindings {
                findings: FirstOf::new(findings.into_iter()),
                ..RuleFindings::none(Rule::ContextPressure)
            }],
            sessions_with_findings: 0,
            tools: Vec::new(),
            sessions: Vec::new(),
        };
        let chosen = Chosen {
            filter: Filter::new("UTC", DateRange::default()),
            projects: Vec::new(),
            worktrees: Vec::new(),
            notes: Vec::new(),
        };
        Report::of_filter(efficiency, chosen, false, 10).is_empty()
    }

    #[test]
    fn whatever_was_recorded_matched_even_without_a_finding() {
        let nothing = EfficiencyBucket {
            starts_at: 0,
            tokens: Tokens::default(),
            succeeded_tool_calls: 0,
            failed_tool_calls: 0,
        };
        assert!(is_empty(Vec::new(), 0, Vec::new()));
        assert!(is_empty(vec![nothing; 2], 0, Vec::new()));
        assert!(!is_empty(vec![nothing; 2], 1, Vec::new()));

        let tokens = Tokens {
            output: 1,
            ..Tokens::default()
        };
        for something in [
            EfficiencyBucket { tokens, ..nothing },
            EfficiencyBucket {
                succeeded_tool_calls: 1,
                ..nothing
            },
            EfficiencyBucket {
                failed_tool_calls: 1,
                ..nothing
            },
        ] {
            assert!(!is_empty(vec![nothing, something], 0, Vec::new()), "{something:?}");
        }
        let finding = Finding {
            session: SessionKey {
                agent_type: "made-up".to_owned(),
                id: "session".to_owned(),
            },
            thread: None,
            evidence: Evidence::ContextPressure {
                compactions: 2,
                in_subagents: 0,
                largest_tokens_before: None,
            },
            first_at: 0,
            last_at: 0,
            involved: Vec::new(),
            avoidable_nanodollars: None,
        };
        assert!(!is_empty(vec![nothing], 0, vec![finding]));
    }
}
