//! The same batches applied to another database, by a process that is never killed.

use std::{fs, iter::Peekable, path::Path};

use lustrum_dataset::Spec;
use lustrum_model::{Batch, SkipReason, Skipped};
use lustrum_store::Store;

use crate::support::Home;

/// The two databases must be the same but for this, which is random.
const RANDOM_TABLE: &str = "write_run";

const BATCHES_BETWEEN_SKIPPED_RECORDS: u64 = 5;

/// What is committed one after another. The dataset has nothing that a parser would skip, so that is added.
pub fn batches(spec: Spec) -> impl Iterator<Item = Batch> {
    (0..).zip(lustrum_dataset::live(spec)).map(|(number, mut batch)| {
        let position = batch.messages.last().map(|message| message.positions.last);
        if let Some(position) = position.filter(|_| number % BATCHES_BETWEEN_SKIPPED_RECORDS == 0) {
            let unknown = SkipReason::UnknownType {
                of: "record".to_owned(),
                name: Some("fruit-basket".to_owned()),
            };
            let malformed = SkipReason::Malformed {
                error: "cut_off".to_owned(),
            };
            batch.skipped = [unknown, malformed]
                .map(|reason| Skipped {
                    reason,
                    positions: vec![position],
                })
                .into();
        }
        batch
    })
}

pub fn is_stored(store: &Store, batch: &Batch) -> bool {
    let item = store.source_item(&batch.source, &batch.item).unwrap();
    item.is_some_and(|item| item.checkpoint == batch.checkpoint)
}

pub struct Reference {
    // Closed before its folder is removed, because Windows can't remove a file that is open.
    store: Store,
    home: Home,
    upcoming: Peekable<Box<dyn Iterator<Item = Batch>>>,
    applied: u64,
}

impl Reference {
    /// Starts from a database that isn't in use.
    pub fn new(start: &Home, spec: Spec) -> Self {
        let home = Home::new();
        fs::copy(start.data().database(), home.data().database()).unwrap();
        let upcoming: Box<dyn Iterator<Item = Batch>> = Box::new(batches(spec));
        Self {
            store: home.store(),
            home,
            upcoming: upcoming.peekable(),
            applied: 0,
        }
    }

    pub fn advance_to(&mut self, batch: u64) {
        while self.applied < batch {
            self.apply_next();
        }
    }

    fn apply_next(&mut self) {
        self.store.apply(&self.upcoming.next().unwrap()).unwrap();
        self.applied += 1;
    }

    pub fn advance_if_stored_in(&mut self, database: &Store) -> bool {
        let is_stored = is_stored(database, self.upcoming.peek().unwrap());
        if is_stored {
            self.apply_next();
        }
        is_stored
    }

    /// How many records were skipped in what has been applied.
    pub fn skipped_records(&self) -> u32 {
        let connection = rusqlite::Connection::open(self.home.data().database()).unwrap();
        connection
            .query_row("SELECT coalesce(sum(times), 0) FROM skipped", [], |row| row.get(0))
            .unwrap()
    }

    #[track_caller]
    pub fn assert_same_database(&self, database: &Path) {
        let connection = rusqlite::Connection::open(self.home.data().database()).unwrap();
        connection
            .execute("ATTACH ?1 AS other", [database.to_str().unwrap()])
            .unwrap();
        let tables = |schema: &str| -> Vec<String> {
            connection
                .prepare(&format!(
                    "SELECT name FROM {schema}.sqlite_schema WHERE type = 'table' ORDER BY name"
                ))
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let expected = tables("main");
        assert_eq!(tables("other"), expected);
        for table in expected.iter().filter(|table| *table != RANDOM_TABLE) {
            let only_in = |one: &str, other: &str| -> i64 {
                let query =
                    format!("SELECT count(*) FROM (SELECT * FROM {one}.{table} EXCEPT SELECT * FROM {other}.{table})");
                connection.query_row(&query, [], |row| row.get(0)).unwrap()
            };
            let (missing, unexpected) = (only_in("main", "other"), only_in("other", "main"));
            assert_eq!((missing, unexpected), (0, 0), "missing and unexpected rows in {table}");
        }
    }
}
