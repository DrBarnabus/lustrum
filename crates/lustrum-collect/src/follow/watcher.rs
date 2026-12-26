use std::{path::Path, sync::mpsc::Sender, thread, time::Duration};

use notify::{
    Config, ErrorKind, Event, EventHandler, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher,
    event::ModifyKind,
};

use super::Signal;
use crate::claude_code::{Change, Watched};

/// Says which watcher something came from, because one that was replaced can still have something to say.
pub type WatcherId = u64;

#[derive(Debug, PartialEq, Eq)]
pub enum Report {
    Changed(Change),
    /// Anything may have changed.
    Unknown,
    /// Some or all of what should be watched no longer is.
    Failed,
}

#[derive(Debug, Clone)]
pub struct Reporter {
    pub watcher: WatcherId,
    pub signals: Sender<Signal>,
}

impl Reporter {
    pub fn send(&self, report: Report) {
        // Nobody is left to tell once the source is no longer followed.
        let _ = self.signals.send(Signal::Watcher(self.watcher, report));
    }
}

/// Watches until what it returns is dropped.
pub fn start(watched: &Watched, reporter: &Reporter) -> notify::Result<RecommendedWatcher> {
    start_patiently(|| start_once(watched.clone(), reporter.clone()))
}

pub fn start_patiently(start: impl Fn() -> notify::Result<RecommendedWatcher>) -> notify::Result<RecommendedWatcher> {
    const TRIES: u32 = 3;
    const PAUSE: Duration = Duration::from_millis(50);

    let mut tries = 0;
    loop {
        tries += 1;
        match start() {
            // macOS sometimes refuses for a moment.
            Err(error) if matches!(error.kind, ErrorKind::WatchStartFailed) && tries < TRIES => {
                thread::sleep(PAUSE * tries);
            }
            result => return result,
        }
    }
}

fn start_once(watched: Watched, reporter: Reporter) -> notify::Result<RecommendedWatcher> {
    let (root, projects) = (watched.root().to_owned(), watched.projects());
    let handler = move |event| handle(&watched, event, |report| reporter.send(report));
    watch(&root, &projects, RecursiveMode::Recursive, handler)
}

/// Watches what is directly in the root, and a folder in it that may not exist yet.
pub fn watch(
    root: &Path,
    folder: &Path,
    mode: RecursiveMode,
    handler: impl EventHandler,
) -> notify::Result<RecommendedWatcher> {
    // Being told of every file that is opened would include those that Lustrum opens.
    let config = Config::default().with_event_kinds(EventKindMask::CORE);
    let mut watcher = RecommendedWatcher::new(handler, config)?;
    // First, so that it reports a folder that appears just after it was found to be missing.
    watcher.watch(root, RecursiveMode::NonRecursive)?;
    match watcher.watch(folder, mode) {
        Err(error) if !matches!(error.kind, ErrorKind::PathNotFound) => Err(error),
        _ => Ok(watcher),
    }
}

/// Whether something may have come, gone or been renamed, rather than been changed where it is.
pub fn has_moved(kind: EventKind) -> bool {
    !matches!(kind, EventKind::Modify(kind) if !matches!(kind, ModifyKind::Name(_)))
}

pub fn handle(watched: &Watched, event: notify::Result<Event>, mut send: impl FnMut(Report)) {
    let event = match event {
        Ok(event) => event,
        Err(error) => {
            tracing::debug!(%error, "watching failed");
            let is_out_of_watches = matches!(error.kind, ErrorKind::MaxFilesWatch);
            let is_elsewhere = !error.paths.is_empty() && error.paths.iter().all(|path| watched.can_ignore(path));
            if is_out_of_watches || !is_elsewhere {
                send(Report::Failed);
            }
            return;
        }
    };
    if event.need_rescan() {
        send(Report::Unknown);
        return;
    }
    let has_moved = has_moved(event.kind);
    for path in &event.paths {
        if let Some(change) = watched.change_at(path, has_moved) {
            send(Report::Changed(change));
        }
    }
}
