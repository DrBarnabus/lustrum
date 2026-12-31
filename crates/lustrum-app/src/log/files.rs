use std::{
    io::{self, Write},
    mem,
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError, TryLockError},
    thread,
    time::{Duration, Instant},
};

use jiff::Timestamp;
use lustrum_log::DailyLog;

const NAME: &str = "lustrum-app";
/// How long the end of the app waits for another thread to open the files.
const PATIENCE: Duration = Duration::from_secs(1);

/// The files of the log, whose lines wait in memory until they are opened.
pub struct Files {
    state: Mutex<State>,
    /// Held while they are opened, which whoever has to end the app waits for.
    opening: Mutex<()>,
}

enum State {
    Waiting(Vec<(Timestamp, Vec<u8>)>),
    Open(DailyLog),
    /// Without a folder.
    Off,
}

impl Files {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State::Waiting(Vec::new())),
            opening: Mutex::new(()),
        }
    }

    /// Other threads can go on logging meanwhile, without waiting for the disk. If another call doesn't finish, this one
    /// gives up, because a panic in that call leads here too, on the same thread.
    pub fn open(&self, folder: impl FnOnce() -> Option<PathBuf>) {
        let Some(opening) = lock_within(PATIENCE, &self.opening) else {
            return;
        };
        if !matches!(*lock(&self.state), State::Waiting(_)) {
            return;
        }
        let mut log = folder().map(|folder| DailyLog::new(folder, NAME));
        let mut problems = Vec::new();
        let mut write = |log: &mut Option<DailyLog>, text: &[u8], at| {
            problems.extend(log.as_mut().and_then(|log| log.write(text, at).1));
        };
        // Creates the file.
        write(&mut log, b"", Timestamp::now());
        loop {
            let lines = match &mut *lock(&self.state) {
                State::Waiting(lines) if !lines.is_empty() => mem::take(lines),
                state => {
                    *state = log.map_or(State::Off, State::Open);
                    break;
                }
            };
            for (at, text) in lines {
                write(&mut log, &text, at);
            }
        }
        drop(opening);
        for problem in problems {
            tracing::warn!("{problem}");
        }
    }
}

impl Write for &Files {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        let now = Timestamp::now();
        // The lock must be released before the problem is logged, because that comes back here.
        let (written, problem) = match &mut *lock(&self.state) {
            State::Waiting(lines) => {
                lines.push((now, text.to_owned()));
                (Ok(()), None)
            }
            State::Open(log) => log.write(text, now),
            State::Off => (Ok(()), None),
        };
        if let Some(problem) = problem {
            tracing::warn!("{problem}");
        }
        written.map(|()| text.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn lock_within<T>(limit: Duration, mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    let started_at = Instant::now();
    loop {
        match mutex.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if started_at.elapsed() >= limit => return None,
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(5)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::Path,
        sync::{Arc, mpsc},
    };

    use super::*;

    fn text_in(folder: &Path) -> String {
        let files = folder.read_dir().unwrap().map(|file| file.unwrap());
        files
            .map(|file| {
                assert!(file.file_name().to_str().unwrap().starts_with("lustrum-app."));
                fs::read_to_string(file.path()).unwrap()
            })
            .collect()
    }

    fn write(files: &Files, line: &str) {
        let mut files = files;
        files.write_all(line.as_bytes()).unwrap();
    }

    #[test]
    fn lines_from_before_and_during_the_opening_come_first() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("state").join("logs");
        let files = Files::new();
        write(&files, "one\n");

        files.open(|| {
            write(&files, "two\n");
            Some(folder.clone())
        });
        write(&files, "three\n");

        assert_eq!(text_in(&folder), "one\ntwo\nthree\n");
    }

    #[test]
    fn the_file_is_there_before_the_first_line() {
        let folder = tempfile::tempdir().unwrap();
        Files::new().open(|| Some(folder.path().to_owned()));
        assert_eq!(folder.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn whoever_ends_the_app_waits_for_the_thread_that_opens_them() {
        let folder = tempfile::tempdir().unwrap();
        let files = Arc::new(Files::new());
        write(&files, "one\n");
        let (sender, has_begun) = mpsc::channel();
        let opening = thread::spawn({
            let (files, folder) = (files.clone(), folder.path().to_owned());
            move || {
                files.open(|| {
                    sender.send(()).unwrap();
                    thread::sleep(Duration::from_millis(50));
                    Some(folder)
                });
            }
        });
        has_begun.recv().unwrap();

        files.open(|| panic!("they are being opened already"));

        assert_eq!(text_in(folder.path()), "one\n");
        opening.join().unwrap();
    }

    #[test]
    fn a_panic_while_they_are_opened_does_not_hang_and_they_can_still_be_opened() {
        let folder = tempfile::tempdir().unwrap();
        let files = Arc::new(Files::new());
        write(&files, "one\n");
        let opening = thread::spawn({
            let files = files.clone();
            move || {
                files.open(|| {
                    // As the hook does before the thread unwinds.
                    files.open(|| None);
                    panic!("the folder can't be found");
                });
            }
        });
        assert!(opening.join().is_err());

        files.open(|| Some(folder.path().to_owned()));

        assert_eq!(text_in(folder.path()), "one\n");
    }

    #[test]
    fn without_a_folder_nothing_waits() {
        let files = Files::new();
        write(&files, "one\n");

        files.open(|| None);
        write(&files, "two\n");

        assert!(matches!(*lock(&files.state), State::Off));
    }
}
