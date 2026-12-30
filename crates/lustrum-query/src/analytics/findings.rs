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
    Finding, FirstOf, NamedSession, Outcome, Rule, RuleFindings, SessionCompaction, SessionKey, ThreadId, Timestamp,
    Tool, ToolKind,
    findings::{CallFacts, CompactionFacts, Detector, StepFacts},
};
use lustrum_store::{MissedCaches, SessionNames, Snapshot};

use super::{activity::Compaction, selection::Selection};
use crate::{
    QueryError,
    rows::{self, rows},
};

const TOOLS: &str = "SELECT id, name, kind, mcp_server FROM tool";

rows! {
    /// A tool call if it has a tool, and otherwise a step of a message.
    struct Fact {
        session_id: i64,
        thread_id: i64,
        moment: i64,
        id: i64,
        context_tokens: Option<u64>,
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
        passes_filter: bool,
    }

    struct NamedTool {
        id: i64,
        name: String,
        kind: String,
        mcp_server: Option<String>,
    }
}

pub struct Findings {
    pub by_rule: Vec<RuleFindings>,
    pub sessions_with_findings: u64,
    /// Those that a listed finding names.
    pub tools: Vec<Tool>,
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
) -> Result<Findings, QueryError> {
    let tools = tools(connection)?;
    let mut search = Search {
        main_database,
        compactions: HashMap::new(),
        missed_caches: MissedCaches::new(main_database),
        range,
        by_rule: Rule::ALL.iter().copied().map(RuleFindings::none).collect(),
        sessions_with_findings: 0,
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
    let Search {
        by_rule,
        sessions_with_findings,
        ..
    } = search;
    let listed = by_rule.iter().flat_map(|of_rule| &of_rule.findings.first);
    let named: BTreeSet<_> = listed.filter_map(|finding| finding.evidence.tool()).collect();
    let mut tools: Vec<_> = tools
        .into_values()
        .filter(|tool| named.contains(tool.name.as_str()))
        .collect();
    tools.sort_by(|one, other| one.name.cmp(&other.name));
    Ok(Findings {
        by_rule,
        sessions_with_findings,
        tools,
    })
}

/// The sessions of these findings and compactions, with the subagents that they are about or involve.
pub fn named_sessions<'a>(
    main_database: &Snapshot<'_>,
    findings: impl Iterator<Item = &'a Finding>,
    compactions: &'a [SessionCompaction],
) -> Result<Vec<NamedSession>, QueryError> {
    let mut sessions: BTreeMap<&SessionKey, BTreeSet<&str>> = BTreeMap::new();
    let mut add = |session, thread: Option<&'a ThreadId>| {
        let subagents = sessions.entry(session).or_default();
        if let Some(ThreadId::Subagent(id)) = thread {
            subagents.insert(id);
        }
    };
    for finding in findings {
        add(&finding.session, finding.thread.as_ref());
        for involved in &finding.involved {
            add(&finding.session, Some(&involved.thread));
        }
    }
    for compaction in compactions {
        add(&compaction.session, Some(&compaction.thread));
    }
    let named = sessions
        .into_iter()
        .map(|(session, subagents)| Ok(main_database.named_session(session, subagents)?));
    named.collect()
}

/// Orders the compactions of a session as [`Snapshot::session`] reads them.
pub fn in_time(compaction: &Compaction) -> (Timestamp, &str, i64) {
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
                cache_read_tokens::UBIGINT AS cache_read_tokens,
                cache_write_5m_tokens::UBIGINT AS cache_write_5m_tokens,
                cache_write_1h_tokens::UBIGINT AS cache_write_1h_tokens, {passes} AS passes_filter
         FROM own_call WHERE is_step_of_message
         UNION ALL BY NAME
         SELECT session_id, thread_id, started_at AS moment, tool_call.id, external_id, tool_id, value AS descriptor,
                has_exact_start, ended_at, outcome, result_bytes::UBIGINT AS result_bytes, {passes} AS passes_filter
         FROM tool_call LEFT JOIN descriptor ON descriptor.id = descriptor_id
         WHERE session_id IN (SELECT unnest($1::BIGINT[]))
         ORDER BY session_id, moment, id, position"
    )
}

type Tools = HashMap<i64, Tool>;

fn tools(connection: &Connection) -> Result<Tools, QueryError> {
    let mut tools = Tools::new();
    rows::try_read(&mut connection.prepare(TOOLS)?, [], |row: NamedTool| {
        let tool = Tool {
            name: row.name,
            kind: known(ToolKind::from_name(&row.kind))?,
            mcp_server: row.mcp_server,
        };
        tools.insert(row.id, tool);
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

pub fn thread(names: &SessionNames, id: i64) -> Result<&ThreadId, QueryError> {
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
                cache_write_5m_tokens: known(fact.cache_write_5m_tokens)?,
                cache_write_1h_tokens: known(fact.cache_write_1h_tokens)?,
                passes_filter: fact.passes_filter,
            });
            return Ok(());
        };
        let tool = tools.get(&tool_id).ok_or(QueryError::GroupNotFound)?;
        let outcome = fact.outcome.as_deref().map(|name| known(Outcome::from_name(name)));
        self.detector.add_tool_call(&CallFacts {
            thread,
            id: known(fact.external_id.as_deref())?,
            tool: &tool.name,
            kind: tool.kind,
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

/// `more` are all those of one session.
fn add(of_rule: &mut RuleFindings, more: Vec<Finding>) -> Result<(), QueryError> {
    if more.is_empty() {
        return Ok(());
    }
    of_rule.sessions += 1;
    if let Some(avoidable) = &mut of_rule.avoidable {
        for finding in &more {
            match finding.avoidable_nanodollars {
                Some(cost) => {
                    let sum = avoidable.nanodollars.checked_add(cost);
                    avoidable.nanodollars = sum.ok_or(QueryError::TotalTooLarge)?;
                }
                None => avoidable.unpriced_findings += 1,
            }
        }
    }
    let FirstOf { total, first } = &mut of_rule.findings;
    *total += more.len() as u64;
    first.extend(more);
    first.sort_by(Finding::compare);
    first.truncate(FirstOf::<Finding>::MOST);
    Ok(())
}

struct Search<'a> {
    main_database: &'a Snapshot<'a>,
    /// Those of the sessions that weren't started yet, in the order of time.
    compactions: HashMap<i64, Vec<&'a Compaction>>,
    missed_caches: MissedCaches<'a>,
    range: &'a Range<Timestamp>,
    by_rule: Vec<RuleFindings>,
    sessions_with_findings: u64,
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
        self.sessions_with_findings += u64::from(!found.is_empty());
        for of_rule in &mut self.by_rule {
            let more: Vec<_> = found
                .extract_if(.., |finding| finding.evidence.rule() == of_rule.rule)
                .collect();
            add(of_rule, more)?;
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
