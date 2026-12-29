mod sum;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    hash::Hash,
    ops::Range,
};

use duckdb::{Connection, params};
use lustrum_model::{Cost, Group, Timestamp, Totals};

use super::{
    grouping::{Grouping, Groups, Subject, id_list},
    selection::Selection,
};
use crate::{
    QueryError,
    rows::{self, rows},
};
use sum::Sum;

const IN_EITHER_PERIOD: &str = "occurred_at >= $1 AND occurred_at < $4 AND (occurred_at < $2 OR occurred_at >= $3)";

/// What was used in each bucket of a period, and in the whole period before it.
pub struct Usage {
    used: Vec<Used>,
}

rows! {
    /// What a thread used in one bucket with one model, on one branch and under one skill. The period before has no
    /// bucket.
    struct Used {
        bucket_starts_at: Option<i64>,
        session_id: i64,
        thread_id: i64,
        location_id: Option<i64>,
        skill_id: Option<i64>,
        model_id: Option<i64>,
        has_calls: bool,
        priced_calls: u64,
        cost_nanodollars: u64,
        unpriced_tokens: u64,
        input_tokens: u64,
        output_tokens: u64,
        thinking_tokens: Option<u64>,
        cache_read_tokens: u64,
        cache_write_5m_tokens: u64,
        cache_write_1h_tokens: u64,
    }
}

impl Used {
    fn subject(&self) -> Subject {
        Subject {
            session_id: Some(self.session_id),
            thread_id: Some(self.thread_id),
            location_id: self.location_id,
            skill_id: self.skill_id,
            model_id: self.model_id,
        }
    }
}

pub struct Cell {
    pub group: Group,
    pub bucket_starts_at: Timestamp,
    pub cost: Cost,
}

impl Usage {
    pub fn read(
        connection: &Connection,
        selection: &Selection,
        previous: Option<&Range<Timestamp>>,
        buckets: &[Timestamp],
        ends_at: Timestamp,
    ) -> Result<Self, QueryError> {
        let starts_at = buckets.first().copied().unwrap_or(ends_at);
        let previous = previous.cloned().unwrap_or(starts_at..starts_at);
        let buckets = id_list(buckets.iter().copied().map(Some));
        let mut statement = connection.prepare(&query(selection))?;
        let mut used = Vec::new();
        rows::read(
            &mut statement,
            params![previous.start, previous.end, starts_at, ends_at, buckets],
            |row| used.push(row),
        )?;
        Ok(Self { used })
    }

    /// Leaves active time at zero, as do the other totals here.
    pub fn period(&self) -> Result<Totals, QueryError> {
        self.total(|used| used.bucket_starts_at.is_some())
    }

    pub fn previous_period(&self) -> Result<Totals, QueryError> {
        self.total(|used| used.bucket_starts_at.is_none())
    }

    fn total(&self, is_included: impl Fn(&Used) -> bool) -> Result<Totals, QueryError> {
        let mut sum = Sum::default();
        for used in self.used.iter().filter(|used| is_included(used)) {
            sum.add(used)?;
        }
        Ok(sum.totals())
    }

    /// The totals of each bucket that has any, by when it starts.
    pub fn by_bucket(&self) -> Result<HashMap<Timestamp, Totals>, QueryError> {
        let sums = sums_by_key(self.used.iter(), |used| Ok(used.bucket_starts_at))?;
        Ok(sums
            .into_iter()
            .filter_map(|(starts_at, sum)| Some((starts_at?, sum.totals())))
            .collect())
    }

    /// Those that count in either period.
    pub fn sessions(&self) -> HashSet<i64> {
        self.used.iter().map(|used| used.session_id).collect()
    }

    pub fn by_session(&self) -> Result<HashMap<i64, Totals>, QueryError> {
        let sums = sums_by_key(self.used.iter(), |used| Ok(used.session_id))?;
        Ok(sums.into_iter().map(|(session, sum)| (session, sum.totals())).collect())
    }

    /// The known branches of each of these sessions that has any.
    pub fn branches(
        &self,
        connection: &Connection,
        sessions: &HashSet<i64>,
    ) -> Result<HashMap<i64, BTreeSet<String>>, QueryError> {
        let mut branches: HashMap<_, BTreeSet<_>> = HashMap::new();
        self.visit_groups(connection, sessions, Grouping::Branch, |used, group| {
            if let Group::Branch { branch: Some(name), .. } = group {
                branches.entry(used.session_id).or_default().insert(name.clone());
            }
        })?;
        Ok(branches)
    }

    /// How many subagents each of these sessions had, if any.
    pub fn subagents(&self, connection: &Connection, sessions: &HashSet<i64>) -> Result<HashMap<i64, u64>, QueryError> {
        let mut threads: HashMap<_, HashSet<_>> = HashMap::new();
        self.visit_groups(connection, sessions, Grouping::Subagent, |used, group| {
            if matches!(group, Group::SubagentType(_)) {
                threads.entry(used.session_id).or_default().insert(used.thread_id);
            }
        })?;
        let counts = threads.into_iter();
        Ok(counts
            .map(|(session, threads)| (session, threads.len() as u64))
            .collect())
    }

    fn visit_groups(
        &self,
        connection: &Connection,
        sessions: &HashSet<i64>,
        grouping: Grouping,
        mut visit: impl FnMut(&Used, &Group),
    ) -> Result<(), QueryError> {
        let used = self.used.iter().filter(|used| sessions.contains(&used.session_id));
        let groups = Groups::find(connection, grouping, used.clone().map(Used::subject))?;
        for used in used {
            visit(used, groups.of(used.subject())?);
        }
        Ok(())
    }

    pub fn by_group(&self, connection: &Connection, grouping: Grouping) -> Result<HashMap<Group, Totals>, QueryError> {
        let groups = self.groups(connection, grouping)?;
        let has_group =
            |used: &&Used| used.bucket_starts_at.is_some() && (grouping != Grouping::Model || used.has_calls);
        let sums = sums_by_key(self.used.iter().filter(has_group), |used| groups.of(used.subject()))?;
        Ok(sums
            .into_iter()
            .map(|(group, sum)| (group.clone(), sum.totals()))
            .collect())
    }

    pub fn costs(&self, connection: &Connection, grouping: Grouping) -> Result<Vec<Cell>, QueryError> {
        let groups = self.groups(connection, grouping)?;
        let calls = self.used.iter().filter(|used| used.has_calls);
        let sums = sums_by_key(calls, |used| Ok((groups.of(used.subject())?, used.bucket_starts_at)))?;
        let cells = sums.into_iter().filter_map(|((group, bucket_starts_at), sum)| {
            Some(Cell {
                group: group.clone(),
                bucket_starts_at: bucket_starts_at?,
                cost: sum.cost(),
            })
        });
        Ok(cells.collect())
    }

    fn groups(&self, connection: &Connection, grouping: Grouping) -> Result<Groups, QueryError> {
        Groups::find(connection, grouping, self.used.iter().map(Used::subject))
    }
}

fn sums_by_key<'a, K: Eq + Hash>(
    used: impl Iterator<Item = &'a Used>,
    key: impl Fn(&Used) -> Result<K, QueryError>,
) -> Result<HashMap<K, Sum>, QueryError> {
    let mut sums: HashMap<K, Sum> = HashMap::new();
    for used in used {
        sums.entry(key(used)?).or_default().add(used)?;
    }
    Ok(sums)
}

fn query(selection: &Selection) -> String {
    // A message without any model call still shows that its session was in use.
    let messages = if selection.has_models() {
        String::new()
    } else {
        format!(
            "UNION ALL BY NAME
             SELECT occurred_at, session_id, thread_id, location_id, skill_id, false AS is_call
             FROM message WHERE {IN_EITHER_PERIOD} {}",
            selection.of_facts()
        )
    };
    let used = format!(
        "SELECT occurred_at, session_id, thread_id, location_id, skill_id, model_id, true AS is_call,
                input_tokens, output_tokens, thinking_tokens, cache_read_tokens, cache_write_5m_tokens,
                cache_write_1h_tokens, cost_nanodollars
         FROM model_call WHERE {IN_EITHER_PERIOD} {} {}
         {messages}",
        selection.of_facts(),
        selection.of_models(),
    );
    // Only the period before is earlier than the first bucket.
    format!(
        "SELECT bucket_starts_at, session_id, thread_id, location_id, skill_id, model_id,
                bool_or(is_call) AS has_calls,
                count(cost_nanodollars)::UBIGINT AS priced_calls,
                coalesce(sum(cost_nanodollars), 0)::UBIGINT AS cost_nanodollars,
                coalesce(sum(input_tokens + output_tokens + cache_read_tokens + cache_write_5m_tokens
                             + cache_write_1h_tokens) FILTER (WHERE cost_nanodollars IS NULL), 0)::UBIGINT
                    AS unpriced_tokens,
                coalesce(sum(input_tokens), 0)::UBIGINT AS input_tokens,
                coalesce(sum(output_tokens), 0)::UBIGINT AS output_tokens,
                sum(thinking_tokens)::UBIGINT AS thinking_tokens,
                coalesce(sum(cache_read_tokens), 0)::UBIGINT AS cache_read_tokens,
                coalesce(sum(cache_write_5m_tokens), 0)::UBIGINT AS cache_write_5m_tokens,
                coalesce(sum(cache_write_1h_tokens), 0)::UBIGINT AS cache_write_1h_tokens
         FROM {} ASOF LEFT JOIN (SELECT unnest($5::BIGINT[]) AS bucket_starts_at) ON occurred_at >= bucket_starts_at
         GROUP BY bucket_starts_at, session_id, thread_id, location_id, skill_id, model_id",
        selection.in_hours(&used, "occurred_at"),
    )
}
