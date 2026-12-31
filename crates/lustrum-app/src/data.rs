//! What the pages show, and how it gets here from the service.
//!
//! A page makes a [`Panel`] for each thing that it shows, and draws its [`content`](Panel::content). Everything else
//! happens by itself: connecting, asking again, and resting while the page can't be seen.

mod connection;
mod early;
mod filter;
mod keeper;
mod kept;
mod link;
mod logs;
mod outgoing;
mod panel;
mod pause;
mod question;
mod running;
mod shown;
#[cfg(test)]
pub mod stand_in;
#[cfg(test)]
mod tests;
mod trouble;

use std::{path::PathBuf, sync::Arc};

use gpui_kit::{App, AppContext, Entity};
use jiff::ZonedDateTime;
use lustrum_model::{Filter, Project, Timestamp};
use lustrum_protocol::Home;

use crate::navigation::Navigation;
pub use connection::{Connection, ConnectionEvent, ConnectionState};
pub use early::EarlyConnection;
pub use filter::{Chosen, Clock, Dates, FilterChanged, SharedFilter, Slice, StateFolder};
pub(crate) use keeper::{Keeper, KeptFile};
pub use kept::KeptReport;
pub use link::{Answering, Connector, Link, Told, own_service};
pub use outgoing::{Outgoing, SendOut, to_the_system};
pub use panel::{Content, Panel};
pub use question::{AskFilterOptions, AskOverview, AskProjects, AskStatus, Question, Renewal};
pub use running::RunningSessions;
pub use shown::{Place, Shown};
pub use trouble::Trouble;

/// What the data comes from, all of which tests and pictures replace.
#[derive(Clone)]
pub struct Surroundings {
    /// Of this program.
    pub version: &'static str,
    pub connector: Connector,
    pub clock: Clock,
    /// Only the present moment, which unlike `clock` is for the UI thread too.
    pub instant: Instants,
    pub state_folder: StateFolder,
    pub send_out: SendOut,
}

impl Surroundings {
    /// Those of the program that runs. A debug build has neither a service nor a state folder unless `LUSTRUM_HOME` is
    /// set, so that it can't touch an installed copy.
    pub fn own() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION"),
            connector: own_service(),
            clock: Arc::new(ZonedDateTime::now),
            instant: Arc::new(jiff::Timestamp::now),
            state_folder: Arc::new(own_state_folder),
            send_out: to_the_system,
        }
    }
}

/// `None` for a debug build unless `LUSTRUM_HOME` is set.
pub fn own_state_folder() -> Option<PathBuf> {
    Home::read().and_then(|home| home.state_folder()).ok()
}

pub type Instants = Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>;

/// What every page shares. A clone is the same data.
#[derive(Clone)]
pub struct Data {
    /// Of this program.
    pub version: &'static str,
    pub navigation: Entity<Navigation>,
    pub shown: Entity<Shown>,
    pub connection: Entity<Connection>,
    pub filter: Entity<SharedFilter>,
    pub running: Entity<RunningSessions>,
    pub status: Entity<Panel<AskStatus>>,
    /// Every project, as last heard of by the filter bar, for others that name them.
    pub project_names: Entity<Vec<Project>>,
    instant: Instants,
    state_folder: StateFolder,
    /// Everything that is copied or opened goes through it.
    pub send_out: SendOut,
}

impl Data {
    /// Connects at once, so that the service gets ready while the window opens.
    pub fn new(surroundings: Surroundings, cx: &mut App) -> Self {
        Self::with_early_connection(surroundings, None, cx)
    }

    /// Takes over the first attempt to connect, which has to be one of these surroundings.
    pub fn with_early_connection(surroundings: Surroundings, early: Option<EarlyConnection>, cx: &mut App) -> Self {
        let state_folder = surroundings.state_folder;
        let clock = surroundings.clock;
        let filter = cx.new(|cx| SharedFilter::new(clock, state_folder.clone(), cx));
        let navigation = cx.new(|_| Navigation::new(filter.clone()));
        let shown = cx.new(|cx| Shown::new(navigation.clone(), cx));
        let connection = cx.new(|cx| Connection::new(surroundings.connector, early, shown.clone(), cx));
        let running =
            cx.new(|cx| RunningSessions::new(connection.clone(), shown.clone(), surroundings.instant.clone(), cx));
        let status = cx.new(|cx| Panel::new(Place::Everywhere, &connection, &filter, &shown, |_| AskStatus, cx));
        let project_names = cx.new(|_| Vec::new());
        cx.on_app_quit({
            // The window may have gone by then, and everything that belongs to it.
            let filter = filter.clone();
            move |cx| filter.read(cx).write_at_the_end()
        })
        .detach();
        Self {
            version: surroundings.version,
            navigation,
            shown,
            connection,
            filter,
            running,
            status,
            instant: surroundings.instant,
            project_names,
            state_folder,
            send_out: surroundings.send_out,
        }
    }

    /// The present moment.
    pub fn now(&self) -> Timestamp {
        (self.instant)().as_millisecond()
    }

    pub fn open_log_folder(&self, cx: &mut App) {
        let data_folder = match self.status.read(cx).content(cx) {
            Content::Value { value, .. } => Some(PathBuf::from(&value.folders.data)),
            _ => None,
        };
        let (state_folder, send_out) = (self.state_folder.clone(), self.send_out);
        let find = cx
            .background_executor()
            .spawn(async move { logs::latest(&state_folder()?, data_folder) });
        cx.spawn(async move |cx| {
            if let Some(folder) = find.await {
                cx.update(|cx| send_out(Outgoing::Opened(&folder), cx));
            }
        })
        .detach();
    }

    /// For a report that only has to be asked now and then. Each needs a slot of its own.
    pub fn kept_report(&self, slot: &'static str, cx: &mut App) -> Entity<KeptReport> {
        cx.new(|_| KeptReport::new(self.connection.clone(), slot))
    }

    /// Something that is shown in one place, and isn't asked before that can be seen. `question` is called at every
    /// change of the filter, so it should only put the question together.
    pub fn panel<Q: Question>(
        &self,
        place: Place,
        question: impl Fn(&Filter) -> Q + 'static,
        cx: &mut App,
    ) -> Entity<Panel<Q>> {
        cx.new(|cx| Panel::new(place, &self.connection, &self.filter, &self.shown, question, cx))
    }
}
