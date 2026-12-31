//! For code of others that isn't worth the whole process if it panics.

use std::{cell::Cell, io, thread};

thread_local! {
    static IS_CONTAINED: Cell<bool> = const { Cell::new(false) };
}

#[derive(Debug, thiserror::Error)]
pub enum ContainedError {
    #[error("no thread could be started: {0}")]
    Thread(#[from] io::Error),
    #[error("it panicked")]
    Panicked,
}

/// Does the work on a new thread and waits for it. A panic of that thread ends only the work, but one of a thread that the
/// work starts ends the process like any other.
///
/// The work must neither log nor hold a lock of ours, because a panic could leave that half-changed.
pub fn contain<T: Send>(thread_name: &str, work: impl FnOnce() -> T + Send) -> Result<T, ContainedError> {
    let work = || {
        IS_CONTAINED.set(true);
        work()
    };
    thread::scope(|scope| {
        let builder = thread::Builder::new().name(thread_name.to_owned());
        let working = builder.spawn_scoped(scope, work)?;
        working.join().map_err(|_| ContainedError::Panicked)
    })
}

/// Whether a panic of the current thread ends only what it does.
pub fn is_contained() -> bool {
    IS_CONTAINED.get()
}
