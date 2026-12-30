//! The files that Claude Code keeps for as long as a session is open, one for each of its processes.

#[cfg(test)]
mod tests;

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, ErrorKind, Read},
    mem,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use lustrum_model::{LiveState, Source, Timestamp};
use serde::Deserialize;

use super::{
    collector::{Disk, Stamp},
    json::{Object, lenient, text},
    report::{RecordError, looks_like_a_type},
};
use crate::{
    UnreachableSource,
    processes::{Process, Processes, Start, ThisMachine},
    volume::Volume,
};

/// Beside the files that are read, it holds keys that must never be.
const SESSIONS: &str = "sessions";

const MOST_BYTES: u64 = 1024 * 1024;
const LONGEST_ID: usize = 128;
/// How far apart two clocks, or two ways to tell the start of a process, can be.
const TOLERANCE_MS: Timestamp = 60_000;
/// Until a process that wasn't found is looked for again, in case that was wrong.
const TIME_TO_DOUBT: Duration = Duration::from_secs(60);

/// A session that a process has open, or may have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningSession {
    /// The agent's own ID for it.
    pub id: String,
    pub state: Option<LiveState>,
    /// When its process began with it, or with an earlier one.
    pub since: Option<Timestamp>,
    pub sign_of_life: SignOfLife,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignOfLife {
    /// Its process is running.
    Process,
    /// Nobody here can tell whether its process is running.
    File {
        /// When the agent last wrote about it, by the clock of wherever the file is.
        written_at: Timestamp,
        /// When that was noticed, by the clock of this machine. If it was written before anyone looked, as `written_at`.
        noticed_at: Timestamp,
    },
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Fields<'a> {
    #[serde(borrow, deserialize_with = "text")]
    session_id: Option<Cow<'a, str>>,
    #[serde(borrow, deserialize_with = "text")]
    status: Option<Cow<'a, str>>,
    #[serde(deserialize_with = "lenient")]
    started_at: Option<Timestamp>,
    #[serde(borrow, deserialize_with = "text")]
    pid_domain: Option<Cow<'a, str>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionFile {
    id: String,
    state: Option<LiveState>,
    /// The state, if it isn't known and looks like a name.
    unknown_state: Option<String>,
    started_at: Option<Timestamp>,
    /// Which processes the ID in its name is one of, such as `win32:orchard`.
    domain: Option<String>,
}

impl SessionFile {
    fn parse(json: &[u8]) -> Result<Self, RecordError> {
        let mut json = serde_json::Deserializer::from_slice(json);
        let Object(fields) = Object::<Fields<'_>>::deserialize(&mut json)?;
        let id = fields.session_id.ok_or(RecordError::MissingValue)?;
        let is_plausible = |character: char| character.is_ascii_alphanumeric() || "-_.".contains(character);
        if id.len() > LONGEST_ID || !id.chars().all(is_plausible) {
            return Err(RecordError::UnexpectedValue);
        }
        let state = match fields.status.as_deref() {
            Some("busy") => Some(LiveState::Busy),
            Some("waiting") => Some(LiveState::Waiting),
            Some("shell") => Some(LiveState::Background),
            Some("idle") => Some(LiveState::Idle),
            _ => None,
        };
        let unknown_state = fields.status.filter(|name| state.is_none() && looks_like_a_type(name));
        Ok(Self {
            id: id.into_owned(),
            state,
            unknown_state: unknown_state.map(Cow::into_owned),
            started_at: fields.started_at,
            domain: fields.pid_domain.map(Cow::into_owned),
        })
    }

    /// `None` if that can't be told from the domain.
    fn is_from(&self, here: &ThisMachine) -> Option<bool> {
        let domain = self.domain.as_deref()?;
        let (system, rest) = domain.split_once(':').unwrap_or((domain, ""));
        if system != here.system {
            return Some(false);
        }
        if system == "darwin" {
            return None;
        }
        if system == "linux" {
            return Some(here.pid_namespace.as_deref() == Some(rest));
        }
        let name = rest.split(':').next().unwrap_or(rest);
        let host = here.host.as_ref()?;
        Some(name.eq_ignore_ascii_case(host))
    }
}

/// The ID of the process that a file is about, or `None` for any other file.
pub fn process_of(name: &str) -> Option<u32> {
    let id = name.strip_suffix(".json")?;
    id.bytes().all(|byte| byte.is_ascii_digit()).then(|| id.parse().ok())?
}

#[derive(Debug)]
struct Known {
    stamp: Stamp,
    /// As it was last understood. A file is cut off for a moment each time it is written.
    file: Option<SessionFile>,
    noticed_at: Timestamp,
    /// When its process was last looked for.
    looked_at: Option<Instant>,
    /// Of the process that turned out to be the one that has the session open.
    start: Option<Start>,
    sign_of_life: Option<SignOfLife>,
}

impl Known {
    /// A process that runs is looked for each time, and others only now and then.
    fn needs_look(&self, now: Instant) -> bool {
        let is_running = self.sign_of_life == Some(SignOfLife::Process);
        let is_new = |looked_at| now.saturating_duration_since(looked_at) < TIME_TO_DOUBT;
        self.file.is_some() && (is_running || !self.looked_at.is_some_and(is_new))
    }
}

/// What a source says about the sessions that are open.
#[derive(Debug)]
pub struct SessionFiles {
    disk: Disk,
    machine: ThisMachine,
    files: BTreeMap<u32, Known>,
    /// Whether the last attempt to read them succeeded, so that whatever is new has only just been written.
    is_up_to_date: bool,
    logged_states: BTreeSet<String>,
}

impl SessionFiles {
    pub fn new(source: &Source) -> Self {
        Self {
            disk: Disk::new(&source.path),
            machine: ThisMachine::read(),
            files: BTreeMap::new(),
            is_up_to_date: false,
            logged_states: BTreeSet::new(),
        }
    }

    pub fn folder(&self) -> PathBuf {
        self.disk.open_path(SESSIONS)
    }

    pub fn volume(&self) -> Result<Volume, UnreachableSource> {
        Volume::of(&self.folder()).or_else(|_| Volume::of(self.disk.root()))
    }

    /// Reads what has changed, and returns when each of those files was last written.
    pub fn read(&mut self) -> Result<Vec<Timestamp>, UnreachableSource> {
        let was_up_to_date = mem::take(&mut self.is_up_to_date);
        let mut changed = Vec::new();
        let ids = match self.disk.list(SESSIONS) {
            Ok(listing) => listing.keys().filter_map(|name| process_of(name)).collect(),
            Err(error) => {
                self.disk.check()?;
                if error.kind() != ErrorKind::NotFound {
                    tracing::debug!(%error, "the open sessions can't be listed, which is tried again");
                    return Ok(changed);
                }
                Vec::new()
            }
        };
        self.files.retain(|id, _| ids.contains(id));
        let mut has_failed = false;
        for id in ids {
            let path = format!("{SESSIONS}/{id}.json");
            let stamp = match self.disk.stamp(&path) {
                Ok(stamp) => stamp,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    self.files.remove(&id);
                    continue;
                }
                Err(error) => {
                    tracing::debug!(process = id, %error, "an open session can't be looked at, and is tried again");
                    has_failed = true;
                    continue;
                }
            };
            if self.files.get(&id).is_some_and(|known| known.stamp == stamp) {
                continue;
            }
            let json = match read_file(&self.disk.open_path(&path)) {
                Ok(json) => json,
                Err(error) => {
                    tracing::debug!(process = id, %error, "an open session can't be read, and is tried again");
                    has_failed = true;
                    continue;
                }
            };
            changed.push(stamp.modified_at);
            let file = SessionFile::parse(&json)
                .inspect_err(|error| tracing::debug!(process = id, %error, "an open session isn't understood"))
                .ok();
            if let Some(state) = file.as_ref().and_then(|file| file.unknown_state.as_ref())
                && self.logged_states.insert(state.clone())
            {
                tracing::warn!(state, "a session is in a state that was never seen before");
            }
            let now = jiff::Timestamp::now().as_millisecond();
            let old = self.files.remove(&id);
            let (old_file, start, sign_of_life) =
                old.map_or((None, None, None), |old| (old.file, old.start, old.sign_of_life));
            let file = file.or_else(|| old_file.clone());
            let began_at = |file: &Option<SessionFile>| file.as_ref().and_then(|file| file.started_at);
            let known = Known {
                stamp,
                noticed_at: if was_up_to_date {
                    now
                } else {
                    stamp.modified_at.min(now)
                },
                looked_at: None,
                // Another process may have taken the ID.
                start: start.filter(|_| began_at(&file) == began_at(&old_file)),
                sign_of_life,
                file,
            };
            self.files.insert(id, known);
        }
        self.is_up_to_date = !has_failed;
        Ok(changed)
    }

    /// Leaves out those whose process has ended.
    pub fn running(&mut self, is_remote: bool, now: Instant) -> Vec<RunningSession> {
        let sought = self.files.iter().filter(|(_, known)| known.needs_look(now));
        let sought: Vec<_> = sought.map(|(id, _)| *id).collect();
        if !sought.is_empty() {
            let processes = Processes::find(&sought);
            self.settle(is_remote, now, |id| processes.get(id));
        }
        let running = self.files.values().filter_map(|known| {
            let file = known.file.as_ref()?;
            Some(RunningSession {
                id: file.id.clone(),
                state: file.state,
                since: file.started_at,
                sign_of_life: known.sign_of_life?,
            })
        });
        running.collect()
    }

    /// Whether the system didn't say what became of a process since its file was written.
    pub fn is_unsettled(&self) -> bool {
        let mut files = self.files.values();
        files.any(|known| known.file.is_some() && known.looked_at.is_none())
    }

    fn settle(&mut self, is_remote: bool, now: Instant, find: impl Fn(u32) -> Process) {
        for (id, known) in self.files.iter_mut().filter(|(_, known)| known.needs_look(now)) {
            let Some(file) = &known.file else { continue };
            let is_from_here = file.is_from(&self.machine).unwrap_or(!is_remote);
            let written_at = known.stamp.modified_at;
            let from_file = SignOfLife::File {
                written_at,
                noticed_at: known.noticed_at,
            };
            let sign_of_life = match find(*id) {
                // It stays as it was, and is looked for again.
                Process::Unknown => {
                    if known.looked_at.is_none() && known.sign_of_life != Some(SignOfLife::Process) {
                        known.sign_of_life = Some(from_file);
                    }
                    continue;
                }
                Process::Running(start) if is_same(start, known.start, file.started_at, written_at, is_from_here) => {
                    known.start = start.or(known.start);
                    Some(SignOfLife::Process)
                }
                // Linux works out a start from when it was booted, which moves when the clock is set.
                Process::Running(_) if self.machine.system == "linux" && known.start.is_none() => Some(from_file),
                _ => (!is_from_here).then_some(from_file),
            };
            known.sign_of_life = sign_of_life;
            known.looked_at = Some(now);
        }
    }
}

fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    let mut json = Vec::new();
    File::open(path)?.take(MOST_BYTES).read_to_end(&mut json)?;
    Ok(json)
}

/// Whether a process with the ID of the one that wrote the file is that one, and hasn't only got its ID later. `known` is
/// the start of the one that it was before.
fn is_same(
    start: Option<Start>,
    known: Option<Start>,
    began_at: Option<Timestamp>,
    written_at: Timestamp,
    is_from_here: bool,
) -> bool {
    let Some(start) = start else {
        return is_from_here;
    };
    if let Some(known) = known {
        return start.after_own_ms == known.after_own_ms;
    }
    let began_at = began_at.unwrap_or(written_at);
    if is_from_here {
        // If the clock has been set since the session began, only what was written later can be compared.
        start.at <= written_at || start.at <= began_at.saturating_add(TOLERANCE_MS)
    } else {
        // The name of a machine can change. A process of another one hardly ever has both the ID and the time in common.
        start.at.abs_diff(began_at) <= TOLERANCE_MS.unsigned_abs()
    }
}
