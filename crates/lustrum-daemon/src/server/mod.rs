//! Answers clients, each on threads of its own, so that none of them can hold up another or the collecting.

mod changes;
mod connection;
mod live;
mod session;
#[cfg(test)]
mod tests;

use std::{
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use lustrum_protocol::connection::{ListenError, Listener, Stream};

use crate::{
    Stopper,
    collecting::{PriceChecker, Rereader},
    status::StatusBoard,
    supervisor::Asker,
};
pub use changes::ChangeFeed;
pub use connection::Connection;
#[cfg(test)]
pub use live::Known;
pub use live::LiveFeed;
pub use session::{SessionDesk, Sessions};

const MOST_CONNECTIONS: usize = 64;
const TIME_AFTER_AN_ERROR: Duration = Duration::from_millis(100);

/// What a request may need to be answered.
#[derive(Debug)]
pub struct Services {
    pub analytics: Asker,
    pub changes: Arc<ChangeFeed>,
    pub live: Arc<LiveFeed>,
    pub status: Arc<StatusBoard>,
    pub rereader: Rereader,
    pub price_checker: PriceChecker,
    pub sessions: SessionDesk,
    pub stopper: Stopper,
}

/// Every open connection. They are closed when this is dropped.
#[derive(Debug, Default)]
pub struct Connections(Arc<Mutex<Vec<Arc<Connection>>>>);

impl Drop for Connections {
    fn drop(&mut self) {
        for connection in lock(&self.0).iter() {
            connection.close();
        }
    }
}

/// Lets clients connect until it is dropped. The clients that are connected stay so.
#[derive(Debug)]
pub struct Listening {
    state_folder: PathBuf,
    has_stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Listening {
    pub fn start(state_folder: &Path, connections: &Connections, services: Services) -> Result<Self, ListenError> {
        let listener = Listener::open(state_folder)?;
        let has_stopped = Arc::new(AtomicBool::new(false));
        let door = Door {
            has_stopped: Arc::clone(&has_stopped),
            connections: Arc::clone(&connections.0),
            services: Arc::new(services),
        };
        let thread = thread::Builder::new()
            .name("listener".to_owned())
            .spawn(move || door.keep(&listener))?;
        Ok(Self {
            state_folder: state_folder.to_owned(),
            has_stopped,
            thread: Some(thread),
        })
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.has_stopped.store(true, SeqCst);
        // Nothing but a client ends the wait for one, and one that leaves before it is accepted doesn't count. If the file
        // that leads to the pipe or socket has gone, the thread is left waiting.
        if let Ok(_client) = Stream::connect(&self.state_folder)
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

struct Door {
    has_stopped: Arc<AtomicBool>,
    connections: Arc<Mutex<Vec<Arc<Connection>>>>,
    services: Arc<Services>,
}

impl Door {
    fn keep(&self, listener: &Listener) {
        let mut last_error = None;
        for number in 0.. {
            let stream = listener.accept();
            if self.has_stopped.load(SeqCst) {
                return;
            }
            match stream {
                Ok(stream) => self.admit(number, stream),
                Err(error) => {
                    log_unless_repeated(&error, &mut last_error);
                    thread::sleep(TIME_AFTER_AN_ERROR);
                }
            }
        }
    }

    fn admit(&self, number: u64, stream: Stream) {
        let connection = Arc::new(Connection::new(number, stream));
        {
            let mut connections = lock(&self.connections);
            if connections.len() >= MOST_CONNECTIONS {
                let Some(silent) = connections.iter().position(|connection| !connection.is_greeted()) else {
                    tracing::debug!("a client was turned away, because too many are connected");
                    return;
                };
                connections.remove(silent).close();
            }
            connections.push(Arc::clone(&connection));
        }
        let served = Served {
            connection,
            connections: Arc::clone(&self.connections),
        };
        let services = Arc::clone(&self.services);
        let spawned = thread::Builder::new().name("requests".to_owned()).spawn(move || {
            if let Err(error) = served.connection.serve(&services) {
                tracing::warn!("a client could not be answered: {error}");
            }
        });
        if let Err(error) = spawned {
            tracing::warn!("a client could not be served: {error}");
        }
    }
}

fn log_unless_repeated(error: &io::Error, last: &mut Option<ErrorKind>) {
    if last.replace(error.kind()) != Some(error.kind()) {
        tracing::warn!("a client could not connect: {error}");
    }
}

/// Forgets the connection when it is dropped, whether or not it could be served.
struct Served {
    connection: Arc<Connection>,
    connections: Arc<Mutex<Vec<Arc<Connection>>>>,
}

impl Drop for Served {
    fn drop(&mut self) {
        lock(&self.connections).retain(|other| !Arc::ptr_eq(other, &self.connection));
    }
}

fn lock(connections: &Mutex<Vec<Arc<Connection>>>) -> MutexGuard<'_, Vec<Arc<Connection>>> {
    connections.lock().unwrap_or_else(PoisonError::into_inner)
}
