use std::path::Path;

use lustrum_collect::claude_code::{Collected, Collector, Item, Scope};
use lustrum_model::{Price, PriceOrigin, Source, SourceMode, SourceState};
use lustrum_store::{Store, WriteError};

use crate::ReconcileError;

const SOURCE: &str = "reconcile";

/// What wasn't used, and so may be missing from the computed numbers.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Those that can't be read.
    pub files: usize,
    /// Malformed ones.
    pub lines: usize,
    /// Malformed files that describe a subagent.
    pub metadata: usize,
    /// Records and parts of them that are of a type never seen before.
    pub unknown: u64,
    /// Answers to client requests that aren't known, which have no model.
    pub unmatched_answers: u64,
    /// Files of sessions that nobody reads.
    pub unread_files: usize,
}

pub fn import(folder: &Path, database: &Path, prices: &[Price]) -> Result<Skipped, ReconcileError> {
    let mut store = Store::open(database)?;
    store.replace_prices(PriceOrigin::Bundled, prices)?;
    let source = Source {
        name: SOURCE.to_owned(),
        path: folder.to_str().ok_or(ReconcileError::Path)?.to_owned(),
        agent_type: "claude-code".to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Online,
    };
    store.register_source(&source)?;

    let mut skipped = Skipped::default();
    let mut collector = Collector::new(&source, []);
    let failures = collector.collect(Scope::Everything, |collected| {
        match collected {
            Collected::Read(items) => {
                for Item { report, .. } in &items {
                    skipped.lines += report.malformed_lines.len();
                    skipped.metadata += usize::from(report.malformed_metadata.is_some());
                    skipped.unmatched_answers += report.unmatched_answers;
                    skipped.unknown += report.unknown_types.values().sum::<u64>();
                }
                store.apply_all(items.iter().map(|item| &item.batch))?;
            }
            Collected::Gone(items) => store.mark_expired(SOURCE, &items)?,
        }
        Ok::<_, WriteError>(())
    })?;
    Ok(Skipped {
        files: failures.len(),
        unread_files: collector.unread_files().count(),
        ..skipped
    })
}
