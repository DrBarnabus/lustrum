mod client_request;
mod collector;
mod json;
mod metadata;
mod parser;
mod record;
mod report;
mod running;
#[cfg(test)]
pub(crate) mod tests;
mod tool;
mod turn;
mod usage;

#[cfg(test)]
pub(crate) use collector::tests as collector_tests;
pub use collector::{
    BUFFER_LENGTH, CollectError, Collected, Collector, Failure, Finished, Item, MOST_READERS, Progress, Scope,
};
pub(crate) use collector::{Change, Watched};
pub use parser::Launch;
pub use report::{MalformedLine, RecordError, Report, TypeOf, UnknownType};
pub use running::{RunningSession, SignOfLife};
pub(crate) use running::{SessionFiles, process_of};

/// Must be raised whenever the same records would be described differently, so that they are read again. That includes
/// a type that becomes known.
pub const PARSER_VERSION: u32 = 2;

/// Where in a repository Claude Code keeps the worktrees it makes.
pub(crate) const WORKTREE_FOLDER: &[&str] = &[".claude", "worktrees"];
