//! Compares what Lustrum computes from Claude Code's transcripts with the totals that Claude Code recorded itself.
//! What it prints holds only numbers, model names and fixed text, so it can be shared.

mod compare;
mod import;
mod limits;
mod report;
#[cfg(test)]
mod tests;

use std::{
    env, io,
    path::{self, Path, PathBuf},
    process::ExitCode,
};

use clap::Parser;
use lustrum_collect::claude_code::CollectError;
use lustrum_prices::{PriceFile, PriceFileError};
use lustrum_store::{OpenError, ReadError, ReadOnlyStore, WriteError};

use compare::Comparison;
use import::Skipped;

/// Compares computed with recorded totals, and fails if they differ by more than they may, or if too much is left out.
#[derive(Parser)]
struct Arguments {
    /// The Claude Code folder, which is only read. It is CLAUDE_CONFIG_DIR or ~/.claude if not given.
    folder: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
enum ReconcileError {
    #[error("the user's home folder can't be found, so the Claude Code folder must be given")]
    HomeUnknown,
    #[error("the path of the Claude Code folder can't be used")]
    Path,
    #[error("a temporary folder can't be made or deleted: {0}")]
    TemporaryFolder(io::ErrorKind),
    #[error("the bundled prices can't be read: {0}")]
    Prices(#[from] PriceFileError),
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error(transparent)]
    Write(#[from] WriteError),
    #[error(transparent)]
    Collect(#[from] CollectError<WriteError>),
    #[error(transparent)]
    Read(#[from] ReadError),
}

fn main() -> ExitCode {
    match claude_folder(Arguments::parse().folder).and_then(|folder| reconcile(&folder)) {
        Ok((comparison, skipped)) => {
            print!("{}", report::describe(&comparison, &skipped));
            if limits::are_met(&comparison, &skipped) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn claude_folder(given: Option<PathBuf>) -> Result<PathBuf, ReconcileError> {
    let configured = || env::var_os("CLAUDE_CONFIG_DIR").filter(|folder| !folder.is_empty());
    let folder = match given.or_else(|| configured().map(PathBuf::from)) {
        Some(folder) => folder,
        None => env::home_dir().ok_or(ReconcileError::HomeUnknown)?.join(".claude"),
    };
    path::absolute(folder).map_err(|_| ReconcileError::Path)
}

fn reconcile(folder: &Path) -> Result<(Comparison, Skipped), ReconcileError> {
    let failed = |error: io::Error| ReconcileError::TemporaryFolder(error.kind());
    let temporary = tempfile::tempdir().map_err(failed)?;
    let result = import_and_compare(folder, &temporary.path().join("reconcile.db"));
    let deleted = temporary.close().map_err(failed);
    let compared = result?;
    deleted?;
    Ok(compared)
}

fn import_and_compare(folder: &Path, database: &Path) -> Result<(Comparison, Skipped), ReconcileError> {
    let prices = PriceFile::bundled()?.prices;
    let skipped = import::import(folder, database, &prices)?;
    let comparison = compare::compare(&ReadOnlyStore::open(database)?.snapshot()?, &prices)?;
    Ok((comparison, skipped))
}
