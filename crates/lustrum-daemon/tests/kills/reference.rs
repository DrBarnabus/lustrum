//! The same batches applied to another database, by a process that is never killed.

use std::{fs, iter::Peekable, path::Path};

use lustrum_dataset::{Live, Spec};
use lustrum_model::Batch;
use lustrum_store::Store;

use crate::support::Home;

/// The two databases must be the same but for this, which is random.
const RANDOM_TABLE: &str = "write_run";

pub fn is_stored(store: &Store, batch: &Batch) -> bool {
    let item = store.source_item(&batch.source, &batch.item).unwrap();
    item.is_some_and(|item| item.checkpoint == batch.checkpoint)
}

pub struct Reference {
    // Closed before its folder is removed, because Windows can't remove a file that is open.
    store: Store,
    home: Home,
    upcoming: Peekable<Live>,
    applied: u64,
}

impl Reference {
    /// Starts from a database that isn't in use.
    pub fn new(start: &Home, spec: Spec) -> Self {
        let home = Home::new();
        fs::copy(start.data().database(), home.data().database()).unwrap();
        Self {
            store: home.store(),
            home,
            upcoming: lustrum_dataset::live(spec).peekable(),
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
