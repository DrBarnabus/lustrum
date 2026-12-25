mod json;
mod metadata;
mod parser;
mod record;
mod report;
#[cfg(test)]
mod tests;
mod tool;
mod turn;
mod usage;

pub use parser::{Parsed, Parser, State, WorkflowRun};
pub use report::{MalformedLine, RecordError, Report, TypeOf, UnknownType};
pub use turn::CurrentTurn;

/// Must be raised whenever the same records would be described differently, so that they are read again.
pub const PARSER_VERSION: u32 = 1;
