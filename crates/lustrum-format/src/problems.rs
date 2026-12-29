//! What is wrong with the service, and what to do about it, in the same words everywhere.

use lustrum_model::{
    ConfigurationProblemKind, ConfigurationStatus, ConfigurationWarning, ConfigurationWarningKind, Defect, FirstOf,
    PricesStatus, ServiceStatus, SourceState, SourceStatus, StoringFailure, StoringFailureReason, Timestamp,
    UnreadableError, WaitingReason,
};

use crate::counted;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub kind: ProblemKind,
    /// Begins with a capital, unless that would change a name, and has no full stop.
    pub what: String,
    /// One or more sentences.
    pub next_step: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    NotStored,
    SourceOffline,
    SourceWithoutSessions,
    UnreadableFiles,
    /// `config.toml` can't be understood or isn't in use.
    Configuration,
    /// A change to `config.toml` is being taken up, which passes by itself.
    ConfigurationTakenUp,
    UnknownKey,
    /// What a price in `config.toml` leaves out or hides, which can be meant.
    PriceOverride,
    NewPrices,
    /// Only while something is wrong with the configuration as well, or shortly after it has changed.
    PricesPaused,
    /// More was counted for a session than it recorded.
    CountsTooMuch,
}

/// Those of the wanted kinds, the most important first. `at` writes a time. Of the warnings about the configuration, and of
/// the models whose price is wrong, at most `most` are named and the rest only counted.
pub fn problems(
    status: &ServiceStatus,
    is_wanted: impl Fn(ProblemKind) -> bool,
    most: usize,
    at: impl Fn(Timestamp) -> String,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    problems.extend(status.storing_failure.map(|failure| not_stored(failure, &at)));
    for source in &status.sources {
        problems.extend(of_source(source));
    }
    of_configuration(&status.configuration, &at, &mut problems);
    of_warnings(&status.configuration.warnings, &is_wanted, most, &mut problems);
    of_prices(&status.prices, most, &at, &mut problems);
    let defects = status.defects.as_ref().map(|defects| defects.first.as_slice());
    problems.extend(counts_too_much(defects.unwrap_or_default()));
    problems.retain(|problem| is_wanted(problem.kind));
    problems
}

fn problem(kind: ProblemKind, what: impl Into<String>, next_step: impl Into<String>) -> Problem {
    Problem {
        kind,
        what: what.into(),
        next_step: next_step.into(),
    }
}

fn not_stored(failure: StoringFailure, at: impl Fn(Timestamp) -> String) -> Problem {
    let (because, what_to_do) = match failure.reason {
        StoringFailureReason::DiskFull => (", because the disk is full", "Free some space"),
        StoringFailureReason::DatabaseLocked => (", because another program is using the database", "Close it"),
        StoringFailureReason::DatabaseReadOnly => (", because the database is read-only", "Make it writable"),
        StoringFailureReason::DiskError => (
            ", because the database can't be read or written",
            "Check the disk and the logs",
        ),
        StoringFailureReason::Other => ("", "The logs, beside the database, say why"),
    };
    problem(
        ProblemKind::NotStored,
        format!("Nothing can be stored since {}{because}", at(failure.since)),
        format!("{what_to_do}. It is tried again."),
    )
}

fn of_source(source: &SourceStatus) -> impl Iterator<Item = Problem> {
    let name = &source.name;
    let offline = (source.state == Some(SourceState::Offline)).then(|| {
        problem(
            ProblemKind::SourceOffline,
            format!("{name} is out of reach"),
            "Check that its folder can be reached. Lustrum tries again every minute, and keeps what it has read.",
        )
    });
    let without_sessions = (source.has_sessions_folder == Some(false)).then(|| {
        problem(
            ProblemKind::SourceWithoutSessions,
            format!("{name} has no sessions yet"),
            "If it isn't new, check its path.",
        )
    });
    [offline, without_sessions, unreadable(source)].into_iter().flatten()
}

fn unreadable(source: &SourceStatus) -> Option<Problem> {
    let files = &source.unreadable;
    let first = files.first.first()?.error;
    let is_shared = files.first.iter().all(|file| file.error == first);
    let (them, they_are) = if files.total == 1 {
        ("it", "It is")
    } else {
        ("them", "They are")
    };
    let why = match first {
        _ if !is_shared => "`lustrum status` says why.".to_owned(),
        UnreadableError::Busy => format!("Another program is using {them}."),
        UnreadableError::PermissionDenied => format!("Check that you may read {them}."),
        UnreadableError::TimedOut => format!("Reading {them} took too long."),
        UnreadableError::Other => "Check the disk and the logs.".to_owned(),
    };
    Some(problem(
        ProblemKind::UnreadableFiles,
        format!("{} of {} can't be read", counted(files.total, "file"), source.name),
        format!("{why} {they_are} tried again."),
    ))
}

fn of_configuration(
    configuration: &ConfigurationStatus,
    at: impl Fn(Timestamp) -> String,
    problems: &mut Vec<Problem>,
) {
    if let Some(found) = &configuration.problem {
        let since = at(found.since);
        let (what, next_step) = match (found.kind, found.place, found.message.split_once(": ")) {
            (ConfigurationProblemKind::Syntax, Some(place), Some((_, why))) => (
                format!("config.toml has a mistake in line {}", place.line),
                format!(
                    "At column {}: {}. Since {since}, the last version without one is in use.",
                    place.column,
                    why.trim_end_matches('.')
                ),
            ),
            _ => (
                sentence(&found.message),
                format!("Correct it. Since {since}, the last version without a mistake is in use."),
            ),
        };
        problems.push(problem(ProblemKind::Configuration, what, next_step));
    }
    if let Some(waiting) = &configuration.waiting {
        let until = waiting.takes_effect_at.map(|time| format!(" until {}", at(time)));
        problems.push(match waiting.reason {
            WaitingReason::NamesNoSource => problem(
                ProblemKind::Configuration,
                "config.toml names no source any more",
                format!(
                    "The sources from before are followed{}. Then your own Claude Code folder is collected instead.",
                    until.unwrap_or_default()
                ),
            ),
            WaitingReason::NotStored => problem(
                ProblemKind::Configuration,
                "The changed configuration could not be stored",
                "It is tried again.",
            ),
            WaitingReason::TakingUp => problem(
                ProblemKind::ConfigurationTakenUp,
                "The changed configuration is being taken up",
                "That takes a few seconds.",
            ),
        });
    }
}

fn of_warnings(
    warnings: &FirstOf<ConfigurationWarning>,
    is_wanted: impl Fn(ProblemKind) -> bool,
    most: usize,
    problems: &mut Vec<Problem>,
) {
    let mut wanted: Vec<_> = warnings
        .first
        .iter()
        .map(|warning| {
            let (kind, next_step) = match warning.kind {
                ConfigurationWarningKind::UnknownKey => (ProblemKind::UnknownKey, "Correct it or take it out."),
                ConfigurationWarningKind::UnknownRates | ConfigurationWarningKind::HiddenPrices => {
                    (ProblemKind::PriceOverride, "If you meant that, there is nothing to do.")
                }
            };
            problem(kind, sentence(&warning.message), next_step)
        })
        .filter(|problem| is_wanted(problem.kind))
        .collect();
    // Nobody knows what kind those are that the service has left out.
    let known = if wanted.len() == warnings.first.len() {
        warnings.total
    } else {
        wanted.len() as u64
    };
    let is_cut = wanted.len() > most;
    wanted.truncate(most);
    let omitted = known.saturating_sub(wanted.len() as u64);
    problems.append(&mut wanted);
    if omitted > 0 {
        let are = if omitted == 1 { "is" } else { "are" };
        let next_step = if is_cut {
            "`lustrum status --limit 100` shows up to 100."
        } else {
            "They show once the others are gone."
        };
        problems.push(problem(
            ProblemKind::UnknownKey,
            format!("There {are} {} about config.toml", counted(omitted, "more warning")),
            next_step,
        ));
    }
}

fn of_prices(prices: &PricesStatus, most: usize, at: impl Fn(Timestamp) -> String, problems: &mut Vec<Problem>) {
    if let Some(found) = &prices.problem {
        problems.push(problem(
            ProblemKind::NewPrices,
            "New prices couldn't be downloaded",
            format!(
                "{}. The last attempt was at {}. The earlier ones stay in use. Nothing to do.",
                sentence(&found.message),
                at(found.at)
            ),
        ));
    }
    let skipped = &prices.skipped_models;
    if skipped.total > 0 {
        let named: Vec<_> = skipped.first.iter().take(most).map(String::as_str).collect();
        let omitted = skipped.total.saturating_sub(named.len() as u64);
        let more = if omitted > 0 {
            format!(" and {omitted} more")
        } else {
            String::new()
        };
        let kept = if skipped.total == 1 { "It keeps" } else { "They keep" };
        problems.push(problem(
            ProblemKind::NewPrices,
            format!("The new price of {} can't be right", counted(skipped.total, "model")),
            format!("{kept} the earlier one: {}{more}. Nothing to do.", named.join(", ")),
        ));
    }
    if prices.is_paused {
        problems.push(problem(
            ProblemKind::PricesPaused,
            "New prices aren't looked for at the moment",
            "That goes on once config.toml is in use as it is now.",
        ));
    }
}

fn counts_too_much(defects: &[Defect]) -> Option<Problem> {
    let mut sessions: Vec<_> = defects.iter().map(|defect| &defect.session).collect();
    sessions.sort_unstable();
    sessions.dedup();
    let (count, they) = match sessions.len() {
        0 => return None,
        1 => ("1 session counts".to_owned(), "it"),
        many => (format!("{} count", counted(many as u64, "session")), "they"),
    };
    Some(problem(
        ProblemKind::CountsTooMuch,
        format!("{count} more than {they} recorded"),
        "Please report it, with what `lustrum status` prints.",
    ))
}

/// The message of an error as a sentence of its own, but without its full stop. It keeps the case of a name that it
/// begins with.
pub fn sentence(message: &str) -> String {
    let message = message.trim_end_matches('.');
    let mut letters = message.chars();
    match letters.next() {
        Some(first) if !["config.toml", "lustrumd"].iter().any(|name| message.starts_with(name)) => {
            first.to_uppercase().chain(letters).collect()
        }
        _ => message.to_owned(),
    }
}

#[cfg(test)]
mod healthy;
#[cfg(test)]
mod tests;
