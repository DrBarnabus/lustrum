use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::{DateRange, Defect, Following, Remaining, SourceMode, SourceState, Timestamp, named::named};

/// Reads files that are still there again from the start. What is stored from others is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReindexRequest {
    /// The name of the only source to read, or `None` for every source.
    #[serde(default)]
    pub source: Option<String>,
    /// Only files with anything in them that may have happened then. A missing date is no limit.
    #[serde(default)]
    pub dates: DateRange,
    /// An IANA name, such as `Europe/London`. The dates are local to it.
    pub time_zone: String,
}

/// What the service is doing, and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub program_version: String,
    pub protocol_version: u32,
    pub database_version: u32,
    pub folders: ServiceFolders,
    /// In the order of the configuration.
    pub sources: Vec<SourceStatus>,
    /// Only sessions whose recorded total is current can have one. `None` until they have been looked for, which waits
    /// until nothing is being imported from any source that answers. They are then looked for again shortly after every
    /// change. The largest excess, compared with what was recorded, comes first.
    pub defects: Option<FirstOf<Defect>>,
    /// `None` unless something could not be stored and still has to be. It is tried again.
    pub storing_failure: Option<StoringFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoringFailure {
    pub since: Timestamp,
    /// As of the last time that it was tried.
    pub reason: StoringFailureReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum StoringFailureReason {
    DiskFull,
    /// Another program is using the database.
    DatabaseLocked,
    DatabaseReadOnly,
    /// The operating system could not read or write the database.
    DiskError,
    Other,
}

named!(StoringFailureReason);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceFolders {
    pub state: String,
    pub config: String,
    pub data: String,
    /// The one that is collected if the configuration names no source.
    pub default_source: String,
}

/// The lists say what was found the last time that each part of the source was looked at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceStatus {
    pub name: String,
    pub path: String,
    pub mode: SourceMode,
    /// `None` until it has been reached or found to be out of reach.
    pub state: Option<SourceState>,
    /// `None` unless it is online.
    pub following: Option<Following>,
    /// Whether it has the folder that its sessions are kept in, which a new one only gets with its first session. `None`
    /// unless it is online.
    pub has_sessions_folder: Option<bool>,
    /// Since when everything that it had when it came online is stored, apart from what is unreadable. Later changes are
    /// stored as they are noticed. `None` until then, and while it is offline.
    pub up_to_date_since: Option<Timestamp>,
    /// When it was asked for a reindex that hasn't ended. One that is asked for meanwhile follows it.
    pub reindexing_since: Option<Timestamp>,
    /// `None` as long as it isn't known, because it hasn't been listed or is offline.
    pub remaining: Option<Remaining>,
    /// Files and folders that can't be read. They are tried again.
    pub unreadable: FirstOf<Unreadable>,
    /// The paths of files in the folders of sessions that Lustrum doesn't know, and doesn't read.
    pub unrecognised_files: FirstOf<String>,
    pub malformed_lines: Vec<MalformedLines>,
    /// Records, or parts of them, of a type that this version of Lustrum has never heard of. The most frequent come first.
    pub unknown_types: FirstOf<UnknownType>,
}

/// The start of a list that can have any length.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstOf<T> {
    /// How many there are, including those that are left out.
    pub total: u64,
    pub first: Vec<T>,
}

impl<T> FirstOf<T> {
    pub const MOST: usize = 100;

    pub fn new(all: impl ExactSizeIterator<Item = T>) -> Self {
        Self {
            total: all.len() as u64,
            first: all.take(Self::MOST).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreadable {
    /// Relative to the source, with `/` between names.
    pub path: String,
    pub error: UnreadableError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum UnreadableError {
    PermissionDenied,
    /// Another program is using it.
    Busy,
    TimedOut,
    Other,
}

named!(UnreadableError);

/// Lines that are malformed in the same way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MalformedLines {
    pub error: String,
    pub lines: u64,
    /// How many files they are in.
    pub files: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnknownType {
    /// What kind of thing has the type, such as `record`.
    pub of: String,
    /// `None` if it has none, or one that may be content.
    pub name: Option<String>,
    pub times: u64,
    /// How many files they are in.
    pub files: u64,
}
