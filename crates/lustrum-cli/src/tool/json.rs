//! What `tool --json` prints. It is converted from the model's types, so that a change to the protocol doesn't change it
//! by itself.
//!
//! Dates are local to `time_zone`, and times are in UTC, as RFC 3339.

use lustrum_model::{self as model, DescriptorChoice, ThreadId, ToolKind};
use serde::Serialize;

use super::{Calls, Found};
use crate::{
    dates,
    finding::{self, Session, Subagent},
    output::List,
    selection::Selection,
    tool_calls::{Call, ToolTotals, kind_name, outcome_name},
};

#[derive(Debug, Serialize)]
pub struct Tool {
    pub name: String,
    /// `None` if no call of such a tool was ever recorded.
    pub kind: Option<&'static str>,
    pub mcp_server: Option<String>,
    /// If there is no such tool, the one that is spelled the same but for its case.
    pub other_case: Option<String>,
    #[serde(flatten)]
    pub selection: Selection,
    /// The one that `totals` and `calls` are of, or `None` if they are of the whole tool.
    pub only: Option<Descriptor>,
    pub totals: ToolTotals,
    /// Those with the most time first, and always of the whole tool.
    pub descriptors: List<DescriptorRow>,
    pub listed: &'static str,
    pub calls: List<ListedCall>,
    /// Whether any call of the whole tool has one, or is of a command that isn't known.
    #[serde(skip)]
    pub has_descriptors: bool,
}

#[derive(Debug, Serialize)]
pub struct Descriptor {
    pub descriptor: Option<String>,
    /// `false` for shell commands whose program isn't certain, which have a `descriptor` of `None`.
    pub is_descriptor_known: bool,
}

#[derive(Debug, Serialize)]
pub struct DescriptorRow {
    #[serde(flatten)]
    pub descriptor: Descriptor,
    #[serde(flatten)]
    pub totals: ToolTotals,
}

#[derive(Debug, Serialize)]
pub struct ListedCall {
    pub session: Session,
    #[serde(flatten)]
    pub call: Call,
}

impl Tool {
    pub fn new(
        name: String,
        found: Found,
        chosen: &DescriptorChoice,
        listed: Calls,
        detail: model::ToolDetail,
        selection: Selection,
        limit: usize,
    ) -> Self {
        let model::ToolDetail {
            period: _,
            totals,
            over_time: _,
            descriptors,
            calls,
            sessions,
        } = detail;
        let Found { tool, other_case } = found;
        let is_shell = tool.as_ref().is_some_and(|tool| tool.kind == ToolKind::Shell);
        let descriptor = |descriptor: Option<&str>| {
            let (descriptor, is_descriptor_known) = finding::Descriptor::of(is_shell, &name, descriptor).in_json();
            Descriptor {
                descriptor,
                is_descriptor_known,
            }
        };
        let kind_of = |session: &model::SessionKey, id: &str| {
            let named = sessions.iter().find(|named| named.session == *session)?;
            let subagent = named.subagents.iter().find(|subagent| subagent.id == id)?;
            subagent.subagent_type.clone()
        };
        let call_of = |call: model::ListedCall| {
            let Descriptor {
                descriptor,
                is_descriptor_known,
            } = descriptor(call.descriptor.as_deref());
            let subagent = Subagent::of(&call.thread, |thread| match thread {
                ThreadId::Main => None,
                ThreadId::Subagent(id) => kind_of(&call.session, id),
            });
            ListedCall {
                call: Call {
                    id: call.id,
                    tool: name.clone(),
                    descriptor,
                    is_descriptor_known,
                    subagent,
                    started_at: dates::utc(call.started_at),
                    outcome: Some(outcome_name(call.outcome)),
                    elapsed_ms: call.elapsed_ms,
                    may_include_waiting: !call.has_exact_start,
                    result_bytes: call.result_bytes,
                    started: call.started_at,
                },
                session: Session {
                    agent_type: call.session.agent_type,
                    id: call.session.id,
                },
            }
        };
        let only = match chosen {
            DescriptorChoice::Any => None,
            DescriptorChoice::Without => Some(descriptor(None)),
            DescriptorChoice::Only(only) => Some(descriptor(Some(only))),
        };
        let row_of = |row: model::DescriptorRow| DescriptorRow {
            descriptor: descriptor(row.descriptor.as_deref()),
            totals: ToolTotals::of(row.totals),
        };
        let has_descriptors = descriptors.first.iter().any(|row| row.descriptor.is_some());
        let descriptors = List::first_of(descriptors, limit, row_of);
        let calls = List::first_of(calls, limit, call_of);
        Self {
            kind: tool.as_ref().map(|tool| kind_name(tool.kind)),
            mcp_server: tool.and_then(|tool| tool.mcp_server),
            other_case,
            selection,
            only,
            totals: ToolTotals::of(totals),
            descriptors,
            listed: listed.name(),
            calls,
            has_descriptors,
            name,
        }
    }
}
