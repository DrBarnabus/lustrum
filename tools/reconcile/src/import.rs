use std::path::Path;

use lustrum_collect::claude_code::{Collected, Collector, Scope};
use lustrum_model::{Price, PriceOrigin, Source, SourceMode, SourceState};
use lustrum_store::{Store, WriteError};

use crate::ReconcileError;

const SOURCE: &str = "reconcile";

/// What couldn't be used, and so may be missing from the computed numbers.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    pub files: usize,
    pub lines: usize,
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

    let mut lines = 0;
    let failures = Collector::new(&source, []).collect(Scope::Everything, |collected| {
        match collected {
            Collected::Read(items) => {
                lines += items
                    .iter()
                    .map(|item| item.report.malformed_lines.len())
                    .sum::<usize>();
                store.apply_all(items.iter().map(|item| &item.batch))?;
            }
            Collected::Gone(items) => store.mark_expired(SOURCE, &items)?,
        }
        Ok::<_, WriteError>(())
    })?;
    Ok(Skipped {
        files: failures.len(),
        lines,
    })
}
