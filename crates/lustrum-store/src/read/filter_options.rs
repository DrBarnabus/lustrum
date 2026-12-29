use lustrum_model::{FilterOptions, WorktreeOption};
use rusqlite::{Row, types::FromSql};

use super::Snapshot;
use crate::ReadError;

/// Not every known model has been called, because a price alone makes one known.
const MODELS: &str = "SELECT name FROM model WHERE id IN (SELECT model_id FROM model_call WHERE NOT withdrawn)";

const BRANCHES: &str = "SELECT DISTINCT branch FROM location WHERE branch <> ''";

const WORKTREES: &str = "SELECT DISTINCT worktree, host FROM location WHERE worktree IS NOT NULL";

impl Snapshot<'_> {
    pub fn filter_options(&self) -> Result<FilterOptions, ReadError> {
        let mut models: Vec<String> = self.column(MODELS)?;
        models.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
        let mut branches: Vec<String> = self.column(BRANCHES)?;
        branches.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
        let mut worktrees = self.values(WORKTREES, |row| {
            let host: String = row.get("host")?;
            Ok(WorktreeOption {
                path: row.get("worktree")?,
                host: (!host.is_empty()).then_some(host),
            })
        })?;
        worktrees.sort_by_cached_key(|worktree| {
            let path = worktree.path.to_lowercase();
            (path, worktree.path.clone(), worktree.host.clone())
        });
        Ok(FilterOptions {
            models,
            branches,
            worktrees,
        })
    }

    fn column<T: FromSql>(&self, query: &str) -> Result<Vec<T>, ReadError> {
        self.values(query, |row| row.get(0))
    }

    fn values<T>(&self, query: &str, read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>) -> Result<Vec<T>, ReadError> {
        let mut statement = self.transaction.prepare_cached(query)?;
        let values = statement.query_map([], read)?;
        Ok(values.collect::<rusqlite::Result<_>>()?)
    }
}
