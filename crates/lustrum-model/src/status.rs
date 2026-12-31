use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::{
    DateRange, Defect, Following, PriceCheckProblem, Remaining, SourceMode, SourceState, Timestamp, named::named,
};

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
    pub configuration: ConfigurationStatus,
    /// In the order of the configuration.
    pub sources: Vec<SourceStatus>,
    /// Only sessions whose recorded total is current and covers the whole session can have one. `None` until they have
    /// been looked for, which waits until nothing is being imported from any source that answers. They are then looked
    /// for again shortly after every change. The largest excess, compared with what was recorded, comes first.
    pub defects: Option<FirstOf<Defect>>,
    pub prices: PricesStatus,
    /// `None` if the service doesn't look for newer releases, because the configuration says so or because it doesn't belong
    /// to an installed Lustrum.
    pub update: Option<UpdateStatus>,
    /// `None` unless something could not be stored and still has to be. It is tried again.
    pub storing_failure: Option<StoringFailure>,
}

/// Changes to `config.toml` take effect within seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigurationStatus {
    /// `None` unless the file can't be understood. The last configuration that could be is in use until it can.
    pub problem: Option<ConfigurationProblem>,
    /// `None` unless a change is understood, but not in use yet. If there is no problem either, the file is in use as it
    /// was a few seconds ago.
    pub waiting: Option<WaitingConfiguration>,
    /// What the user may not have meant in the configuration that is in use.
    pub warnings: FirstOf<ConfigurationWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingConfiguration {
    pub since: Timestamp,
    pub reason: WaitingReason,
    /// `None` if it takes effect as soon as it can.
    pub takes_effect_at: Option<Timestamp>,
    /// In English, but without that time.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum WaitingReason {
    /// The file no longer names a source, so the user's own Claude Code folder is about to be collected instead.
    NamesNoSource,
    /// It is being taken up. Pricing everything again can take several seconds.
    TakingUp,
    /// It couldn't be stored, which is tried again.
    NotStored,
}

named!(WaitingReason);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigurationWarning {
    pub kind: ConfigurationWarningKind,
    /// `None` if the message says where it is.
    pub place: Option<Place>,
    /// In English, and complete without the rest.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ConfigurationWarningKind {
    /// A key that isn't known has no effect.
    UnknownKey,
    /// A price leaves out rates, so calls that need them have no cost.
    UnknownRates,
    /// A price hides something that Lustrum knows about the price of its model and that it can't say itself.
    HiddenPrices,
}

named!(ConfigurationWarningKind);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigurationProblem {
    /// When the file could first not be understood. Another problem may have been found meanwhile.
    pub since: Timestamp,
    pub kind: ConfigurationProblemKind,
    /// `None` if the message says where the problem is, or if it concerns the whole file.
    pub place: Option<Place>,
    /// In English, and complete without the rest.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ConfigurationProblemKind {
    /// The file or its folder can't be read.
    Unreadable,
    /// It isn't TOML.
    Syntax,
    WrongType,
    /// A key that isn't known could be a source that is misspelt.
    UnknownKey,
    InvalidSource,
    InvalidPrice,
    Other,
}

named!(ConfigurationProblemKind);

/// In a text file, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub line: u64,
    pub column: u64,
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

/// How looking for newer prices than the bundled ones goes, which are downloaded from LiteLLM's public list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricesStatus {
    /// Whether they are looked for every 24 hours, as the configuration says. Otherwise that only happens when a client asks.
    pub auto_update: bool,
    /// Whether that waits, because `config.toml` isn't in use as it is now: it has a problem, names no source any more or
    /// has only just changed. A client can still ask.
    pub is_paused: bool,
    /// `None` unless they are being looked for right now.
    pub checking_since: Option<Timestamp>,
    /// The last time that this succeeded, whether or not anything was new. `None` if it never has.
    pub checked_at: Option<Timestamp>,
    /// The last time that it brought other prices than before. `None` if it never has.
    pub changed_at: Option<Timestamp>,
    /// `None` unless it failed the last time. The prices from before stay in use.
    pub problem: Option<PricesProblem>,
    /// The models that kept what they had the last time that it succeeded, because the price listed for them can't be
    /// read or can't be right.
    pub skipped_models: FirstOf<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricesProblem {
    pub at: Timestamp,
    pub kind: PriceCheckProblem,
    /// In English, and complete without the rest.
    pub message: String,
}

/// Whether there is a newer Lustrum, which is looked for once a day.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatus {
    /// Of the latest release, such as `0.2.1`. `None` unless it is newer than this service, as far as anyone knows.
    pub version: Option<String>,
    /// The last time that looking for it succeeded, whether or not there was a newer one. `None` if it never has.
    pub checked_at: Option<Timestamp>,
    /// `None` unless it failed the last time. It is tried again after an hour.
    pub problem: Option<UpdateProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateProblem {
    pub at: Timestamp,
    pub kind: UpdateCheckProblem,
    /// In English, and complete without the rest.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum UpdateCheckProblem {
    /// GitHub or a proxy can't be reached.
    Unreachable,
    /// There is no secure connection to GitHub, for example because its certificate isn't trusted.
    NotSecure,
    /// GitHub doesn't tell, for example because it was asked too often from the same address.
    Refused,
    TimedOut,
    /// What GitHub sent doesn't name a release of Lustrum.
    InvalidAnswer,
    /// The service couldn't finish asking, for a reason of its own.
    Other,
}

named!(UpdateCheckProblem);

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

impl<T> Default for FirstOf<T> {
    fn default() -> Self {
        Self {
            total: 0,
            first: Vec::new(),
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
