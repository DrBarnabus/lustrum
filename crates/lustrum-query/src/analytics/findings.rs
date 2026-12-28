//! Findings are made by the rules of `lustrum_model`, which one session is judged by as well. So they need the same facts
//! in the same order here as there.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use duckdb::{Connection, types::FromSqlError};
use lustrum_model::{
    Finding, FirstOf, Outcome, SessionKey, ThreadId, Timestamp, Tokens, ToolKind,
    findings::{CallFacts, CompactionFacts, Detector, StepFacts},
};
use lustrum_store::{MissedCaches, Snapshot};

use super::grouping::id_list;
use crate::{
    QueryError,
    rows::{self, rows},
};

/// The steps and tool calls of the sessions in $1, one session after another.
const FACTS: &str = "
    SELECT session_id, thread_id, occurred_at AS moment, message_id AS id, position,
           input_tokens::UBIGINT AS input_tokens, output_tokens::UBIGINT AS output_tokens,
           thinking_tokens::UBIGINT AS thinking_tokens, cache_read_tokens::UBIGINT AS cache_read_tokens,
           cache_write_5m_tokens::UBIGINT AS cache_write_5m_tokens,
           cache_write_1h_tokens::UBIGINT AS cache_write_1h_tokens
    FROM model_call WHERE is_step_of_message AND session_id IN (SELECT unnest($1::BIGINT[]))
    UNION ALL BY NAME
    SELECT session_id, thread_id, started_at AS moment, tool_call.id, external_id, tool_id, value AS descriptor,
           has_exact_start, ended_at, outcome, result_bytes::UBIGINT AS result_bytes
    FROM tool_call LEFT JOIN descriptor ON descriptor.id = descriptor_id
    WHERE session_id IN (SELECT unnest($1::BIGINT[]))
    ORDER BY session_id, moment, id, position";

const COMPACTIONS: &str = "
    SELECT session_id, thread_id, external_id, occurred_at, tokens_before::UBIGINT AS tokens_before
    FROM compaction WHERE session_id IN (SELECT unnest($1::BIGINT[]))
    ORDER BY occurred_at, external_id, thread_id";

const SESSIONS: &str = "
    SELECT id, agent_type, external_id FROM session WHERE id IN (SELECT unnest($1::BIGINT[]))";

const THREADS: &str = "
    SELECT id, external_id FROM thread WHERE session_id IN (SELECT unnest($1::BIGINT[]))";

const TOOLS: &str = "SELECT id, name, kind FROM tool";

rows! {
    /// A tool call if it has a tool, and otherwise a step of a message.
    struct Fact {
        session_id: i64,
        thread_id: i64,
        moment: i64,
        id: i64,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        thinking_tokens: Option<u64>,
        cache_read_tokens: Option<u64>,
        cache_write_5m_tokens: Option<u64>,
        cache_write_1h_tokens: Option<u64>,
        tool_id: Option<i64>,
        external_id: Option<String>,
        descriptor: Option<String>,
        has_exact_start: Option<bool>,
        ended_at: Option<i64>,
        outcome: Option<String>,
        result_bytes: Option<u64>,
    }

    struct Compaction {
        session_id: i64,
        thread_id: i64,
        external_id: String,
        occurred_at: i64,
        tokens_before: Option<u64>,
    }

    struct NamedSession {
        id: i64,
        agent_type: String,
        external_id: String,
    }

    struct NamedThread {
        id: i64,
        external_id: String,
    }

    struct NamedTool {
        id: i64,
        name: String,
        kind: String,
    }
}

/// What is inefficient in these sessions, as far as it isn't all before or after the range. The rules see all of a
/// session, however little of it is in the range.
pub fn findings(
    connection: &Connection,
    main_database: &Snapshot<'_>,
    sessions: &HashSet<i64>,
    range: &Range<Timestamp>,
) -> Result<FirstOf<Finding>, QueryError> {
    let ids = || [id_list(sessions.iter().copied().map(Some))];
    let names = Names::read(connection, ids)?;
    let mut search = Search {
        names: &names,
        compactions: HashMap::new(),
        missed_caches: MissedCaches::new(main_database),
        range,
        found: FirstOf::new([].into_iter()),
    };
    rows::read(
        &mut connection.prepare(COMPACTIONS)?,
        ids(),
        |compaction: Compaction| {
            let of_session = search.compactions.entry(compaction.session_id).or_default();
            of_session.push(compaction);
        },
    )?;

    let mut current: Option<(i64, Detector<i64>)> = None;
    rows::try_read(&mut connection.prepare(FACTS)?, ids(), |fact: Fact| {
        if current
            .as_ref()
            .is_none_or(|(session_id, _)| *session_id != fact.session_id)
        {
            let next = (fact.session_id, search.start(fact.session_id)?);
            if let Some((session_id, detector)) = current.replace(next) {
                search.finish(session_id, detector)?;
            }
        }
        match &mut current {
            Some((_, detector)) => fact.add_to(detector, &names),
            None => Ok(()),
        }
    })?;
    if let Some((session_id, detector)) = current {
        search.finish(session_id, detector)?;
    }
    search.finish_those_that_only_compacted()?;
    Ok(search.found)
}

struct Names {
    sessions: HashMap<i64, SessionKey>,
    threads: HashMap<i64, ThreadId>,
    tools: HashMap<i64, (String, ToolKind)>,
}

impl Names {
    fn read(connection: &Connection, session_ids: impl Fn() -> [duckdb::types::Value; 1]) -> Result<Self, QueryError> {
        let mut names = Self {
            sessions: HashMap::new(),
            threads: HashMap::new(),
            tools: HashMap::new(),
        };
        rows::read(
            &mut connection.prepare(SESSIONS)?,
            session_ids(),
            |session: NamedSession| {
                let key = SessionKey {
                    agent_type: session.agent_type,
                    id: session.external_id,
                };
                names.sessions.insert(session.id, key);
            },
        )?;
        rows::read(
            &mut connection.prepare(THREADS)?,
            session_ids(),
            |thread: NamedThread| {
                let key = if thread.external_id.is_empty() {
                    ThreadId::Main
                } else {
                    ThreadId::Subagent(thread.external_id)
                };
                names.threads.insert(thread.id, key);
            },
        )?;
        rows::try_read(&mut connection.prepare(TOOLS)?, [], |tool: NamedTool| {
            let kind = known(ToolKind::from_name(&tool.kind))?;
            names.tools.insert(tool.id, (tool.name, kind));
            Ok(())
        })?;
        Ok(names)
    }

    fn thread(&self, id: i64) -> Result<&ThreadId, QueryError> {
        self.threads.get(&id).ok_or(QueryError::GroupNotFound)
    }
}

fn known<T>(value: Option<T>) -> Result<T, QueryError> {
    value.ok_or_else(|| duckdb::Error::from(FromSqlError::InvalidType).into())
}

impl Fact {
    /// A message is known by its ID in the database.
    fn add_to(&self, detector: &mut Detector<i64>, names: &Names) -> Result<(), QueryError> {
        let thread = names.thread(self.thread_id)?;
        let Some(tool_id) = self.tool_id else {
            detector.add_step(&StepFacts {
                thread,
                message: self.id,
                occurred_at: self.moment,
                tokens: Tokens {
                    input: known(self.input_tokens)?,
                    output: known(self.output_tokens)?,
                    thinking: self.thinking_tokens,
                    cache_read: known(self.cache_read_tokens)?,
                    cache_write_5m: known(self.cache_write_5m_tokens)?,
                    cache_write_1h: known(self.cache_write_1h_tokens)?,
                },
            });
            return Ok(());
        };
        let (tool, kind) = names.tools.get(&tool_id).ok_or(QueryError::GroupNotFound)?;
        let outcome = self.outcome.as_deref().map(|name| known(Outcome::from_name(name)));
        detector.add_tool_call(&CallFacts {
            thread,
            id: known(self.external_id.as_deref())?,
            tool,
            kind: *kind,
            descriptor: self.descriptor.as_deref(),
            started_at: self.moment,
            has_exact_start: known(self.has_exact_start)?,
            ended_at: self.ended_at,
            outcome: outcome.transpose()?,
            result_bytes: self.result_bytes,
        });
        Ok(())
    }
}

struct Search<'a> {
    names: &'a Names,
    /// Those of the sessions that weren't started yet, in the order of time.
    compactions: HashMap<i64, Vec<Compaction>>,
    missed_caches: MissedCaches<'a>,
    range: &'a Range<Timestamp>,
    found: FirstOf<Finding>,
}

impl Search<'_> {
    fn start(&mut self, session_id: i64) -> Result<Detector<i64>, QueryError> {
        let mut detector = Detector::default();
        for compaction in self.compactions.remove(&session_id).unwrap_or_default() {
            detector.add_compaction(&CompactionFacts {
                thread: self.names.thread(compaction.thread_id)?,
                id: &compaction.external_id,
                occurred_at: compaction.occurred_at,
                tokens_before: compaction.tokens_before,
            });
        }
        Ok(detector)
    }

    /// Keeps only the findings that are listed, so that memory doesn't grow with the number of sessions.
    fn finish(&mut self, session_id: i64, detector: Detector<i64>) -> Result<(), QueryError> {
        let session = self.names.sessions.get(&session_id).ok_or(QueryError::GroupNotFound)?;
        let mut found = detector.finish(session, |message_id| self.missed_caches.look_up(message_id))?;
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
            let detector = self.start(session_id)?;
            self.finish(session_id, detector)?;
        }
        Ok(())
    }
}
