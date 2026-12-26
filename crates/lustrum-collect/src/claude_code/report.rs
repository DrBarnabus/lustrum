use std::collections::BTreeMap;

use lustrum_model::SkipReason;
use serde_json::error::Category;

/// What was skipped. It never quotes the transcript, so it is safe to log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub malformed_lines: Vec<MalformedLine>,
    /// What is wrong with the file that describes a subagent.
    pub malformed_metadata: Option<RecordError>,
    /// How often each was seen.
    pub unknown_types: BTreeMap<UnknownType, u64>,
    /// Answers to client requests that aren't known, and so neither is their model.
    pub unmatched_answers: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MalformedLine {
    pub position: u64,
    pub error: RecordError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    #[error("the record is cut off")]
    CutOff,
    #[error("the record isn't valid JSON")]
    InvalidJson,
    #[error("a value has the wrong type or is out of range")]
    UnexpectedValue,
    #[error("a required value is missing")]
    MissingValue,
    #[error("neither the record nor any before it has a usable time")]
    UnknownTime,
}

/// Leaves out the message of the original error, which can quote the record.
impl From<serde_json::Error> for RecordError {
    fn from(error: serde_json::Error) -> Self {
        match error.classify() {
            Category::Eof => Self::CutOff,
            Category::Syntax | Category::Io => Self::InvalidJson,
            Category::Data => Self::UnexpectedValue,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnknownType {
    pub of: TypeOf,
    /// `None` if it has none, or one that doesn't look like the name of a type and so may be content.
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TypeOf {
    Record,
    SystemRecord,
    /// An entry in the usage of a message, which may be a model call that isn't counted.
    UsageEntry,
    /// What Claude Code made a request of its own for.
    ClientRequest,
    /// Whose records a compaction was made from, if that isn't exactly one thread.
    CompactedThread,
}

impl RecordError {
    pub fn name(self) -> &'static str {
        match self {
            Self::CutOff => "cut_off",
            Self::InvalidJson => "invalid_json",
            Self::UnexpectedValue => "unexpected_value",
            Self::MissingValue => "missing_value",
            Self::UnknownTime => "unknown_time",
        }
    }
}

impl TypeOf {
    pub fn name(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::SystemRecord => "system_record",
            Self::UsageEntry => "usage_entry",
            Self::ClientRequest => "client_request",
            Self::CompactedThread => "compacted_thread",
        }
    }
}

impl UnknownType {
    pub(super) fn new(of: TypeOf, name: Option<&str>) -> Self {
        let name = name.filter(|name| looks_like_a_type(name)).map(str::to_owned);
        Self { of, name }
    }
}

impl From<RecordError> for SkipReason {
    fn from(error: RecordError) -> Self {
        Self::Malformed {
            error: error.name().to_owned(),
        }
    }
}

impl From<&UnknownType> for SkipReason {
    fn from(unknown: &UnknownType) -> Self {
        Self::UnknownType {
            of: unknown.of.name().to_owned(),
            name: unknown.name.clone(),
        }
    }
}

pub(super) fn looks_like_a_type(name: &str) -> bool {
    const LONGEST_NAME: usize = 40;
    const MOST_WORDS: usize = 4;

    let words = || name.split(['-', '_']);
    name.len() <= LONGEST_NAME
        && words().count() <= MOST_WORDS
        && words().all(|word| !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase()))
}
