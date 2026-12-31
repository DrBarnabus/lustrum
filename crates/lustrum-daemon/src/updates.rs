//! Looks once a day for a release of Lustrum that is newer than this service. Installing it is left to the user.

#[cfg(test)]
pub mod tests;

use std::{
    convert::Infallible,
    io,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

use jiff::Timestamp;
use lustrum_download::DownloadError;
use lustrum_model::{UpdateCheckProblem, UpdateProblem};
use semver::Version;
use serde::Deserialize;

use crate::{
    contained::{ContainedError, contain},
    schedule::LONGEST_WAIT,
    server::ChangeFeed,
    status::StatusBoard,
};

const LATEST_RELEASE: &str = "https://api.github.com/repos/DrBarnabus/lustrum/releases/latest";
/// GitHub sends what is new in the release and a list of its files, which take up some 50KB.
const LARGEST_ANSWER_BYTES: u64 = 1024 * 1024;
const NOT_FOUND: u16 = 404;

/// GitHub answers one address only 60 times in an hour, which a service that is restarted again and again must not use up.
pub const TIME_AFTER_START: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_mins(1)
};

type Answer = Result<Vec<u8>, DownloadError>;

/// Where the latest release is looked up, and what it is compared with.
pub struct Releases {
    own: Version,
    ask: Box<dyn Fn() -> Answer + Send + Sync>,
}

impl Releases {
    /// `None` for a copy that must not ask.
    pub fn of_github(is_installed: bool) -> Option<Self> {
        let ask = || lustrum_download::download(LATEST_RELEASE, LARGEST_ANSWER_BYTES);
        Self::for_copy(is_installed, env!("CARGO_PKG_VERSION"), ask)
    }

    /// A build of 0.0.0 doesn't know its version, so nothing can be said to be newer.
    fn for_copy(is_installed: bool, own: &str, ask: impl Fn() -> Answer + Send + Sync + 'static) -> Option<Self> {
        let own = Version::parse(own).ok()?;
        let is_known = own.cmp_precedence(&Version::new(0, 0, 0)).is_gt();
        (is_installed && is_known).then(|| Self {
            own,
            ask: Box::new(ask),
        })
    }

    #[cfg(test)]
    pub fn made_up(own: &str, ask: impl Fn() -> Answer + Send + Sync + 'static) -> Self {
        Self::for_copy(true, own, ask).unwrap()
    }

    fn newer(&self) -> Result<Option<Version>, LookError> {
        // This happens by itself, so a panic in the crates for HTTP and TLS would end every start after a minute.
        let answer = match contain("release", &self.ask)? {
            // There is no release.
            Err(DownloadError::Refused(NOT_FOUND)) => return Ok(None),
            answer => answer?,
        };
        let latest = version_in(&answer)?;
        Ok(latest.cmp_precedence(&self.own).is_gt().then_some(latest))
    }
}

/// None of these quote anything that was received.
#[derive(Debug, thiserror::Error)]
enum LookError {
    #[error("GitHub can't be asked for the latest release, because {0}")]
    Download(#[from] DownloadError),
    #[error("GitHub couldn't be asked for the latest release, because {0}")]
    Contained(#[from] ContainedError),
    #[error("GitHub's answer isn't a release")]
    NotARelease,
    #[error("the tag of the latest release on GitHub isn't one of Lustrum's, such as v0.2.1")]
    NotAVersion,
}

impl LookError {
    fn problem(&self) -> UpdateCheckProblem {
        match self {
            Self::Download(DownloadError::Unreachable) => UpdateCheckProblem::Unreachable,
            Self::Download(DownloadError::NotSecure) => UpdateCheckProblem::NotSecure,
            Self::Download(DownloadError::Refused(_)) => UpdateCheckProblem::Refused,
            Self::Download(DownloadError::TimedOut) => UpdateCheckProblem::TimedOut,
            Self::Download(DownloadError::TooLarge | DownloadError::InvalidAnswer)
            | Self::NotARelease
            | Self::NotAVersion => UpdateCheckProblem::InvalidAnswer,
            Self::Contained(_) => UpdateCheckProblem::Other,
        }
    }
}

fn message_of(problem: UpdateCheckProblem) -> &'static str {
    match problem {
        UpdateCheckProblem::Unreachable => "GitHub, or the proxy, can't be reached",
        UpdateCheckProblem::NotSecure => "there is no secure connection to GitHub",
        UpdateCheckProblem::Refused => "GitHub doesn't answer the question at the moment",
        UpdateCheckProblem::TimedOut => "GitHub took too long to answer",
        UpdateCheckProblem::InvalidAnswer => "GitHub's answer doesn't name a release of Lustrum",
        UpdateCheckProblem::Other => "lustrumd couldn't finish asking GitHub. Its log says why",
    }
}

/// All that is read of GitHub's answer.
#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

/// Only tags such as `v0.2.1` are releases, so the version is short and has nothing in it but numbers and dots.
fn version_in(answer: &[u8]) -> Result<Version, LookError> {
    let release: Release = serde_json::from_slice(answer).map_err(|_| LookError::NotARelease)?;
    let version = release.tag_name.strip_prefix('v').map(Version::parse);
    match version {
        Some(Ok(version)) if version.pre.is_empty() && version.build.is_empty() => Ok(version),
        _ => Err(LookError::NotAVersion),
    }
}

/// Looks for a newer release whenever that is due, until it is dropped. Nothing ever waits for its thread, because GitHub
/// can take about a minute to answer.
#[derive(Debug)]
pub struct UpdateWatcher {
    _until_dropped: Sender<Infallible>,
}

impl UpdateWatcher {
    pub fn start(releases: Releases, status: Arc<StatusBoard>, changes: Arc<ChangeFeed>) -> io::Result<Self> {
        let (until_dropped, dropped) = mpsc::channel();
        thread::Builder::new()
            .name("updates".to_owned())
            .spawn(move || watch(&releases, &status, &changes, &dropped, now))?;
        Ok(Self {
            _until_dropped: until_dropped,
        })
    }
}

fn watch(
    releases: &Releases,
    status: &StatusBoard,
    changes: &ChangeFeed,
    dropped: &Receiver<Infallible>,
    now: impl Fn() -> i64,
) {
    status.note_updates_begun(now());
    changes.tell_of_status(status);
    let time_left = |now| status.time_until_update_check(now).unwrap_or(LONGEST_WAIT);
    let (mut last_round, mut has_slept) = (now(), false);
    loop {
        let wait = if has_slept {
            LONGEST_WAIT
        } else {
            time_left(now()).min(LONGEST_WAIT)
        };
        if dropped.recv_timeout(wait) != Err(RecvTimeoutError::Timeout) {
            return;
        }
        let round = now();
        // A machine that has just woken up may not be connected yet, and a failure would cost an hour.
        has_slept = round.saturating_sub(last_round) > 2 * LONGEST_WAIT.as_millis() as i64;
        if !has_slept && time_left(round).is_zero() {
            look(releases, status, &now);
            changes.tell_of_status(status);
        }
        last_round = now();
    }
}

fn look(releases: &Releases, status: &StatusBoard, now: impl Fn() -> i64) {
    match releases.newer() {
        Ok(newer) => {
            match &newer {
                Some(version) => tracing::info!(%version, "there is a newer release"),
                None => tracing::info!("there is no newer release"),
            }
            status.note_update_checked(newer.map(|version| version.to_string()), now());
        }
        Err(error) => {
            tracing::warn!("a newer release could not be looked for: {error}");
            let kind = error.problem();
            status.note_update_check_failed(UpdateProblem {
                at: now(),
                kind,
                message: message_of(kind).to_owned(),
            });
        }
    }
}

fn now() -> lustrum_model::Timestamp {
    Timestamp::now().as_millisecond()
}
