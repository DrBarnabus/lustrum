//! Findings are made by the rules of `lustrum_model`, which one session is judged by as well. So they need the same facts
//! in the same order here as there.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
};

use duckdb::{
    Connection,
    types::{FromSqlError, Value},
};
use lustrum_model::{
    Finding, FirstOf, NamedSession, Outcome, SessionKey, ThreadId, Timestamp, ToolKind,
    findings::{CallFacts, CompactionFacts, Detector, StepFacts},
};
use lustrum_store::{MissedCaches, SessionNames, Snapshot};

use super::{activity::Compaction, selection::Selection};
use crate::{
    QueryError,
    rows::{self, rows},
};

const TOOLS: &str = "SELECT id, name, kind FROM tool";

rows! {
    /// A tool call if it has a tool, and otherwise a step of a message.
    struct Fact {
        session_id: i64,
        thread_id: i64,
        moment: i64,
        id: i64,
        context_tokens: Option<u64>,
        cache_read_tokens: Option<u64>,
        tool_id: Option<i64>,
        external_id: Option<String>,
        descriptor: Option<String>,
        has_exact_start: Option<bool>,
        ended_at: Option<i64>,
        outcome: Option<String>,
        result_bytes: Option<u64>,
        passes_filter: bool,
    }

    struct NamedTool {
        id: i64,
        name: String,
        kind: String,
    }
}

/// What is inefficient in these sessions, which must be ones that pass the filter, as far as something involved passes it
/// as well and not all of it is before or after the range. The rules see all of a session, however little of it is in the
/// range or passes. `compactions` are all those of the sessions.
pub fn findings<'a>(
    connection: &Connection,
    main_database: &'a Snapshot<'a>,
    selection: &Selection,
    sessions: Value,
    compactions: impl Iterator<Item = &'a Compaction>,
    range: &'a Range<Timestamp>,
) -> Result<FirstOf<Finding>, QueryError> {
    let tools = tools(connection)?;
    let mut search = Search {
        main_database,
        compactions: HashMap::new(),
        missed_caches: MissedCaches::new(main_database),
        range,
        found: FirstOf::new([].into_iter()),
    };
    let mut compactions: Vec<_> = compactions.collect();
    compactions.sort_by(|one, other| in_time(one).cmp(&in_time(other)));
    for compaction in compactions {
        let of_session = search.compactions.entry(compaction.session_id).or_default();
        of_session.push(compaction);
    }

    let facts = facts(selection);
    let mut current: Option<Session> = None;
    rows::try_read(&mut connection.prepare(&facts)?, [sessions], |mut fact: Fact| {
        fact.passes_filter &= selection.is_in_hours(fact.moment);
        if current.as_ref().is_none_or(|session| session.id != fact.session_id) {
            let next = search.start(fact.session_id)?;
            if let Some(finished) = current.replace(next) {
                search.finish(finished)?;
            }
        }
        match &mut current {
            Some(session) => session.add(&fact, &tools),
            None => Ok(()),
        }
    })?;
    if let Some(last) = current {
        search.finish(last)?;
    }
    search.finish_those_that_only_compacted()?;
    Ok(search.found)
}

/// The sessions of these findings, with the subagents that they are about or involve.
pub fn named_sessions(main_database: &Snapshot<'_>, findings: &[Finding]) -> Result<Vec<NamedSession>, QueryError> {
    let mut sessions: BTreeMap<&SessionKey, BTreeSet<&str>> = BTreeMap::new();
    for finding in findings {
        let involved = finding.involved.iter().map(|involved| &involved.thread);
        let subagents = sessions.entry(&finding.session).or_default();
        subagents.extend(involved.chain(&finding.thread).filter_map(|thread| match thread {
            ThreadId::Main => None,
            ThreadId::Subagent(id) => Some(id.as_str()),
        }));
    }
    let named = sessions
        .into_iter()
        .map(|(session, subagents)| Ok(main_database.named_session(session, subagents)?));
    named.collect()
}

/// Orders the compactions of a session as [`Snapshot::session`] reads them.
fn in_time(compaction: &Compaction) -> (Timestamp, &str, i64) {
    (compaction.occurred_at, &compaction.external_id, compaction.thread_id)
}

/// The steps and tool calls of the sessions in $1, one session after another.
fn facts(selection: &Selection) -> String {
    let passes = selection.passes("own_call");
    format!(
        "WITH own_call AS (SELECT * FROM model_call WHERE session_id IN (SELECT unnest($1::BIGINT[])))
         SELECT session_id, thread_id, occurred_at AS moment, message_id AS id, position,
                (input_tokens + cache_read_tokens + cache_write_5m_tokens + cache_write_1h_tokens)::UBIGINT
                    AS context_tokens,
                cache_read_tokens::UBIGINT AS cache_read_tokens, {passes} AS passes_filter
         FROM own_call WHERE is_step_of_message
         UNION ALL BY NAME
         SELECT session_id, thread_id, started_at AS moment, tool_call.id, external_id, tool_id, value AS descriptor,
                has_exact_start, ended_at, outcome, result_bytes::UBIGINT AS result_bytes, {passes} AS passes_filter
         FROM tool_call LEFT JOIN descriptor ON descriptor.id = descriptor_id
         WHERE session_id IN (SELECT unnest($1::BIGINT[]))
         ORDER BY session_id, moment, id, position"
    )
}

/// What each tool is called, and its kind.
type Tools = HashMap<i64, (String, ToolKind)>;

fn tools(connection: &Connection) -> Result<Tools, QueryError> {
    let mut tools = Tools::new();
    rows::try_read(&mut connection.prepare(TOOLS)?, [], |tool: NamedTool| {
        let kind = known(ToolKind::from_name(&tool.kind))?;
        tools.insert(tool.id, (tool.name, kind));
        Ok(())
    })?;
    Ok(tools)
}

fn known<T>(value: Option<T>) -> Result<T, QueryError> {
    value.ok_or_else(|| duckdb::Error::from(FromSqlError::InvalidType).into())
}

/// One whose facts are still being added. A message is known by its ID in the database.
struct Session {
    id: i64,
    names: SessionNames,
    detector: Detector<i64>,
}

fn thread(names: &SessionNames, id: i64) -> Result<&ThreadId, QueryError> {
    names.threads.get(&id).ok_or(QueryError::GroupNotFound)
}

impl Session {
    fn add_compaction(&mut self, compaction: &Compaction) -> Result<(), QueryError> {
        self.detector.add_compaction(&CompactionFacts {
            thread: thread(&self.names, compaction.thread_id)?,
            id: &compaction.external_id,
            occurred_at: compaction.occurred_at,
            tokens_before: compaction.tokens_before,
            passes_filter: compaction.passes_filter,
        });
        Ok(())
    }

    fn add(&mut self, fact: &Fact, tools: &Tools) -> Result<(), QueryError> {
        let thread = thread(&self.names, fact.thread_id)?;
        let Some(tool_id) = fact.tool_id else {
            self.detector.add_step(&StepFacts {
                thread,
                message: fact.id,
                occurred_at: fact.moment,
                context_tokens: known(fact.context_tokens)?,
                cache_read_tokens: known(fact.cache_read_tokens)?,
                passes_filter: fact.passes_filter,
            });
            return Ok(());
        };
        let (tool, kind) = tools.get(&tool_id).ok_or(QueryError::GroupNotFound)?;
        let outcome = fact.outcome.as_deref().map(|name| known(Outcome::from_name(name)));
        self.detector.add_tool_call(&CallFacts {
            thread,
            id: known(fact.external_id.as_deref())?,
            tool,
            kind: *kind,
            descriptor: fact.descriptor.as_deref(),
            started_at: fact.moment,
            has_exact_start: known(fact.has_exact_start)?,
            ended_at: fact.ended_at,
            outcome: outcome.transpose()?,
            result_bytes: fact.result_bytes,
            passes_filter: fact.passes_filter,
        });
        Ok(())
    }
}

struct Search<'a> {
    main_database: &'a Snapshot<'a>,
    /// Those of the sessions that weren't started yet, in the order of time.
    compactions: HashMap<i64, Vec<&'a Compaction>>,
    missed_caches: MissedCaches<'a>,
    range: &'a Range<Timestamp>,
    found: FirstOf<Finding>,
}

impl Search<'_> {
    fn start(&mut self, session_id: i64) -> Result<Session, QueryError> {
        let mut session = Session {
            id: session_id,
            names: self.main_database.names_of_session(session_id)?,
            detector: Detector::default(),
        };
        for compaction in self.compactions.remove(&session_id).unwrap_or_default() {
            session.add_compaction(compaction)?;
        }
        Ok(session)
    }

    /// Keeps only the findings that are listed, so that memory doesn't grow with the number of sessions.
    fn finish(&mut self, session: Session) -> Result<(), QueryError> {
        let look_up = |message_id| self.missed_caches.look_up(message_id);
        let mut found = session.detector.finish(&session.names.session, look_up)?;
        found.retain(|finding| finding.first_at < self.range.end && finding.last_at >= self.range.start);
        if !found.is_empty() {
            self.found.total += found.len() as u64;
            self.found.first.extend(found);
            self.found.first.sort_by(Finding::compare);
            self.found.first.truncate(FirstOf::<Finding>::MOST);
        }
        Ok(())
    }

    fn finish_those_that_only_compacted(&mut self) -> Result<(), QueryError> {
        let sessions: Vec<_> = self.compactions.keys().copied().collect();
        for session_id in sessions {
            let session = self.start(session_id)?;
            self.finish(session)?;
        }
        Ok(())
    }
}
