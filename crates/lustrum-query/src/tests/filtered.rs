//! What passes a filter, told from SQLite's own tables one fact at a time.

use std::collections::HashMap;

use lustrum_model::{
    Filter, Finding, Hour, Involved, Rule, SessionCompaction, SessionKey, ThreadId, ThreadKind, Timestamp, Weekday,
};

use super::Fixture;

struct Said {
    row_id: i64,
    session: SessionKey,
    thread: ThreadId,
    first_at: Timestamp,
    last_at: Timestamp,
    source: String,
    branch: Option<String>,
    worktree: Option<String>,
    models: Vec<Option<String>>,
}

pub struct Work {
    subagent_types: HashMap<(SessionKey, ThreadId), Option<String>>,
    messages: HashMap<String, Said>,
    message_of_call: HashMap<String, String>,
}

fn is_chosen<T: PartialEq>(chosen: &[T], value: &T) -> bool {
    chosen.is_empty() || chosen.contains(value)
}

/// What the clocks showed.
pub fn weekday_and_hour(at: Timestamp, time_zone: &str) -> (Weekday, Hour) {
    let moment = jiff::Timestamp::from_millisecond(at).unwrap().in_tz(time_zone).unwrap();
    let weekday = Weekday::ALL[moment.weekday().to_monday_zero_offset() as usize];
    (weekday, Hour::try_from(moment.hour() as u8).unwrap())
}

pub fn is_in_hours(at: Timestamp, filter: &Filter) -> bool {
    let (weekday, hour) = weekday_and_hour(at, &filter.time_zone);
    is_chosen(&filter.weekdays, &weekday) && is_chosen(&filter.hours, &hour)
}

impl Said {
    fn passes(&self, filter: &Filter) -> bool {
        is_chosen(&filter.sources, &self.source)
            && is_chosen(&filter.branches, &self.branch)
            && is_chosen(&filter.worktrees, &self.worktree)
            && (filter.models.is_empty() || self.models.iter().any(|model| filter.models.contains(model)))
    }
}

impl Work {
    pub fn read(fixture: &Fixture) -> Self {
        let database = rusqlite::Connection::open(fixture.database()).unwrap();
        let mut subagents = database
            .prepare(
                "SELECT agent_type, session.external_id, thread.external_id, subagent_type
                 FROM thread JOIN session ON session.id = session_id WHERE thread.external_id <> ''",
            )
            .unwrap();
        let subagents = subagents.query_map([], |row| {
            let session = SessionKey {
                agent_type: row.get(0)?,
                id: row.get(1)?,
            };
            Ok(((session, ThreadId::Subagent(row.get(2)?)), row.get(3)?))
        });
        let subagent_types = subagents.unwrap().collect::<Result<_, _>>().unwrap();

        let mut messages = database
            .prepare(
                "SELECT message.external_id AS message, message.id AS row_id, agent_type, session.external_id AS session,
                        thread.external_id AS thread, occurred_at, message.ended_at AS ended_at,
                        (SELECT source.name FROM source_item JOIN source ON source.id = source_id
                         WHERE source_item.id = message.source_item_id) AS source,
                        nullif(branch, '') AS branch, worktree
                 FROM message JOIN thread ON thread.id = thread_id JOIN session ON session.id = session_id
                      LEFT JOIN location ON location.id = location_id
                 WHERE purpose IS NULL",
            )
            .unwrap();
        let messages = messages.query_map([], |row| {
            let thread: String = row.get("thread")?;
            let said = Said {
                row_id: row.get("row_id")?,
                session: SessionKey {
                    agent_type: row.get("agent_type")?,
                    id: row.get("session")?,
                },
                thread: if thread.is_empty() {
                    ThreadId::Main
                } else {
                    ThreadId::Subagent(thread)
                },
                first_at: row.get("occurred_at")?,
                last_at: row.get("ended_at")?,
                source: row.get("source")?,
                branch: row.get("branch")?,
                worktree: row.get("worktree")?,
                models: Vec::new(),
            };
            Ok((row.get("message")?, said))
        });
        let mut messages: HashMap<String, Said> = messages.unwrap().collect::<Result<_, _>>().unwrap();

        let mut models = database
            .prepare(
                "SELECT external_id, nullif(name, '') FROM model_call JOIN message ON message.id = message_id
                        LEFT JOIN model ON model.id = model_id
                 WHERE withdrawn = 0 AND purpose IS NULL",
            )
            .unwrap();
        let models = models.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)));
        for model in models.unwrap() {
            let (message, model) = model.unwrap();
            messages.get_mut(&message).unwrap().models.push(model);
        }

        let mut calls = database
            .prepare(
                "SELECT tool_call.external_id, message.external_id
                 FROM tool_call JOIN message ON message.id = message_id",
            )
            .unwrap();
        let calls = calls.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        Self {
            subagent_types,
            messages,
            message_of_call: calls.unwrap().collect::<Result<_, _>>().unwrap(),
        }
    }

    /// The last message of the thread that has a record at or before that moment, or else the first one after it.
    fn message_of_compaction(&self, session: &SessionKey, thread: &ThreadId, occurred_at: Timestamp) -> Option<&Said> {
        let of_thread = self
            .messages
            .values()
            .filter(|said| said.session == *session && said.thread == *thread);
        // Records of the same moment are in this order: those that end a message, then those that begin one.
        let records = of_thread.flat_map(|said| {
            let is_only_record = said.first_at == said.last_at;
            [
                ((said.first_at, true, said.row_id), said),
                ((said.last_at, is_only_record, said.row_id), said),
            ]
        });
        let (before, after): (Vec<_>, Vec<_>) = records.partition(|((recorded_at, ..), _)| *recorded_at <= occurred_at);
        let last = before.into_iter().max_by_key(|(order, _)| *order);
        let owner = last.or_else(|| after.into_iter().min_by_key(|(order, _)| *order));
        owner.map(|(_, said)| said)
    }

    fn kind(&self, session: &SessionKey, thread: &ThreadId) -> ThreadKind {
        match thread {
            ThreadId::Main => ThreadKind::MainThread,
            ThreadId::Subagent(_) => {
                let subagent_type = &self.subagent_types[&(session.clone(), thread.clone())];
                ThreadKind::SubagentType(subagent_type.clone())
            }
        }
    }

    /// Whether the message that a compaction belongs to passes. Without one, nothing is known of where it was.
    fn owner_passes(&self, session: &SessionKey, thread: &ThreadId, occurred_at: Timestamp, filter: &Filter) -> bool {
        match self.message_of_compaction(session, thread, occurred_at) {
            Some(said) => said.passes(filter),
            None => {
                filter.sources.is_empty()
                    && filter.models.is_empty()
                    && is_chosen(&filter.branches, &None)
                    && is_chosen(&filter.worktrees, &None)
            }
        }
    }

    /// Whether a compaction passes a filter, apart from its dates and projects.
    pub fn compaction_passes(&self, session: &SessionKey, compaction: &SessionCompaction, filter: &Filter) -> bool {
        let SessionCompaction {
            thread, occurred_at, ..
        } = compaction;
        is_in_hours(*occurred_at, filter)
            && is_chosen(&filter.threads, &self.kind(session, thread))
            && self.owner_passes(session, thread, *occurred_at, filter)
    }

    /// Whether anything involved in a finding passes a filter, apart from its dates and projects. `None` if nothing that
    /// is listed does, but not all is listed.
    pub fn passes(&self, finding: &Finding, filter: &Filter) -> Option<bool> {
        let message_passes = |involved: &Involved| match finding.evidence.rule() {
            Rule::LowCacheHit => self.messages[&involved.id].passes(filter),
            Rule::ContextPressure => {
                self.owner_passes(&finding.session, &involved.thread, involved.occurred_at, filter)
            }
            _ => self.messages[&self.message_of_call[&involved.id]].passes(filter),
        };
        let passes = |involved: &Involved| {
            is_in_hours(involved.occurred_at, filter)
                && is_chosen(&filter.threads, &self.kind(&finding.session, &involved.thread))
                && message_passes(involved)
        };
        if finding.involved.iter().any(passes) {
            return Some(true);
        }
        (finding.involved.len() as u64 == finding.evidence.count()).then_some(false)
    }
}
