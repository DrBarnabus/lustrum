use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::sync_channel,
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tempfile::NamedTempFile;

use super::StateFolder;
use crate::replace::replace;

/// How long the end of the app waits for a last write. A busy drive can take more than half a second.
const LAST_WRITE: Duration = Duration::from_secs(2);

/// A file in the state folder that the next start of the app reads.
#[derive(Debug, Clone, Copy)]
pub struct KeptFile {
    pub name: &'static str,
    /// Goes up whenever an older app would misread the file.
    pub version: u32,
    /// What is in it, for the log.
    pub what: &'static str,
}

#[derive(Serialize, Deserialize)]
struct Versioned<T> {
    version: u32,
    #[serde(flatten)]
    content: T,
}

pub struct Keeper<T> {
    file: KeptFile,
    state_folder: StateFolder,
    unwritten: Mutex<Option<T>>,
    /// Lets one write at a time, so that the latest one wins.
    writing: Mutex<()>,
    has_warned: AtomicBool,
}

impl<T: Serialize + DeserializeOwned> Keeper<T> {
    pub fn new(file: KeptFile, state_folder: StateFolder) -> Self {
        Self {
            file,
            state_folder,
            unwritten: Mutex::new(None),
            writing: Mutex::default(),
            has_warned: AtomicBool::new(false),
        }
    }

    /// `None` unless this version of the app understands all of it.
    pub fn read(&self) -> Option<T> {
        let text = fs::read((self.state_folder)()?.join(self.file.name)).ok()?;
        let kept: Versioned<T> = serde_json::from_slice(&text).ok()?;
        (kept.version == self.file.version).then_some(kept.content)
    }

    /// Only remembers it, for the next [`write`](Self::write).
    pub fn keep(&self, content: T) {
        *lock(&self.unwritten) = Some(content);
    }

    pub fn write(&self) {
        let _writing = lock(&self.writing);
        let Some(content) = lock(&self.unwritten).take() else {
            return;
        };
        if let Some(folder) = (self.state_folder)()
            && let Err(error) = self.replace_file(&folder, content)
            && !self.has_warned.swap(true, Relaxed)
        {
            let what = self.file.what;
            tracing::warn!("{what} can't be kept for the next start: {}", error.kind());
        }
    }

    /// Begins to write as the app ends. What it returns waits for that without yielding, because GPUI waits only 200 ms for a
    /// future that does. By the time it polls the first one, every file is being written, so they share the limit.
    pub fn write_at_the_end(self: &Arc<Self>) -> impl Future<Output = ()> + use<T>
    where
        T: Send + 'static,
    {
        let deadline = Instant::now() + LAST_WRITE;
        let (sender, written) = sync_channel(1);
        let keeper = self.clone();
        let thread = thread::Builder::new().name("last write".to_owned());
        // Without a thread, the sender is gone and there is nothing to wait for.
        let _ = thread.spawn(move || {
            keeper.write();
            let _ = sender.send(());
        });
        async move {
            let _ = written.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
    }

    /// A folder that isn't there is an error, because it isn't for the app to create it.
    fn replace_file(&self, folder: &Path, content: T) -> io::Result<()> {
        let KeptFile { name, version, .. } = self.file;
        let mut file = NamedTempFile::with_prefix_in(name, folder)?;
        serde_json::to_writer(&mut file, &Versioned { version, content })?;
        file.flush()?;
        file.as_file().sync_all()?;
        replace(&folder.join(name), file.into_temp_path())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, io};

    use futures_lite::future::block_on;

    use super::*;

    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, text: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(text)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_file_that_can_never_be_written_is_logged_once_and_without_its_path() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("missing");
        let file = KeptFile {
            name: "a-file.json",
            version: 1,
            what: "the number",
        };
        let keeper = Keeper::new(file, Arc::new(move || Some(missing.clone())));
        let lines = Lines::default();
        let output = lines.clone();
        let logging = tracing_subscriber::fmt().with_writer(move || output.clone()).finish();

        tracing::subscriber::with_default(logging, || {
            for number in 0..3 {
                keeper.keep(HashMap::from([("number".to_owned(), number)]));
                keeper.write();
            }
        });

        let logged = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        assert_eq!(logged.lines().count(), 1, "{logged}");
        assert!(logged.contains("the number can't be kept"), "{logged}");
        assert!(!logged.contains("missing"), "{logged}");
    }

    #[test]
    fn a_file_that_somebody_reads_is_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_owned();
        let file = KeptFile {
            name: "a-file.json",
            version: 1,
            what: "the number",
        };
        let keeper = Keeper::new(file, Arc::new(move || Some(path.clone())));
        let number = |number| HashMap::from([("number".to_owned(), number)]);
        keeper.keep(number(1));
        keeper.write();
        let _reader = fs::File::open(folder.path().join(file.name)).unwrap();
        keeper.keep(number(2));
        keeper.write();
        assert_eq!(keeper.read(), Some(number(2)));
        assert_eq!(
            fs::read_dir(folder.path()).unwrap().count(),
            1,
            "something else is left"
        );
    }

    #[test]
    fn the_end_waits_for_a_slow_drive() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_owned();
        let file = KeptFile {
            name: "a-file.json",
            version: 1,
            what: "the number",
        };
        let slow = move || {
            thread::sleep(Duration::from_millis(300));
            Some(path.clone())
        };
        let keeper = Arc::new(Keeper::new(file, Arc::new(slow)));
        let number = HashMap::from([("number".to_owned(), 7)]);
        keeper.keep(number.clone());
        block_on(keeper.write_at_the_end());
        assert!(folder.path().join(file.name).exists());
        assert_eq!(keeper.read(), Some(number));
    }
}
