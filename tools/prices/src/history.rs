use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
};

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use tempfile::TempDir;

const LIST: &str = "model_prices_and_context_window.json";
const LARGEST_LIST_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("git can't be run: {0}")]
    Git(#[from] io::Error),
    #[error("git {0} failed")]
    Failed(String),
    #[error("git printed something unexpected")]
    Unexpected,
    #[error("a version of the price list is larger than any that is expected")]
    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub commit: String,
    /// The day it reached the main branch, in UTC.
    pub date: Date,
}

/// A temporary copy of a repository's main branch, without the content of its files.
pub struct History {
    repository: TempDir,
    /// Stands in for the user's home folder, whose Git settings and passwords must not be used.
    home: TempDir,
    latest: String,
}

impl History {
    pub fn fetch(url: &str) -> Result<Self, HistoryError> {
        let mut history = Self {
            repository: tempfile::tempdir()?,
            home: tempfile::tempdir()?,
            latest: String::new(),
        };
        let clone = ["clone", "--quiet", "--bare", "--filter=blob:none", "--single-branch"];
        history.run(&[&clone[..], &["--no-tags", "--", url, "."]].concat(), "")?;
        history.latest = history.run(&["rev-parse", "HEAD"], "")?.trim().to_owned();
        Ok(history)
    }

    pub fn latest(&self) -> &str {
        &self.latest
    }

    /// Visits that commit's version of the price list, and then each later one in order.
    pub fn visit(&self, since: &str, mut visit: impl FnMut(&Version, &[u8])) -> Result<(), HistoryError> {
        let versions = self.versions(since)?;
        let blobs: String = versions.iter().map(|(_, blob)| format!("{blob}\n")).collect();
        let fetch = ["-c", "fetch.negotiationAlgorithm=noop", "fetch", "--quiet", "origin"];
        let only_these = ["--no-tags", "--no-write-fetch-head", "--filter=blob:none", "--stdin"];
        self.run(&[&fetch[..], &only_these].concat(), &blobs)?;

        let mut reader = self
            .git(&["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let (Some(mut input), Some(output)) = (reader.stdin.take(), reader.stdout.take()) else {
            return Err(HistoryError::Unexpected);
        };
        let mut output = BufReader::new(output);
        for (version, blob) in &versions {
            writeln!(input, "{blob}")?;
            input.flush()?;
            visit(version, &read_blob(&mut output)?);
        }
        drop(input);
        if reader.wait()?.success() {
            Ok(())
        } else {
            Err(HistoryError::Failed("cat-file".to_owned()))
        }
    }

    fn versions(&self, since: &str) -> Result<Vec<(Version, String)>, HistoryError> {
        let show = ["show", "--no-patch", "--format=%H %ct", since, "--"];
        let first = version(self.run(&show, "")?.trim())?;
        let blob = self.run(&["rev-parse", &format!("{since}:{LIST}")], "")?;
        let mut versions = vec![(first, blob.trim().to_owned())];

        let log = ["log", "--reverse", "--first-parent", "--diff-merges=first-parent"];
        let raw = ["--raw", "--no-abbrev", "--no-renames", "--format=%H %ct"];
        let log = self.run(&[&log[..], &raw, &[&format!("{since}..HEAD"), "--", LIST]].concat(), "")?;
        let mut current = None;
        for line in log.lines().filter(|line| !line.is_empty()) {
            let Some(change) = line.strip_prefix(':') else {
                current = Some(version(line)?);
                continue;
            };
            let blob = change.split(' ').nth(3).ok_or(HistoryError::Unexpected)?;
            let is_deleted = blob.bytes().all(|byte| byte == b'0');
            if let Some(version) = current.take().filter(|_| !is_deleted) {
                versions.push((version, blob.to_owned()));
            }
        }
        Ok(versions)
    }

    fn git(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new("git");
        for (name, _) in env::vars_os() {
            if name.to_string_lossy().to_uppercase().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
            .args(arguments)
            .current_dir(self.repository.path())
            .env("GIT_DIR", self.repository.path())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_USER_AGENT", "git")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.home.path().join("gitconfig"))
            .env("HOME", self.home.path())
            .env("USERPROFILE", self.home.path())
            .env("LC_ALL", "C")
            .env_remove("LANGUAGE");
        command
    }

    fn run(&self, arguments: &[&str], input: &str) -> Result<String, HistoryError> {
        let mut child = self
            .git(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input.as_bytes())?;
        }
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(HistoryError::Failed(arguments.join(" ")));
        }
        String::from_utf8(output.stdout).map_err(|_| HistoryError::Unexpected)
    }
}

fn version(line: &str) -> Result<Version, HistoryError> {
    let version = || {
        let (commit, seconds) = line.split_once(' ')?;
        let time = Timestamp::from_second(seconds.parse().ok()?).ok()?;
        Some(Version {
            commit: commit.to_owned(),
            date: time.to_zoned_datetime(TimeZone::UTC).date(),
        })
    };
    version().ok_or(HistoryError::Unexpected)
}

fn read_blob(output: &mut impl BufRead) -> Result<Vec<u8>, HistoryError> {
    let mut header = String::new();
    output.read_line(&mut header)?;
    let size: u64 = header
        .trim_end()
        .rsplit_once(' ')
        .and_then(|(_, size)| size.parse().ok())
        .ok_or(HistoryError::Unexpected)?;
    if size > LARGEST_LIST_BYTES {
        return Err(HistoryError::TooLarge);
    }
    let mut content = Vec::new();
    output.take(size + 1).read_to_end(&mut content)?;
    if content.pop() == Some(b'\n') {
        Ok(content)
    } else {
        Err(HistoryError::Unexpected)
    }
}
