//! What the pages show, and how it gets here from the service.

mod connection;
mod link;
mod pause;
mod shown;
#[cfg(test)]
pub mod stand_in;
#[cfg(test)]
mod tests;
mod trouble;

use gpui_kit::{App, AppContext, Entity};

use crate::navigation::Navigation;
pub use connection::{Connection, ConnectionEvent, ConnectionState};
pub use link::{Answering, Connector, Link, Told, own_service};
pub use shown::{Place, Shown};
pub use trouble::Trouble;

/// What the data comes from, all of which tests and pictures replace.
#[derive(Clone)]
pub struct Surroundings {
    pub connector: Connector,
}

impl Surroundings {
    /// Those of the program that runs. A debug build has no service unless `LUSTRUM_HOME` is set, so that it can't touch an installed copy.
    pub fn own() -> Self {
        Self {
            connector: own_service(),
        }
    }
}

/// What every page shares. A clone is the same data.
#[derive(Clone)]
pub struct Data {
    pub navigation: Entity<Navigation>,
    pub shown: Entity<Shown>,
    pub connection: Entity<Connection>,
}

impl Data {
    /// Connects at once, so that the service gets ready while the window opens.
    pub fn new(surroundings: Surroundings, cx: &mut App) -> Self {
        let navigation = cx.new(|_| Navigation::new());
        let shown = cx.new(|cx| Shown::new(navigation.clone(), cx));
        let connection = cx.new(|cx| Connection::new(surroundings.connector, shown.clone(), cx));
        Self {
            navigation,
            shown,
            connection,
        }
    }
}
