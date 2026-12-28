//! What `findings --json` prints. It is converted from the model's types, so that a change to the protocol doesn't
//! change it by itself.
//!
//! Dates are local to `time_zone`, and times are in UTC, as RFC 3339.

use lustrum_model::{self as model, SessionKey, ThreadId};
use serde::Serialize;

use crate::{
    filters::Chosen,
    finding::{Findings, Session},
    project::Project,
    selection::Selection,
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
        let model::Efficiency {
            period,
            bucket_size: _,
            buckets,
            findings,
            sessions,
        } = efficiency;
        let has_usage = buckets.iter().any(|bucket| {
            bucket.tokens.total() > 0
                || bucket.compactions > 0
                || bucket.succeeded_tool_calls > 0
                || bucket.failed_tool_calls > 0
        });
        let has_nothing_recorded = !has_usage && findings.total == 0;
        let named = |key: &SessionKey| sessions.iter().find(|named| named.session == *key);
        let mut findings = Findings::new(findings, limit, |session, thread| {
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
            findings,
            has_nothing_recorded,
        }
    }

    pub fn of_session(detail: model::SessionDetail, time_zone: String, is_importing: bool, limit: usize) -> Self {
        let model::SessionDetail {
            summary,
            is_synced,
            threads,
            findings,
            ..
        } = detail;
        let kind_of = |id: &ThreadId| {
            let found = threads.iter().find(|thread| thread.thread == *id);
            found.and_then(|thread| thread.subagent_type.clone())
        };
        let mut findings = Findings::new(findings, limit, |_, thread| kind_of(thread));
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
            findings,
            has_nothing_recorded: false,
        }
    }

    /// Whether nothing at all matched.
    pub fn is_empty(&self) -> bool {
        self.has_nothing_recorded
    }
}
