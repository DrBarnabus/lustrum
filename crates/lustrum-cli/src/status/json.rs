//! What `status --json` prints. It is converted from the model's types, so that a change to the protocol doesn't change
//! it by itself.
//!
//! Times are in UTC, as RFC 3339.

use lustrum_format::release_page;
use lustrum_model as model;
use serde::Serialize;

use crate::{dates::utc as time, output::List};

#[derive(Debug, Serialize)]
pub struct Status {
    pub service: Versions,
    pub folders: Folders,
    pub configuration: Configuration,
    pub sources: Vec<Source>,
    /// `None` until they have been looked for.
    pub defects: Option<List<Defect>>,
    pub prices: Prices,
    /// `None` if newer releases aren't looked for.
    pub update: Option<Update>,
    pub storing_failure: Option<StoringFailure>,
}

#[derive(Debug, Serialize)]
pub struct Versions {
    pub program_version: String,
    pub protocol_version: u32,
    pub database_version: u32,
}

#[derive(Debug, Serialize)]
pub struct Folders {
    pub state: String,
    pub config: String,
    pub data: String,
    pub default_source: String,
}

#[derive(Debug, Serialize)]
pub struct Configuration {
    pub problem: Option<ConfigurationProblem>,
    pub waiting: Option<Waiting>,
    pub warnings: List<Warning>,
}

#[derive(Debug, Serialize)]
pub struct ConfigurationProblem {
    pub since: Option<String>,
    pub kind: &'static str,
    pub line: Option<u64>,
    pub column: Option<u64>,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Waiting {
    pub since: Option<String>,
    pub reason: &'static str,
    pub takes_effect_at: Option<String>,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Warning {
    pub kind: &'static str,
    pub line: Option<u64>,
    pub column: Option<u64>,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Source {
    pub name: String,
    pub path: String,
    pub mode: &'static str,
    /// `None` until it has been reached or found to be out of reach.
    pub state: Option<&'static str>,
    /// `None` unless it is online.
    pub following: Option<&'static str>,
    pub poll_reason: Option<&'static str>,
    pub has_sessions_folder: Option<bool>,
    pub up_to_date_since: Option<String>,
    pub reindexing_since: Option<String>,
    pub remaining: Option<Remaining>,
    pub unreadable: List<Unreadable>,
    pub unrecognised_files: List<String>,
    pub malformed_lines: List<MalformedLines>,
    pub unknown_types: List<UnknownType>,
}

#[derive(Debug, Serialize)]
pub struct Remaining {
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct Unreadable {
    pub path: String,
    pub error: &'static str,
}

#[derive(Debug, Serialize)]
pub struct MalformedLines {
    pub error: String,
    pub lines: u64,
    pub files: u64,
}

#[derive(Debug, Serialize)]
pub struct UnknownType {
    pub of: String,
    pub name: Option<String>,
    pub times: u64,
    pub files: u64,
}

#[derive(Debug, Serialize)]
pub struct Defect {
    pub agent_type: String,
    pub session: String,
    pub model: Option<String>,
    pub measure: &'static str,
    pub computed: u64,
    pub recorded: u64,
}

#[derive(Debug, Serialize)]
pub struct Prices {
    pub auto_update: bool,
    pub is_paused: bool,
    pub checking_since: Option<String>,
    pub checked_at: Option<String>,
    pub changed_at: Option<String>,
    pub problem: Option<PricesProblem>,
    pub skipped_models: List<String>,
}

#[derive(Debug, Serialize)]
pub struct PricesProblem {
    pub at: Option<String>,
    pub kind: &'static str,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Update {
    /// `None` unless there is a release newer than the service.
    pub version: Option<String>,
    /// What is new in it.
    pub page: Option<String>,
    pub checked_at: Option<String>,
    pub problem: Option<UpdateProblem>,
}

#[derive(Debug, Serialize)]
pub struct UpdateProblem {
    pub at: Option<String>,
    pub kind: &'static str,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct StoringFailure {
    pub since: Option<String>,
    pub reason: &'static str,
}

impl Status {
    pub fn new(status: model::ServiceStatus, limit: usize) -> Self {
        let model::ServiceStatus {
            program_version,
            protocol_version,
            database_version,
            folders,
            configuration,
            sources,
            defects,
            prices,
            update,
            storing_failure,
        } = status;
        let model::ServiceFolders {
            state,
            config,
            data,
            default_source,
        } = folders;
        Self {
            service: Versions {
                program_version,
                protocol_version,
                database_version,
            },
            folders: Folders {
                state,
                config,
                data,
                default_source,
            },
            configuration: configuration_of(configuration, limit),
            sources: sources.into_iter().map(|source| source_of(source, limit)).collect(),
            defects: defects.map(|defects| first_of(defects, limit, defect_of)),
            prices: prices_of(prices, limit),
            update: update.map(update_of),
            storing_failure: storing_failure.map(|model::StoringFailure { since, reason }| StoringFailure {
                since: time(since),
                reason: storing_failure_reason_of(reason),
            }),
        }
    }
}

fn first_of<T, U>(list: model::FirstOf<T>, limit: usize, convert: impl FnMut(T) -> U) -> List<U> {
    List {
        total: list.total,
        is_cut_by_limit: list.first.len() > limit,
        items: list.first.into_iter().take(limit).map(convert).collect(),
    }
}

fn configuration_of(configuration: model::ConfigurationStatus, limit: usize) -> Configuration {
    let model::ConfigurationStatus {
        problem,
        waiting,
        warnings,
    } = configuration;
    Configuration {
        problem: problem.map(
            |model::ConfigurationProblem {
                 since,
                 kind,
                 place,
                 message,
             }| ConfigurationProblem {
                since: time(since),
                kind: configuration_problem_of(kind),
                line: place.map(|place| place.line),
                column: place.map(|place| place.column),
                message,
            },
        ),
        waiting: waiting.map(
            |model::WaitingConfiguration {
                 since,
                 reason,
                 takes_effect_at,
                 message,
             }| Waiting {
                since: time(since),
                reason: waiting_reason_of(reason),
                takes_effect_at: takes_effect_at.and_then(time),
                message,
            },
        ),
        warnings: first_of(
            warnings,
            limit,
            |model::ConfigurationWarning { kind, place, message }| Warning {
                kind: configuration_warning_of(kind),
                line: place.map(|place| place.line),
                column: place.map(|place| place.column),
                message,
            },
        ),
    }
}

fn source_of(source: model::SourceStatus, limit: usize) -> Source {
    let model::SourceStatus {
        name,
        path,
        mode,
        state,
        following,
        has_sessions_folder,
        up_to_date_since,
        reindexing_since,
        remaining,
        unreadable,
        unrecognised_files,
        malformed_lines,
        unknown_types,
    } = source;
    let (following, poll_reason) = match following {
        None => (None, None),
        Some(model::Following::Watching) => (Some("watching"), None),
        Some(model::Following::Polling(reason)) => (Some("polling"), Some(poll_reason_of(reason))),
    };
    Source {
        name,
        path,
        mode: source_mode_of(mode),
        state: state.map(source_state_of),
        following,
        poll_reason,
        has_sessions_folder,
        up_to_date_since: up_to_date_since.and_then(time),
        reindexing_since: reindexing_since.and_then(time),
        remaining: remaining.map(|model::Remaining { files, bytes }| Remaining { files, bytes }),
        unreadable: first_of(unreadable, limit, |model::Unreadable { path, error }| Unreadable {
            path,
            error: unreadable_error_of(error),
        }),
        unrecognised_files: first_of(unrecognised_files, limit, |path| path),
        malformed_lines: List {
            total: malformed_lines.len() as u64,
            is_cut_by_limit: malformed_lines.len() > limit,
            items: malformed_lines
                .into_iter()
                .take(limit)
                .map(|model::MalformedLines { error, lines, files }| MalformedLines { error, lines, files })
                .collect(),
        },
        unknown_types: first_of(unknown_types, limit, |model::UnknownType { of, name, times, files }| {
            UnknownType { of, name, times, files }
        }),
    }
}

fn source_mode_of(value: model::SourceMode) -> &'static str {
    match value {
        model::SourceMode::Auto => "auto",
        model::SourceMode::Watch => "watch",
        model::SourceMode::Poll => "poll",
    }
}

fn source_state_of(value: model::SourceState) -> &'static str {
    match value {
        model::SourceState::Online => "online",
        model::SourceState::Offline => "offline",
    }
}

fn unreadable_error_of(value: model::UnreadableError) -> &'static str {
    match value {
        model::UnreadableError::PermissionDenied => "permission_denied",
        model::UnreadableError::Busy => "busy",
        model::UnreadableError::TimedOut => "timed_out",
        model::UnreadableError::Other => "other",
    }
}

fn waiting_reason_of(value: model::WaitingReason) -> &'static str {
    match value {
        model::WaitingReason::NamesNoSource => "names_no_source",
        model::WaitingReason::TakingUp => "taking_up",
        model::WaitingReason::NotStored => "not_stored",
    }
}

fn configuration_problem_of(value: model::ConfigurationProblemKind) -> &'static str {
    match value {
        model::ConfigurationProblemKind::Unreadable => "unreadable",
        model::ConfigurationProblemKind::Syntax => "syntax",
        model::ConfigurationProblemKind::WrongType => "wrong_type",
        model::ConfigurationProblemKind::UnknownKey => "unknown_key",
        model::ConfigurationProblemKind::InvalidSource => "invalid_source",
        model::ConfigurationProblemKind::InvalidPrice => "invalid_price",
        model::ConfigurationProblemKind::Other => "other",
    }
}

fn configuration_warning_of(value: model::ConfigurationWarningKind) -> &'static str {
    match value {
        model::ConfigurationWarningKind::UnknownKey => "unknown_key",
        model::ConfigurationWarningKind::UnknownRates => "unknown_rates",
        model::ConfigurationWarningKind::HiddenPrices => "hidden_prices",
    }
}

fn storing_failure_reason_of(value: model::StoringFailureReason) -> &'static str {
    match value {
        model::StoringFailureReason::DiskFull => "disk_full",
        model::StoringFailureReason::DatabaseLocked => "database_locked",
        model::StoringFailureReason::DatabaseReadOnly => "database_read_only",
        model::StoringFailureReason::DiskError => "disk_error",
        model::StoringFailureReason::Other => "other",
    }
}

fn price_check_problem_of(value: model::PriceCheckProblem) -> &'static str {
    match value {
        model::PriceCheckProblem::Unreachable => "unreachable",
        model::PriceCheckProblem::NotSecure => "not_secure",
        model::PriceCheckProblem::Refused => "refused",
        model::PriceCheckProblem::TimedOut => "timed_out",
        model::PriceCheckProblem::NotAList => "not_a_list",
        model::PriceCheckProblem::TooFewModels => "too_few_models",
        model::PriceCheckProblem::Interrupted => "interrupted",
        model::PriceCheckProblem::NotStored => "not_stored",
        model::PriceCheckProblem::Other => "other",
    }
}

fn update_check_problem_of(value: model::UpdateCheckProblem) -> &'static str {
    match value {
        model::UpdateCheckProblem::Unreachable => "unreachable",
        model::UpdateCheckProblem::NotSecure => "not_secure",
        model::UpdateCheckProblem::Refused => "refused",
        model::UpdateCheckProblem::TimedOut => "timed_out",
        model::UpdateCheckProblem::InvalidAnswer => "invalid_answer",
        model::UpdateCheckProblem::Other => "other",
    }
}

fn poll_reason_of(reason: model::PollReason) -> &'static str {
    match reason {
        model::PollReason::Configured => "configured",
        model::PollReason::RemoteFileSystem => "remote_file_system",
        model::PollReason::CannotWatch => "cannot_watch",
        model::PollReason::MissedChange => "missed_change",
    }
}

fn defect_of(defect: model::Defect) -> Defect {
    let model::Defect {
        session: model::SessionKey { agent_type, id },
        model,
        measure,
        computed,
        recorded,
    } = defect;
    let measure = match measure {
        model::Measure::Input => "input",
        model::Measure::Output => "output",
        model::Measure::CacheRead => "cache_read",
        model::Measure::CacheWrite => "cache_write",
        model::Measure::WebSearches => "web_searches",
        model::Measure::CostNanodollars => "cost_nanodollars",
    };
    Defect {
        agent_type,
        session: id,
        model,
        measure,
        computed,
        recorded,
    }
}

fn update_of(update: model::UpdateStatus) -> Update {
    let model::UpdateStatus {
        version,
        checked_at,
        problem,
    } = update;
    Update {
        page: version.as_deref().map(release_page),
        version,
        checked_at: checked_at.and_then(time),
        problem: problem.map(|model::UpdateProblem { at, kind, message }| UpdateProblem {
            at: time(at),
            kind: update_check_problem_of(kind),
            message,
        }),
    }
}

fn prices_of(prices: model::PricesStatus, limit: usize) -> Prices {
    let model::PricesStatus {
        auto_update,
        is_paused,
        checking_since,
        checked_at,
        changed_at,
        problem,
        skipped_models,
    } = prices;
    Prices {
        auto_update,
        is_paused,
        checking_since: checking_since.and_then(time),
        checked_at: checked_at.and_then(time),
        changed_at: changed_at.and_then(time),
        problem: problem.map(|model::PricesProblem { at, kind, message }| PricesProblem {
            at: time(at),
            kind: price_check_problem_of(kind),
            message,
        }),
        skipped_models: first_of(skipped_models, limit, |model| model),
    }
}
