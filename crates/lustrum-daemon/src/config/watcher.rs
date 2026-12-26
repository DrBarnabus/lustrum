#[cfg(test)]
mod tests;

use std::{
    convert::Infallible,
    fs,
    io::{self, ErrorKind},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use jiff::Timestamp;

use super::{Config, ConfigError, read_text};
use crate::{
    server::ChangeFeed,
    status::{StatusBoard, Understood},
};

const INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(2)
};

/// For how long a change must stay as it is before it counts, because an editor can empty or remove the file for a moment.
const TIME_TO_SETTLE: Duration = if cfg!(test) {
    Duration::from_millis(250)
} else {
    Duration::from_secs(1)
};

/// For how long the file must have named no source, after it did, before the user's own Claude Code folder is collected
/// instead. What is read from there stays stored, so a file that is written again slowly must not lead to it.
const TIME_WITHOUT_SOURCE: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_mins(1)
};

/// Reads `config.toml` from time to time until it is dropped, and hands over each configuration that is a different one.
///
/// Notifications would miss changes behind a link or on a share, and a folder that doesn't exist yet can't be watched.
/// Nothing ever waits for the thread that reads it, because a share may never answer.
#[derive(Debug)]
pub struct ConfigWatcher {
    _until_dropped: Sender<Infallible>,
}

impl ConfigWatcher {
    /// `current` is the configuration that is in use.
    pub fn start(
        file: PathBuf,
        default_source: PathBuf,
        current: Config,
        status: Arc<StatusBoard>,
        changes: Arc<ChangeFeed>,
        hand_over: impl Fn(Config) + Send + 'static,
    ) -> io::Result<Self> {
        let (until_dropped, dropped) = mpsc::channel();
        let reader = Reader {
            file,
            default_source,
            current,
            has_text: false,
            settled: None,
            unsettled: None,
            without_source: None,
            status,
            changes,
            hand_over,
        };
        thread::Builder::new()
            .name("configuration".to_owned())
            .spawn(move || reader.run(&dropped))?;
        Ok(Self {
            _until_dropped: until_dropped,
        })
    }
}

/// What was read, or why it couldn't be.
type Seen = Result<String, (ErrorKind, Option<i32>)>;

struct Reader<F> {
    file: PathBuf,
    default_source: PathBuf,
    /// The last one that was handed over.
    current: Config,
    /// Whether there was anything in the file before it was last emptied or removed on purpose.
    has_text: bool,
    settled: Option<Seen>,
    unsettled: Option<(Seen, Instant)>,
    without_source: Option<WithoutSource>,
    status: Arc<StatusBoard>,
    changes: Arc<ChangeFeed>,
    hand_over: F,
}

/// What the file says since it no longer names a source.
struct WithoutSource {
    config: Config,
    takes_effect_at: Instant,
}

impl<F: Fn(Config)> Reader<F> {
    fn run(mut self, dropped: &Receiver<Infallible>) {
        let mut pause = Duration::ZERO;
        while dropped.recv_timeout(pause) == Err(RecvTimeoutError::Timeout) {
            let read = self.read();
            let now = Instant::now();
            self.look_at(read, now);
            pause = self.pause(now);
        }
    }

    fn read(&mut self) -> io::Result<String> {
        let text = read_text(&self.file)?;
        if !text.is_empty() {
            self.has_text = true;
        } else if self.has_text
            && let Some(folder) = self.file.parent()
        {
            // If the whole folder has gone, such as one on a share, nobody has removed the file.
            fs::metadata(folder)?;
        }
        Ok(text)
    }

    fn look_at(&mut self, read: io::Result<String>, now: Instant) {
        let seen = match &read {
            Ok(text) => Ok(text.clone()),
            Err(error) => Err((error.kind(), error.raw_os_error())),
        };
        if self.settled.as_ref() == Some(&seen) {
            self.unsettled = None;
            if let Some(due) = self.without_source.take_if(|without| without.takes_effect_at <= now) {
                self.forget_text_if_empty(&seen);
                self.status.note_configuration_understood(Understood::Changed, date());
                self.take_up(due.config);
                self.changes.tell_of_status(&self.status);
            }
            return;
        }
        match &self.unsettled {
            Some((before, since)) if *before == seen => {
                if now.saturating_duration_since(*since) >= TIME_TO_SETTLE {
                    self.understand(read, now);
                    if self.without_source.is_none() {
                        self.forget_text_if_empty(&seen);
                    }
                    (self.settled, self.unsettled) = (Some(seen), None);
                    self.changes.tell_of_status(&self.status);
                }
            }
            _ => self.unsettled = Some((seen, now)),
        }
    }

    /// To be called once nothing waits for the file to be written again.
    fn forget_text_if_empty(&mut self, seen: &Seen) {
        if seen.as_ref().is_ok_and(String::is_empty) {
            self.has_text = false;
        }
    }

    fn pause(&self, now: Instant) -> Duration {
        let due = match (&self.unsettled, &self.without_source) {
            (Some((_, since)), _) => *since + TIME_TO_SETTLE,
            (None, Some(without)) => without.takes_effect_at,
            (None, None) => return INTERVAL,
        };
        due.saturating_duration_since(now).min(INTERVAL)
    }

    fn understand(&mut self, read: io::Result<String>, now: Instant) {
        let understood = read
            .map_err(ConfigError::Unreadable)
            .and_then(|text| Config::understand(&text, &self.default_source));
        let config = match understood {
            Ok(config) => config,
            Err(error) => {
                self.without_source = None;
                tracing::warn!("the configuration from before stays in use: {error}");
                tracing::debug!("{}", error.in_full());
                self.status.note_configuration_problem(&error, date());
                return;
            }
        };
        let date = date();
        let names_no_source = config.uses_default_source && !self.current.uses_default_source;
        let understood = if names_no_source {
            Understood::NamesNoSource {
                takes_effect_at: date.saturating_add(TIME_WITHOUT_SOURCE.as_millis() as i64),
            }
        } else if config == self.current {
            Understood::AsBefore
        } else {
            Understood::Changed
        };
        if self.status.note_configuration_understood(understood, date) {
            tracing::info!("config.toml can be understood again");
        }
        let known = self.without_source.take();
        if names_no_source {
            if known.is_none() {
                tracing::warn!(
                    "config.toml names no source any more. If that is still so after {} seconds, the user's own Claude \
                     Code folder is collected instead of the sources from before",
                    TIME_WITHOUT_SOURCE.as_secs()
                );
            }
            self.without_source = Some(WithoutSource {
                config,
                takes_effect_at: known.map_or(now + TIME_WITHOUT_SOURCE, |known| known.takes_effect_at),
            });
            return;
        }
        if known.is_some() {
            tracing::info!("config.toml names its sources again");
        }
        if understood == Understood::Changed {
            self.take_up(config);
        }
    }

    fn take_up(&mut self, config: Config) {
        tracing::info!("config.toml has changed, and is taken up");
        config.log_warnings();
        self.current = config.clone();
        (self.hand_over)(config);
    }
}

fn date() -> i64 {
    Timestamp::now().as_millisecond()
}
