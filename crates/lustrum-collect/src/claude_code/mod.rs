mod collector;
mod json;
mod metadata;
mod parser;
mod record;
mod report;
#[cfg(test)]
pub(crate) mod tests;
mod tool;
mod turn;
mod usage;

#[cfg(test)]
pub(crate) use collector::tests as collector_tests;
pub(crate) use collector::{Change, Watched};
pub use collector::{CollectError, Collected, Collector, Failure, Item, Scope};
pub use report::{MalformedLine, RecordError, Report, TypeOf, UnknownType};

/// Must be raised whenever the same records would be described differently, so that they are read again.
const PARSER_VERSION: u32 = 1;

/// Where in a repository Claude Code keeps the worktrees it makes.
pub(crate) const WORKTREE_FOLDER: &[&str] = &[".claude", "worktrees"];
