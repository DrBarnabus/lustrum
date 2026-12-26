//! One connection between a client and the service of the same user, over a named pipe or a Unix domain socket.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(unix, path = "unix.rs")]
mod platform;
#[cfg(test)]
mod tests;

use std::{
    io::{self, ErrorKind, Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    thread,
    time::Duration,
};

use interprocess::local_socket;

/// How long the service may have no room for one more client.
const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ListenError {
    #[error("the path of the state folder is too long for a socket in it. Choose a shorter LUSTRUM_HOME")]
    PathTooLong,
    #[error("clients can't be listened for: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConnectError {
    #[error("the service isn't running")]
    NotRunning,
    #[error("the service is stopping, or has too many clients. Try again in a moment")]
    Busy,
    #[error(
        "this program isn't allowed to connect to its own user's service, which is usual in a sandbox. Run it outside \
         the sandbox, or let it use the state folder of Lustrum and the {} in it",
        if cfg!(windows) { "pipe that is named" } else { "socket" }
    )]
    Denied,
    #[error("what answers in place of the service belongs to another user")]
    OtherUser,
    #[error("the service can't be reached: {0}")]
    Io(#[from] io::Error),
}

/// Accepts connections from the current user only.
#[derive(Debug)]
pub struct Listener(local_socket::Listener);

impl Listener {
    /// The caller must hold the lock of the state folder, because a socket left behind there is replaced.
    pub fn open(state_folder: &Path) -> Result<Self, ListenError> {
        platform::listen(state_folder).map(Self)
    }

    pub fn accept(&self) -> io::Result<Stream> {
        platform::accept(&self.0).map(Stream::new)
    }
}

/// Can be read from and written to at the same time, each from one thread.
#[derive(Debug)]
pub struct Stream {
    inner: local_socket::Stream,
    is_closed: AtomicBool,
    operations: AtomicUsize,
}

impl Stream {
    /// Every spelling of the state folder's path leads to the same service.
    pub fn connect(state_folder: &Path) -> Result<Self, ConnectError> {
        Self::connect_within(PATIENCE, state_folder)
    }

    /// `patience` is how long the service may have no room for one more client.
    pub(crate) fn connect_within(patience: Duration, state_folder: &Path) -> Result<Self, ConnectError> {
        platform::connect(patience, state_folder).map(Self::new)
    }

    fn new(inner: local_socket::Stream) -> Self {
        Self {
            inner,
            is_closed: AtomicBool::new(false),
            operations: AtomicUsize::new(0),
        }
    }

    /// Cuts short what other threads are reading or writing, and lets nothing more through. On Windows, the other side
    /// only notices once this is dropped.
    pub fn close(&self) {
        self.is_closed.store(true, SeqCst);
        // An operation that began just before can still be on its way into the system, where it can't be cut short yet.
        while self.operations.load(SeqCst) > 0 {
            platform::interrupt(&self.inner);
            thread::yield_now();
        }
    }

    pub fn is_closed(&self) -> bool {
        self.is_closed.load(SeqCst)
    }

    fn unless_closed(&self, operation: impl FnOnce(&local_socket::Stream) -> io::Result<usize>) -> io::Result<usize> {
        self.operations.fetch_add(1, SeqCst);
        let result = if self.is_closed() {
            Err(ErrorKind::BrokenPipe.into())
        } else {
            operation(&self.inner)
        };
        self.operations.fetch_sub(1, SeqCst);
        result
    }
}

impl Read for &Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.unless_closed(|inner| platform::read(inner, buffer, || self.is_closed()))
    }
}

impl Write for &Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.unless_closed(|inner| platform::write(inner, bytes, || self.is_closed()))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        platform::prepare_to_drop(&self.inner);
    }
}
