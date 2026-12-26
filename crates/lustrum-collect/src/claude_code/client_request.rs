//! The requests that Claude Code makes for itself, which it logs in a file of their own.

use std::borrow::Cow;

use lustrum_model::{ClientRequest, RequestPurpose, ThreadId, ThreadKey, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::{
    json::{Object, lenient, text, time},
    parser::{Parser, location_of, required},
    record::Usage,
    report::{RecordError, TypeOf},
    usage::Calls,
};

/// More than are ever waiting at once, so that those that never get an answer don't pile up.
const MOST_WAITING: usize = 100;

/// A request that hasn't been answered yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// The ID of its latest record, which the next one names as its parent.
    last_record: String,
    at: Timestamp,
    model: Option<String>,
    effort: Option<String>,
    turn: Option<String>,
    /// The thread whose records it compacts, if that can be told.
    compacts: Option<ThreadId>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Record<'a> {
    #[serde(borrow, rename = "type", deserialize_with = "text")]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    uuid: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    parent_uuid: Option<Cow<'a, str>>,
    #[serde(deserialize_with = "time")]
    timestamp: Option<Timestamp>,
    #[serde(borrow, deserialize_with = "text")]
    cwd: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    git_branch: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    prompt_id: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    agent_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    attachment: Option<&'a RawValue>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Attachment<'a> {
    #[serde(borrow, rename = "type", deserialize_with = "text")]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    source: Option<Cow<'a, str>>,
    #[serde(borrow)]
    sent: Option<Object<Question<'a>>>,
    #[serde(borrow)]
    came: Option<Object<Answer<'a>>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Question<'a> {
    #[serde(borrow, deserialize_with = "text")]
    model: Option<Cow<'a, str>>,
    #[serde(borrow)]
    output_config: Option<Object<OutputConfig<'a>>>,
    #[serde(deserialize_with = "lenient")]
    from: Option<Object<Origin>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OutputConfig<'a> {
    #[serde(borrow, deserialize_with = "text")]
    effort: Option<Cow<'a, str>>,
}

/// Which records a compaction was made from.
#[derive(Deserialize)]
struct Origin {
    runs: Vec<Object<Run>>,
}

/// Records that follow each other in one file.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Run {
    /// `None` for the main thread.
    #[serde(default)]
    agent_id: Option<String>,
}

/// One without usage was aborted.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Answer<'a> {
    #[serde(borrow, deserialize_with = "text")]
    request_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    usage: Option<Object<Usage<'a>>>,
}

impl Parser {
    pub(super) fn read_client_request(&mut self, position: u64, line: &[u8]) -> Result<(), RecordError> {
        let Object(record): Object<Record<'_>> = serde_json::from_slice(line)?;
        let kind = record.kind.as_deref().ok_or(RecordError::MissingValue)?;
        self.read_time(record.timestamp);
        match kind {
            "attachment" => self.read_attachment(position, &record),
            "user" => self.read_question(&record),
            _ => {
                self.report.add_unknown_type(TypeOf::Record, Some(kind));
                Ok(())
            }
        }
    }

    fn read_attachment(&mut self, position: u64, record: &Record<'_>) -> Result<(), RecordError> {
        let attachment = record.attachment.ok_or(RecordError::MissingValue)?;
        let Object(attachment): Object<Attachment<'_>> = serde_json::from_str(attachment.get())?;
        match (attachment.kind.as_deref(), &attachment.sent, &attachment.came) {
            (Some("model_call"), Some(Object(question)), _) => self.read_sent(record, question),
            (Some("model_call"), None, Some(Object(answer))) => {
                self.read_answer(position, record, attachment.source.as_deref(), answer)
            }
            (Some("model_call"), None, None) => Err(RecordError::MissingValue),
            (kind, ..) => {
                self.report.add_unknown_type(TypeOf::Record, kind);
                Ok(())
            }
        }
    }

    fn read_sent(&mut self, record: &Record<'_>, question: &Question<'_>) -> Result<(), RecordError> {
        let config = question.output_config.as_ref();
        let sent = Sent {
            last_record: required(record.uuid.as_deref())?,
            at: self.time()?,
            model: question.model.as_deref().map(str::to_owned),
            effort: config.and_then(|Object(config)| config.effort.as_deref().map(str::to_owned)),
            turn: None,
            compacts: question
                .from
                .as_ref()
                .and_then(|Object(origin)| compacted(origin, record.agent_id.as_deref())),
        };
        let waiting = &mut self.state.sent;
        waiting.push(sent);
        let surplus = waiting.len().saturating_sub(MOST_WAITING);
        waiting.drain(..surplus);
        Ok(())
    }

    fn read_question(&mut self, record: &Record<'_>) -> Result<(), RecordError> {
        let id = required(record.uuid.as_deref())?;
        if let Some(waiting) = self.waiting_after(record)
            && let Some(sent) = self.state.sent.get_mut(waiting)
        {
            sent.last_record = id;
            sent.turn = sent.turn.take().or(record.prompt_id.as_deref().map(str::to_owned));
        }
        Ok(())
    }

    fn read_answer(
        &mut self,
        position: u64,
        record: &Record<'_>,
        source: Option<&str>,
        answer: &Answer<'_>,
    ) -> Result<(), RecordError> {
        let sent = self
            .waiting_after(record)
            .map(|waiting| self.state.sent.remove(waiting));
        let Some(Object(usage)) = &answer.usage else {
            return Ok(());
        };
        let id = required(answer.request_id.as_deref())?;
        let ended_at = self.time()?;
        let model = sent.as_ref().and_then(|sent| sent.model.as_deref());
        let Calls { calls, .. } = Calls::of(usage, model)?;
        self.report_usage_entries(usage);
        let purpose = self.purpose(source);
        let thread = self.thread_of(purpose, sent.as_ref());
        let started_at = sent.as_ref().map_or(ended_at, |sent| sent.at);
        let (effort, turn) = sent.map_or((None, None), |sent| (sent.effort, sent.turn));
        self.batch.client_requests.push(ClientRequest {
            id,
            thread: ThreadKey {
                session: self.thread.session.clone(),
                thread,
            },
            purpose,
            position,
            started_at,
            ended_at,
            turn,
            location: location_of(record.cwd.as_deref(), record.git_branch.as_deref()),
            effort,
            model_calls: calls,
        });
        Ok(())
    }

    /// Only compactions say whose they are. Everything else counts for the main thread.
    fn thread_of(&mut self, purpose: RequestPurpose, sent: Option<&Sent>) -> ThreadId {
        let Some(sent) = sent else {
            self.report.unmatched_answers += 1;
            return ThreadId::Main;
        };
        if purpose != RequestPurpose::Compaction {
            return ThreadId::Main;
        }
        sent.compacts.clone().unwrap_or_else(|| {
            self.report.add_unknown_type(TypeOf::CompactedThread, None);
            ThreadId::Main
        })
    }

    /// Where the request that this record belongs to is among those that wait.
    fn waiting_after(&self, record: &Record<'_>) -> Option<usize> {
        let parent = record.parent_uuid.as_deref()?;
        self.state.sent.iter().position(|sent| sent.last_record == parent)
    }

    fn purpose(&mut self, source: Option<&str>) -> RequestPurpose {
        match source {
            Some("compact") => RequestPurpose::Compaction,
            Some("WebFetch") => RequestPurpose::WebFetch,
            Some("WebSearch") => RequestPurpose::WebSearch,
            _ => {
                self.report.add_unknown_type(TypeOf::ClientRequest, source);
                RequestPurpose::Other
            }
        }
    }
}

/// `log` is what the file of the request itself is called in the runs, because it is one of them.
fn compacted(origin: &Origin, log: Option<&str>) -> Option<ThreadId> {
    let agents = origin.runs.iter().map(|Object(run)| run.agent_id.as_deref());
    let mut others = agents.filter(|agent| agent.is_none() || *agent != log);
    let (Some(only), None) = (others.next(), others.next()) else {
        return None;
    };
    match only {
        None => Some(ThreadId::Main),
        Some("") => None,
        Some(agent) => Some(ThreadId::Subagent(agent.to_owned())),
    }
}
