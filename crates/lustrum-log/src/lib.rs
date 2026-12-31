//! Logs in files, one for each day.

#[cfg(test)]
mod tests;

use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

use jiff::{Timestamp, civil::Date, tz::TimeZone};

const KEPT: usize = 7;

/// Neither names a file, because they are logged.
#[derive(Debug, thiserror::Error)]
pub enum LogProblem {
    #[error("today's log file can't be created, which is tried again from time to time: {0}")]
    NotCreated(#[source] io::Error),
    #[error("old log files can't be deleted: {0}")]
    NotDeleted(#[source] io::Error),
}

/// A log with a file for each day in UTC, of which the newest are kept.
#[derive(Debug)]
pub struct DailyLog {
    folder: PathBuf,
    name: String,
    current: Option<(Date, File)>,
    is_creation_failing: bool,
}

impl DailyLog {
    pub fn new(folder: PathBuf, name: &str) -> Self {
        Self {
            folder,
            name: name.to_owned(),
            current: None,
            is_creation_failing: false,
        }
    }

    /// Carries on in an older file for as long as today's can't be created. That is only reported the first time.
    pub fn write(&mut self, text: &[u8], now: Timestamp) -> (io::Result<()>, Option<LogProblem>) {
        let problem = self.change_to(TimeZone::UTC.to_datetime(now).date()).err();
        let written = match &mut self.current {
            Some((_, file)) => file.write_all(text),
            None => Ok(()),
        };
        (written, problem)
    }

    fn change_to(&mut self, today: Date) -> Result<(), LogProblem> {
        if matches!(self.current, Some((day, _)) if day == today) {
            return Ok(());
        }
        match self.create(today) {
            Ok(file) => self.current = Some((today, file)),
            Err(_) if self.is_creation_failing => return Ok(()),
            Err(error) => {
                self.is_creation_failing = true;
                return Err(LogProblem::NotCreated(error));
            }
        }
        self.is_creation_failing = false;
        self.delete_old(today).map_err(LogProblem::NotDeleted)
    }

    fn create(&self, day: Date) -> io::Result<File> {
        create_private_folder(&self.folder)?;
        OpenOptions::new().append(true).create(true).open(self.path(day))
    }

    fn delete_old(&self, today: Date) -> io::Result<()> {
        let mut others = Vec::new();
        for file in self.folder.read_dir()? {
            let day = file?.file_name().to_str().and_then(|file| day_of(file, &self.name));
            others.extend(day.filter(|day| *day != today));
        }
        others.sort_unstable();
        let mut result = Ok(());
        for day in others.into_iter().rev().skip(KEPT - 1) {
            if let Err(error) = fs::remove_file(self.path(day))
                && error.kind() != ErrorKind::NotFound
            {
                result = Err(error);
            }
        }
        result
    }

    fn path(&self, day: Date) -> PathBuf {
        self.folder.join(format!("{}.{day}.log", self.name))
    }
}

/// The day of this file if it belongs to the [`DailyLog`] of that name.
pub fn day_of(file: &str, name: &str) -> Option<Date> {
    let day = file.strip_prefix(name)?.strip_prefix('.')?;
    day.strip_suffix(".log")?.parse().ok()
}

/// A folder that already exists keeps its permissions.
pub fn create_private_folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}
