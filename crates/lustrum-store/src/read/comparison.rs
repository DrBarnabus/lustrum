//! Compares the usage that is computed for a session with the totals that its agent recorded.

#[cfg(test)]
mod tests;

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use lustrum_model::{Defect, Measure, SessionKey, Timestamp};
use rusqlite::params;

use super::{Snapshot, StoredRow, rows};
use crate::ReadError;

/// By how much more may be computed than was recorded, in hundredths of the latter.
const ACCEPTED_EXCESS: i128 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Computed {
    pub input: i128,
    pub output: i128,
    pub cache_read: i128,
    pub cache_write_5m: i128,
    pub cache_write_1h: i128,
    pub web_searches: i128,
    /// In nano-dollars, without the calls that have no price.
    pub cost: i128,
    pub unpriced_calls: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Recorded {
    /// `None` if only a cost was recorded.
    pub usage: Option<RecordedUsage>,
    /// In nano-dollars. `None` if none was recorded, or if the user has set other prices than the agent knows.
    pub cost: Option<i128>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecordedUsage {
    pub input: i128,
    pub output: i128,
    pub cache_read: i128,
    pub cache_write: i128,
    /// Already counted in `cache_write`, and `None` if lifetimes weren't recorded.
    pub cache_write_1h: Option<i128>,
    pub web_searches: i128,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
    Model(String),
    UnnamedModel,
    /// Everything in a session whose recorded total names no model.
    WholeSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionComparison {
    WithoutTotal,
    /// A message or client request ended after the latest message that the total covers.
    Outdated,
    /// A message or client request with usage began before the period that the total covers, so the total is only a
    /// part.
    Partial,
    /// Calls whose model isn't known are left out, unless the total has usage without a model too.
    Current {
        latest_message_at: Option<Timestamp>,
        models: BTreeMap<Subject, (Computed, Recorded)>,
    },
}

impl SessionComparison {
    /// In nano-dollars. `None` unless the total is current, covers the whole session and has a cost to compare for
    /// every model.
    pub fn recorded_cost(&self) -> Option<i128> {
        match self {
            Self::Current { models, .. } => models.values().map(|(_, recorded)| recorded.cost).sum(),
            Self::WithoutTotal | Self::Outdated | Self::Partial => None,
        }
    }
}

impl Computed {
    pub fn of(&self, measure: Measure) -> i128 {
        match measure {
            Measure::Input => self.input,
            Measure::Output => self.output,
            Measure::CacheRead => self.cache_read,
            Measure::CacheWrite => self.cache_write_5m + self.cache_write_1h,
            Measure::WebSearches => self.web_searches,
            Measure::CostNanodollars => self.cost,
        }
    }

    fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write_5m += other.cache_write_5m;
        self.cache_write_1h += other.cache_write_1h;
        self.web_searches += other.web_searches;
        self.cost += other.cost;
        self.unpriced_calls += other.unpriced_calls;
    }
}

impl From<&rows::ModelCall> for Computed {
    fn from(call: &rows::ModelCall) -> Self {
        Self {
            input: call.input_tokens.into(),
            output: call.output_tokens.into(),
            cache_read: call.cache_read_tokens.into(),
            cache_write_5m: call.cache_write_5m_tokens.into(),
            cache_write_1h: call.cache_write_1h_tokens.into(),
            web_searches: call.web_searches.into(),
            cost: call.cost_nanodollars.unwrap_or(0).into(),
            unpriced_calls: usize::from(call.cost_nanodollars.is_none()),
        }
    }
}

impl Recorded {
    fn nothing() -> Self {
        Self {
            usage: Some(RecordedUsage::default()),
            cost: Some(0),
        }
    }

    pub fn of(&self, measure: Measure) -> Option<i128> {
        match measure {
            Measure::Input => Some(self.usage?.input),
            Measure::Output => Some(self.usage?.output),
            Measure::CacheRead => Some(self.usage?.cache_read),
            Measure::CacheWrite => Some(self.usage?.cache_write),
            Measure::WebSearches => Some(self.usage?.web_searches),
            Measure::CostNanodollars => self.cost,
        }
    }
}

impl From<&rows::RecordedTotal> for Recorded {
    fn from(total: &rows::RecordedTotal) -> Self {
        Self {
            usage: Some(RecordedUsage {
                input: total.input_tokens.into(),
                output: total.output_tokens.into(),
                cache_read: total.cache_read_tokens.into(),
                cache_write: total.cache_write_tokens.into(),
                cache_write_1h: total.cache_write_1h_tokens.map(i128::from),
                web_searches: total.web_searches.into(),
            }),
            cost: total.cost_nanodollars.map(i128::from),
        }
    }
}

/// By how much more was computed than may be, rounded up, or `None` if it isn't too much.
pub fn excess(computed: i128, recorded: i128) -> Option<i128> {
    let hundredths = (computed - recorded) * 100 - recorded * ACCEPTED_EXCESS;
    (hundredths > 0).then_some((hundredths + 99) / 100)
}

/// Orders the records of a session. The last part only picks one copy of a record that is stored under two sources.
type RecordKey = (Option<Timestamp>, i64, u32, Reverse<i64>);

struct Total {
    key: RecordKey,
    starts_at: Option<Timestamp>,
    by_model: BTreeMap<Subject, Recorded>,
}

impl Total {
    fn cost_without_usage(&self) -> Option<Option<i128>> {
        let unnamed = self.by_model.get(&Subject::UnnamedModel)?;
        let is_all_there_is = self.by_model.len() == 1 && unnamed.usage == Some(RecordedUsage::default());
        is_all_there_is.then_some(unnamed.cost)
    }

    fn beside(self, computed: BTreeMap<Subject, Computed>) -> BTreeMap<Subject, (Computed, Recorded)> {
        if let Some(cost) = self.cost_without_usage() {
            let mut sum = Computed::default();
            computed.values().for_each(|computed| sum.add(computed));
            return [(Subject::WholeSession, (sum, Recorded { usage: None, cost }))].into();
        }
        let mut sides: BTreeMap<_, _> = computed
            .into_iter()
            .map(|(model, computed)| (model, (computed, Recorded::nothing())))
            .collect();
        for (model, recorded) in self.by_model {
            sides.entry(model).or_default().1 = recorded;
        }
        sides
    }
}

trait OfSession: StoredRow {
    const SESSION: &'static str;
}

impl OfSession for rows::ModelCall {
    const SESSION: &'static str = "thread.session_id";
}

impl OfSession for rows::RecordedTotal {
    const SESSION: &'static str = "session_id";
}

fn of_session_query<T: OfSession>() -> String {
    format!("{} WHERE {} = ?1", T::SELECT, T::SESSION)
}

const ENDED_AFTER: &str = "
    SELECT EXISTS (SELECT 1 FROM thread JOIN message ON message.thread_id = thread.id
                   WHERE thread.session_id = ?1 AND message.ended_at > ?2)";

const USED_BEFORE: &str = "
    SELECT EXISTS (SELECT 1 FROM thread JOIN message ON message.thread_id = thread.id
                                        JOIN model_call ON model_call.message_id = message.id
                   WHERE thread.session_id = ?1 AND message.occurred_at < ?2 AND NOT model_call.withdrawn)";

const WITH_TOTAL: &str = "SELECT session_id FROM recorded_total WHERE change_number > ?1";

const CHANGED_WITH_TOTAL: &str = "
    SELECT session_id FROM recorded_total WHERE change_number > ?1
    UNION ALL
    SELECT thread.session_id FROM message JOIN thread ON thread.id = message.thread_id
    WHERE message.change_number > ?1
        AND EXISTS (SELECT 1 FROM recorded_total WHERE recorded_total.session_id = thread.session_id)
    UNION ALL
    SELECT thread.session_id FROM model_call JOIN message ON message.id = model_call.message_id
                                             JOIN thread ON thread.id = message.thread_id
    WHERE model_call.change_number > ?1
        AND EXISTS (SELECT 1 FROM recorded_total WHERE recorded_total.session_id = thread.session_id)";

impl Snapshot<'_> {
    /// Every session with a recorded total, or only those whose usage or total changed after that change number.
    pub fn sessions_with_total(&self, changed_after: Option<i64>) -> Result<BTreeSet<i64>, ReadError> {
        let (query, after) = match changed_after {
            None => (WITH_TOTAL, 0),
            Some(after) => (CHANGED_WITH_TOTAL, after),
        };
        let mut statement = self.transaction.prepare_cached(query)?;
        let ids = statement.query_map([after], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    pub fn compare_with_total(&self, session_id: i64) -> Result<SessionComparison, ReadError> {
        let models = self.subjects()?;
        let subject = |id: Option<i64>| {
            let known = id.and_then(|id| models.get(&id));
            known.cloned().unwrap_or(Subject::UnnamedModel)
        };
        let Some(total) = self.current_total(session_id, |id| subject(Some(id)))? else {
            return Ok(SessionComparison::WithoutTotal);
        };
        let (latest_message_at, ..) = total.key;
        if self.has_message(ENDED_AFTER, session_id, latest_message_at.unwrap_or(Timestamp::MIN))? {
            return Ok(SessionComparison::Outdated);
        }
        if let Some(starts_at) = total.starts_at
            && self.has_message(USED_BEFORE, session_id, starts_at)?
        {
            return Ok(SessionComparison::Partial);
        }

        let names_no_model = total.by_model.contains_key(&Subject::UnnamedModel);
        let mut computed: BTreeMap<Subject, Computed> = BTreeMap::new();
        self.visit(
            &of_session_query::<rows::ModelCall>(),
            [session_id],
            |call: rows::ModelCall| {
                let subject = subject(call.model_id);
                if !call.withdrawn && (subject != Subject::UnnamedModel || names_no_model) {
                    computed.entry(subject).or_default().add(&(&call).into());
                }
                Ok::<_, ReadError>(())
            },
        )?;
        let overridden = self.models_with_override()?;
        let overridden: BTreeSet<_> = overridden.into_iter().map(|id| subject(Some(id))).collect();
        let has_overridden = computed.keys().any(|model| overridden.contains(model));
        let mut models = total.beside(computed);
        for (model, (_, recorded)) in &mut models {
            if overridden.contains(model) || (*model == Subject::WholeSession && has_overridden) {
                recorded.cost = None;
            }
        }
        Ok(SessionComparison::Current {
            latest_message_at,
            models,
        })
    }

    /// `None` if nothing is wrong with the session, or if it has no total that is current and covers all of it.
    pub fn defect(&self, session_id: i64) -> Result<Option<Defect>, ReadError> {
        let SessionComparison::Current { models, .. } = self.compare_with_total(session_id)? else {
            return Ok(None);
        };
        let numbers = models.iter().flat_map(|(subject, (computed, recorded))| {
            Measure::ALL
                .into_iter()
                .filter_map(move |measure| Some((subject, measure, computed.of(measure), recorded.of(measure)?)))
        });
        let exceeded = numbers.filter(|(.., computed, recorded)| excess(*computed, *recorded).is_some());
        let share = |computed: i128, recorded: i128| computed as f64 / recorded as f64;
        let Some((subject, measure, computed, recorded)) =
            exceeded.max_by(|one, other| share(one.2, one.3).total_cmp(&share(other.2, other.3)))
        else {
            return Ok(None);
        };
        let session = self
            .transaction
            .prepare_cached("SELECT agent_type, external_id FROM session WHERE id = ?1")?
            .query_row([session_id], |row| {
                Ok(SessionKey {
                    agent_type: row.get(0)?,
                    id: row.get(1)?,
                })
            })?;
        Ok(Some(Defect {
            session,
            model: match subject {
                Subject::Model(model) => Some(model.clone()),
                Subject::UnnamedModel | Subject::WholeSession => None,
            },
            measure,
            computed: u64::try_from(computed).unwrap_or(u64::MAX),
            recorded: u64::try_from(recorded).unwrap_or(u64::MAX),
        }))
    }

    fn has_message(&self, query: &str, session_id: i64, at: Timestamp) -> Result<bool, ReadError> {
        let mut statement = self.transaction.prepare_cached(query)?;
        Ok(statement.query_row(params![session_id, at], |row| row.get(0))?)
    }

    fn subjects(&self) -> Result<BTreeMap<i64, Subject>, ReadError> {
        let mut subjects = BTreeMap::new();
        self.all(|model: rows::Model| {
            subjects.insert(model.id, model.name.map_or(Subject::UnnamedModel, Subject::Model));
            Ok::<_, ReadError>(())
        })?;
        Ok(subjects)
    }

    fn current_total(&self, session_id: i64, subject: impl Fn(i64) -> Subject) -> Result<Option<Total>, ReadError> {
        let mut current: Option<Total> = None;
        self.visit(
            &of_session_query::<rows::RecordedTotal>(),
            [session_id],
            |row: rows::RecordedTotal| {
                let item = row.source_item_id;
                let parser_version = self.parser_version(item)?;
                let key = (
                    row.latest_message_at,
                    row.source_position,
                    parser_version,
                    Reverse(item),
                );
                let total = current.get_or_insert_with(|| Total {
                    key,
                    starts_at: row.starts_at,
                    by_model: BTreeMap::new(),
                });
                if key > total.key {
                    total.key = key;
                    total.starts_at = row.starts_at;
                    total.by_model.clear();
                }
                if key == total.key {
                    total.by_model.insert(subject(row.model_id), (&row).into());
                }
                Ok::<_, ReadError>(())
            },
        )?;
        Ok(current)
    }

    fn parser_version(&self, item: i64) -> Result<u32, ReadError> {
        let mut statement = self
            .transaction
            .prepare_cached("SELECT parser_version FROM source_item WHERE id = ?1")?;
        Ok(statement.query_row([item], |row| row.get(0))?)
    }

    fn models_with_override(&self) -> Result<Vec<i64>, ReadError> {
        let mut statement = self
            .transaction
            .prepare_cached("SELECT DISTINCT model_id FROM price WHERE origin = 'override' AND NOT withdrawn")?;
        let models = statement.query_map([], |row| row.get(0))?;
        Ok(models.collect::<rusqlite::Result<_>>()?)
    }
}
