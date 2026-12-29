//! What the pages show, and how it gets here from the service.

mod connection;
mod filter;
mod link;
mod pause;
mod shown;
#[cfg(test)]
pub mod stand_in;
#[cfg(test)]
mod tests;
mod trouble;

use std::sync::Arc;

use gpui_kit::{App, AppContext, Entity};
use jiff::ZonedDateTime;
use lustrum_protocol::Home;

use crate::navigation::Navigation;
pub use connection::{Connection, ConnectionEvent, ConnectionState};
pub use filter::{Chosen, Clock, Dates, FilterChanged, SharedFilter, Slice, StateFolder};
pub use link::{Answering, Connector, Link, Told, own_service};
pub use shown::{Place, Shown};
pub use trouble::Trouble;

/// What the data comes from, all of which tests and pictures replace.
#[derive(Clone)]
pub struct Surroundings {
    pub connector: Connector,
    pub clock: Clock,
    pub state_folder: StateFolder,
}

impl Surroundings {
    /// Those of the program that runs. A debug build has neither a service nor a state folder unless `LUSTRUM_HOME` is
    /// set, so that it can't touch an installed copy.
    pub fn own() -> Self {
        Self {
            connector: own_service(),
            clock: Arc::new(ZonedDateTime::now),
            state_folder: Arc::new(|| Home::read().and_then(|home| home.state_folder()).ok()),
        }
    }
}

/// What every page shares. A clone is the same data.
#[derive(Clone)]
pub struct Data {
    pub navigation: Entity<Navigation>,
    pub shown: Entity<Shown>,
    pub connection: Entity<Connection>,
    pub filter: Entity<SharedFilter>,
}

impl Data {
    /// Connects at once, so that the service gets ready while the window opens.
    pub fn new(surroundings: Surroundings, cx: &mut App) -> Self {
        let navigation = cx.new(|_| Navigation::new());
        let shown = cx.new(|cx| Shown::new(navigation.clone(), cx));
        let connection = cx.new(|cx| Connection::new(surroundings.connector, shown.clone(), cx));
        let filter = cx.new(|cx| SharedFilter::new(surroundings.clock, surroundings.state_folder, cx));
        cx.on_app_quit({
            // The window may have gone by then, and everything that belongs to it.
            let filter = filter.clone();
            move |cx| filter.read(cx).finish_writing(cx)
        })
        .detach();
        Self {
            navigation,
            shown,
            connection,
            filter,
        }
    }
}
