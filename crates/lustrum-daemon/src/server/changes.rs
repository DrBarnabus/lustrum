use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use lustrum_protocol::Freshness;
use lustrum_store::LastChange;

use super::connection::Connection;

/// Tells subscribed clients that stored data or something in the status that they should know of has changed.
#[derive(Default)]
pub struct ChangeFeed(Mutex<Feed>);

#[derive(Default)]
struct Feed {
    last_change: Option<LastChange>,
    is_importing: bool,
    subscribers: Vec<Weak<Connection>>,
}

impl ChangeFeed {
    /// Never waits for a client. The same change can be told of any number of times.
    pub fn tell(&self, last_change: Option<LastChange>, is_importing: bool) {
        let mut feed = self.lock();
        if (feed.last_change, feed.is_importing) == (last_change, is_importing) {
            return;
        }
        (feed.last_change, feed.is_importing) = (last_change, is_importing);
        feed.notify();
    }

    pub fn tell_of_import(&self, is_importing: bool) {
        let last_change = self.lock().last_change;
        self.tell(last_change, is_importing);
    }

    /// Says that the status has news, even though the data is as fresh as before. Never waits for a client.
    pub fn tell_of_status(&self) {
        self.lock().notify();
    }

    pub fn freshness(&self) -> Freshness {
        self.lock().freshness()
    }

    /// Everything that is told of later than this reaches the connection.
    pub fn subscribe(&self, connection: &Arc<Connection>, id: u64, slot: Option<String>) {
        let mut feed = self.lock();
        connection.begin_subscription(id, slot, feed.freshness());
        let subscriber = Arc::downgrade(connection);
        if !feed.subscribers.iter().any(|other| other.ptr_eq(&subscriber)) {
            feed.subscribers.push(subscriber);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Feed> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Feed {
    fn notify(&mut self) {
        let freshness = self.freshness();
        self.subscribers.retain(|subscriber| match subscriber.upgrade() {
            Some(connection) => {
                connection.note_change(freshness);
                true
            }
            None => false,
        });
    }

    fn freshness(&self) -> Freshness {
        Freshness {
            changed_at: self.last_change.map(|change| change.stored_at),
            is_importing: self.is_importing,
        }
    }
}

impl fmt::Debug for ChangeFeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ChangeFeed").finish_non_exhaustive()
    }
}
