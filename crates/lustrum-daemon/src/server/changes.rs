use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use lustrum_protocol::Freshness;
use lustrum_store::LastChange;

use super::connection::Connection;

/// Tells subscribed clients that stored data has changed.
#[derive(Default)]
pub struct ChangeFeed(Mutex<Feed>);

#[derive(Default)]
struct Feed {
    last_change: Option<LastChange>,
    subscribers: Vec<Weak<Connection>>,
}

impl ChangeFeed {
    /// Never waits for a client. The same change can be told of any number of times.
    pub fn tell(&self, last_change: Option<LastChange>) {
        let mut feed = self.lock();
        if feed.last_change == last_change {
            return;
        }
        feed.last_change = last_change;
        let freshness = feed.freshness();
        feed.subscribers.retain(|subscriber| match subscriber.upgrade() {
            Some(connection) => {
                connection.note_change(freshness);
                true
            }
            None => false,
        });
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
    fn freshness(&self) -> Freshness {
        Freshness {
            changed_at: self.last_change.map(|change| change.stored_at),
        }
    }
}

impl fmt::Debug for ChangeFeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ChangeFeed").finish_non_exhaustive()
    }
}
