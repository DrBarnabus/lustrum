mod compactions;
mod events;
mod levels;

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use duckdb::Connection;
use lustrum_model::{
    Group, Timestamp,
    activity::{clipped, lengths, united_by_key},
};

use super::{
    grouping::{Grouping, Groups, Subject, id_list},
    selection::Selection,
};
use crate::{
    QueryError,
    rows::{self, rows},
};
pub use compactions::{Compaction, compactions};
pub use levels::{Level, active_ms, active_ms_by_bucket, heatmap, peaks};

/// Ordered by ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Message {
    id: i64,
    location_id: Option<i64>,
    skill_id: Option<i64>,
    passes_filter: bool,
}

/// When each thread was working within a range, as far as the work passes a filter.
pub struct Activity {
    work: Vec<Work>,
}

struct Work {
    session_id: i64,
    thread_id: i64,
    owner: Option<Message>,
    time: Range<Timestamp>,
}

impl Work {
    fn subject(&self) -> Subject {
        Subject {
            session_id: Some(self.session_id),
            thread_id: Some(self.thread_id),
            location_id: self.owner.and_then(|message| message.location_id),
            skill_id: self.owner.and_then(|message| message.skill_id),
            model_id: None,
        }
    }
}

rows! {
    struct CalledModel {
        message_id: i64,
        model_id: Option<i64>,
    }
}

impl Activity {
    pub fn read(connection: &Connection, selection: &Selection, range: &Range<Timestamp>) -> Result<Self, QueryError> {
        let has_work_without_message = selection.has_work_without_message(connection)?;
        let mut work = Vec::new();
        events::read_strands(connection, selection, range, |strand, stretches| {
            for stretch in stretches {
                let passes_filter = stretch
                    .owner
                    .map_or(has_work_without_message, |message| message.passes_filter);
                if let Some(time) = clipped(&stretch.time, range).filter(|_| passes_filter) {
                    work.extend(selection.within_hours(time).map(|time| Work {
                        session_id: strand.session_id,
                        thread_id: strand.thread_id,
                        owner: stretch.owner,
                        time,
                    }));
                }
            }
        })?;
        Ok(Self { work })
    }

    pub fn levels(&self) -> Vec<Level> {
        levels::levels(self.united_by_session().into_values().flatten())
    }

    /// Each session's active time, with overlaps within the session counted once.
    pub fn by_session(&self) -> HashMap<i64, u64> {
        lengths(self.united_by_session())
    }

    fn united_by_session(&self) -> HashMap<i64, Vec<Range<Timestamp>>> {
        united_by_key(self.work.iter().map(|work| (work.session_id, work.time.clone())))
    }

    /// Each group's active time, with overlaps within the group counted once.
    pub fn by_group(
        &self,
        connection: &Connection,
        selection: &Selection,
        grouping: Grouping,
    ) -> Result<HashMap<Group, u64>, QueryError> {
        let subjects = if grouping == Grouping::Model {
            self.subjects_by_model(&self.models(connection, selection)?)
        } else {
            self.work.iter().map(|work| (work.subject(), &work.time)).collect()
        };
        let groups = Groups::find(connection, grouping, subjects.iter().map(|(subject, _)| *subject))?;
        let grouped = subjects
            .into_iter()
            .map(|(subject, time)| Ok((groups.of(subject)?, time.clone())))
            .collect::<Result<Vec<_>, QueryError>>()?;
        Ok(lengths(united_by_key(grouped.into_iter()))
            .into_iter()
            .map(|(group, active_ms)| (group.clone(), active_ms))
            .collect())
    }

    /// Work counts once for each model that its owner called, and not at all if it called none.
    fn subjects_by_model(&self, models: &HashMap<i64, Vec<Option<i64>>>) -> Vec<(Subject, &Range<Timestamp>)> {
        let mut subjects = Vec::new();
        for work in &self.work {
            let models = work.owner.and_then(|message| models.get(&message.id));
            for &model_id in models.into_iter().flatten() {
                let subject = Subject {
                    model_id,
                    ..work.subject()
                };
                subjects.push((subject, &work.time));
            }
        }
        subjects
    }

    /// The chosen models that each message of the working threads called.
    fn models(
        &self,
        connection: &Connection,
        selection: &Selection,
    ) -> Result<HashMap<i64, Vec<Option<i64>>>, QueryError> {
        let threads: HashSet<_> = self.work.iter().map(|work| work.thread_id).collect();
        let mut statement = connection.prepare(&format!(
            "SELECT DISTINCT message_id, model_id FROM model_call
             WHERE thread_id IN (SELECT unnest($1::BIGINT[])) {}",
            selection.of_models()
        ))?;
        let mut models: HashMap<_, Vec<_>> = HashMap::new();
        rows::read(
            &mut statement,
            [id_list(threads.into_iter().map(Some))],
            |row: CalledModel| {
                models.entry(row.message_id).or_default().push(row.model_id);
            },
        )?;
        Ok(models)
    }
}
