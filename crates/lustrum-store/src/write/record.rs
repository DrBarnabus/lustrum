use lustrum_model::{Compaction, RecordedTotal, RecordedUsage, Turn, TurnSpan};
use rusqlite::{Row, params};

use super::{
    Writer, integer, optional_integer,
    shared::{Shared, newest, newest_of},
    source::Item,
};
use crate::WriteError;

impl Writer<'_> {
    pub fn store_turn(&mut self, item: &Item<'_>, turn: &Turn) -> Result<(), WriteError> {
        let thread_id = self.thread(item, &turn.thread)?;
        let stored = self.find(
            "SELECT * FROM turn WHERE thread_id = ?1 AND external_id = ?2",
            params![thread_id, turn.id],
            |row| Shared::read(row, (row.get("started_at")?, row.get("started_by")?)),
        )?;
        let started_by = turn.started_by.map(|started_by| started_by.name().to_owned());
        let read_now: (Option<i64>, Option<String>) = (turn.started_at, started_by);
        let Some(row) = self.share(stored, item.parser_version, read_now, |age, stored, new| {
            (
                newest(age, stored.0, new.0, Ord::min),
                newest(age, stored.1, new.1, Ord::max),
            )
        }) else {
            return Ok(());
        };
        self.execute(
            "INSERT INTO turn (change_number, thread_id, external_id, started_at, started_by, parser_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (thread_id, external_id) DO UPDATE SET
                 change_number = excluded.change_number, started_at = excluded.started_at,
                 started_by = excluded.started_by, parser_version = excluded.parser_version",
            params![
                row.change_number,
                thread_id,
                turn.id,
                row.facts.0,
                row.facts.1,
                row.parser_version
            ],
        )
    }

    pub fn store_turn_span(&mut self, item: &Item<'_>, span: &TurnSpan) -> Result<(), WriteError> {
        let thread_id = self.thread(item, &span.thread)?;
        let turn_id = self.turn(thread_id, &span.turn)?;
        let stored = self.find(
            "SELECT * FROM turn_span WHERE turn_id = ?1 AND external_id = ?2",
            params![turn_id, span.id],
            |row| Shared::read(row, (row.get("ended_at")?, row.get("duration_ms")?)),
        )?;
        let read_now: (i64, i64) = (span.ended_at, integer(span.duration_ms)?);
        let Some(row) = self.share(stored, item.parser_version, read_now, |age, stored, new| {
            newest_of(age, stored, new, Ord::max)
        }) else {
            return Ok(());
        };
        self.execute(
            "INSERT INTO turn_span (change_number, turn_id, external_id, ended_at, duration_ms, parser_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (turn_id, external_id) DO UPDATE SET
                 change_number = excluded.change_number, ended_at = excluded.ended_at,
                 duration_ms = excluded.duration_ms, parser_version = excluded.parser_version",
            params![
                row.change_number,
                turn_id,
                span.id,
                row.facts.0,
                row.facts.1,
                row.parser_version
            ],
        )
    }

    pub fn store_compaction(&mut self, item: &Item<'_>, compaction: &Compaction) -> Result<(), WriteError> {
        #[derive(Clone, PartialEq)]
        struct Facts {
            occurred_at: i64,
            triggered_by: Option<String>,
            tokens_before: Option<i64>,
            tokens_after: Option<i64>,
            duration_ms: Option<i64>,
        }

        let thread_id = self.thread(item, &compaction.thread)?;
        let stored = self.find(
            "SELECT * FROM compaction WHERE thread_id = ?1 AND external_id = ?2",
            params![thread_id, compaction.id],
            |row| {
                let facts = Facts {
                    occurred_at: row.get("occurred_at")?,
                    triggered_by: row.get("triggered_by")?,
                    tokens_before: row.get("tokens_before")?,
                    tokens_after: row.get("tokens_after")?,
                    duration_ms: row.get("duration_ms")?,
                };
                Shared::read(row, facts)
            },
        )?;
        let read_now = Facts {
            occurred_at: compaction.occurred_at,
            triggered_by: compaction.triggered_by.clone(),
            tokens_before: optional_integer(compaction.tokens_before)?,
            tokens_after: optional_integer(compaction.tokens_after)?,
            duration_ms: optional_integer(compaction.duration_ms)?,
        };
        let Some(row) = self.share(stored, item.parser_version, read_now, |age, stored, new| Facts {
            occurred_at: newest_of(age, stored.occurred_at, new.occurred_at, Ord::min),
            triggered_by: newest(age, stored.triggered_by, new.triggered_by, Ord::max),
            tokens_before: newest(age, stored.tokens_before, new.tokens_before, Ord::max),
            tokens_after: newest(age, stored.tokens_after, new.tokens_after, Ord::max),
            duration_ms: newest(age, stored.duration_ms, new.duration_ms, Ord::max),
        }) else {
            return Ok(());
        };
        self.execute(
            "INSERT INTO compaction (change_number, thread_id, external_id, occurred_at, triggered_by, tokens_before,
                                     tokens_after, duration_ms, parser_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (thread_id, external_id) DO UPDATE SET
                 change_number = excluded.change_number, occurred_at = excluded.occurred_at,
                 triggered_by = excluded.triggered_by, tokens_before = excluded.tokens_before,
                 tokens_after = excluded.tokens_after, duration_ms = excluded.duration_ms,
                 parser_version = excluded.parser_version",
            params![
                row.change_number,
                thread_id,
                compaction.id,
                row.facts.occurred_at,
                row.facts.triggered_by,
                row.facts.tokens_before,
                row.facts.tokens_after,
                row.facts.duration_ms,
                row.parser_version
            ],
        )
    }

    pub fn store_recorded_total(&mut self, item: &Item<'_>, total: &RecordedTotal) -> Result<(), WriteError> {
        let session_id = self.session(item, &total.session)?;
        let position = integer(total.position)?;
        let stored = self.list(
            "SELECT * FROM recorded_total WHERE session_id = ?1 AND source_item_id = ?2 AND source_position = ?3",
            [session_id, item.id, position],
            |row| Ok((row.get("model_id")?, RecordedFacts::read(row)?)),
        )?;
        if item.has_newer_parser && !stored.is_empty() {
            return Ok(());
        }
        let mut rows: Vec<(i64, RecordedFacts)> = Vec::with_capacity(total.usage.len());
        for usage in &total.usage {
            let model_id = self.model(usage.model.as_deref().unwrap_or_default())?;
            let facts = RecordedFacts::new(total, usage)?;
            match rows.iter_mut().find(|(named, _)| *named == model_id) {
                Some((_, sum)) => *sum = sum.plus(&facts)?,
                None => rows.push((model_id, facts)),
            }
        }
        // Rows are never deleted, so a model that the record no longer names is left with nothing to count.
        for (model_id, _) in &stored {
            if !rows.iter().any(|(named, _)| named == model_id) {
                rows.push((*model_id, RecordedFacts::nothing(total)));
            }
        }
        for (model_id, facts) in rows {
            if !stored.contains(&(model_id, facts)) {
                self.save_recorded_total([session_id, item.id, position, model_id], &facts)?;
            }
        }
        Ok(())
    }

    fn save_recorded_total(&self, key: [i64; 4], facts: &RecordedFacts) -> Result<(), WriteError> {
        let [session_id, source_item_id, position, model_id] = key;
        self.execute(
            "INSERT INTO recorded_total (change_number, session_id, source_item_id, source_position, model_id,
                                         latest_message_at, web_searches, input_tokens, output_tokens, thinking_tokens,
                                         cache_read_tokens, cache_write_tokens, cache_write_5m_tokens,
                                         cache_write_1h_tokens, cost_nanodollars, starts_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT (session_id, source_item_id, source_position, model_id) DO UPDATE SET
                 change_number = excluded.change_number, latest_message_at = excluded.latest_message_at,
                 web_searches = excluded.web_searches, input_tokens = excluded.input_tokens,
                 output_tokens = excluded.output_tokens, thinking_tokens = excluded.thinking_tokens,
                 cache_read_tokens = excluded.cache_read_tokens, cache_write_tokens = excluded.cache_write_tokens,
                 cache_write_5m_tokens = excluded.cache_write_5m_tokens,
                 cache_write_1h_tokens = excluded.cache_write_1h_tokens, cost_nanodollars = excluded.cost_nanodollars,
                 starts_at = excluded.starts_at",
            params![
                self.changes.next(),
                session_id,
                source_item_id,
                position,
                model_id,
                facts.latest_message_at,
                facts.web_searches,
                facts.input_tokens,
                facts.output_tokens,
                facts.thinking_tokens,
                facts.cache_read_tokens,
                facts.cache_write_tokens,
                facts.cache_write_5m_tokens,
                facts.cache_write_1h_tokens,
                facts.cost_nanodollars,
                facts.starts_at
            ],
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RecordedFacts {
    latest_message_at: Option<i64>,
    starts_at: Option<i64>,
    web_searches: i64,
    input_tokens: i64,
    output_tokens: i64,
    thinking_tokens: Option<i64>,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    cache_write_5m_tokens: Option<i64>,
    cache_write_1h_tokens: Option<i64>,
    cost_nanodollars: Option<i64>,
}

impl RecordedFacts {
    fn new(total: &RecordedTotal, usage: &RecordedUsage) -> Result<Self, WriteError> {
        Ok(Self {
            latest_message_at: total.latest_message_at,
            starts_at: total.starts_at,
            web_searches: integer(usage.web_searches)?,
            input_tokens: integer(usage.input_tokens)?,
            output_tokens: integer(usage.output_tokens)?,
            thinking_tokens: optional_integer(usage.thinking_tokens)?,
            cache_read_tokens: integer(usage.cache_read_tokens)?,
            cache_write_tokens: integer(usage.cache_write_tokens)?,
            cache_write_5m_tokens: optional_integer(usage.cache_write_5m_tokens)?,
            cache_write_1h_tokens: optional_integer(usage.cache_write_1h_tokens)?,
            cost_nanodollars: optional_integer(usage.cost_nanodollars)?,
        })
    }

    /// A sum isn't known unless both of its parts are.
    fn plus(&self, other: &Self) -> Result<Self, WriteError> {
        let sum = |one: i64, other: i64| one.checked_add(other).ok_or(WriteError::NumberTooLarge);
        let known_sum = |one: Option<i64>, other| one.zip(other).map(|(one, other)| sum(one, other)).transpose();
        Ok(Self {
            latest_message_at: self.latest_message_at,
            starts_at: self.starts_at,
            web_searches: sum(self.web_searches, other.web_searches)?,
            input_tokens: sum(self.input_tokens, other.input_tokens)?,
            output_tokens: sum(self.output_tokens, other.output_tokens)?,
            thinking_tokens: known_sum(self.thinking_tokens, other.thinking_tokens)?,
            cache_read_tokens: sum(self.cache_read_tokens, other.cache_read_tokens)?,
            cache_write_tokens: sum(self.cache_write_tokens, other.cache_write_tokens)?,
            cache_write_5m_tokens: known_sum(self.cache_write_5m_tokens, other.cache_write_5m_tokens)?,
            cache_write_1h_tokens: known_sum(self.cache_write_1h_tokens, other.cache_write_1h_tokens)?,
            cost_nanodollars: known_sum(self.cost_nanodollars, other.cost_nanodollars)?,
        })
    }

    fn nothing(total: &RecordedTotal) -> Self {
        Self {
            latest_message_at: total.latest_message_at,
            starts_at: total.starts_at,
            web_searches: 0,
            input_tokens: 0,
            output_tokens: 0,
            thinking_tokens: Some(0),
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_5m_tokens: Some(0),
            cache_write_1h_tokens: Some(0),
            cost_nanodollars: Some(0),
        }
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            latest_message_at: row.get("latest_message_at")?,
            starts_at: row.get("starts_at")?,
            web_searches: row.get("web_searches")?,
            input_tokens: row.get("input_tokens")?,
            output_tokens: row.get("output_tokens")?,
            thinking_tokens: row.get("thinking_tokens")?,
            cache_read_tokens: row.get("cache_read_tokens")?,
            cache_write_tokens: row.get("cache_write_tokens")?,
            cache_write_5m_tokens: row.get("cache_write_5m_tokens")?,
            cache_write_1h_tokens: row.get("cache_write_1h_tokens")?,
            cost_nanodollars: row.get("cost_nanodollars")?,
        })
    }
}
