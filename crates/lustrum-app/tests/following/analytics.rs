//! The real analytics over the made-up history, in place of the service.

use std::{
    future,
    sync::{Arc, Mutex},
};

use futures_lite::{StreamExt, stream};
use jiff::{ZonedDateTime, tz::TimeZone};
use lustrum_app::data::{Answering, Link, Surroundings, Told};
use lustrum_model::{
    Batch, Filter, FirstOf, LiveSession, LiveSessionUpdate, LiveState, LiveUpdate, Overview, OverviewRequest, Price,
    PriceOrigin, SessionPage, SessionsRequest, Timestamp,
};
use lustrum_protocol::{Answer, Fresh, Freshness, Request};
use lustrum_query::Replica;
use lustrum_store::{ReadOnlyStore, Store};
use tempfile::TempDir;

use crate::{
    healthy::healthy,
    history::{Said, batches, prices, session_key, source},
};

const FRESHNESS: Freshness = Freshness {
    changed_at: Some(1),
    is_importing: false,
};

/// 2026-12-29 is a Tuesday.
const NOON: &str = "2026-12-29T12:00:00+00:00[Europe/London]";

pub fn now() -> Timestamp {
    NOON.parse::<ZonedDateTime>().unwrap().timestamp().as_millisecond()
}

#[derive(Clone)]
pub struct Analytics(Arc<Mutex<State>>);

struct State {
    replica: Replica,
    store: ReadOnlyStore,
    running: LiveUpdate,
    overview: Option<Overview>,
    sessions: Option<(SessionsRequest, SessionPage)>,
    // Released last, once the databases are closed.
    _folder: TempDir,
}

impl Analytics {
    /// `waiting` and `busy` are running.
    pub fn over(history: &[Said], waiting: &str, busy: &str) -> Self {
        let running = [(waiting, LiveState::Waiting), (busy, LiveState::Busy)];
        let running = running.map(|(session, state)| running_session(session, state));
        Self::of(&prices(history), batches(history), running.to_vec())
    }

    pub fn of(prices: &[Price], batches: Vec<Batch>, running: Vec<LiveSessionUpdate>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let database = folder.path().join("store.db");
        let mut writer = Store::open(&database).unwrap();
        writer.register_source(&source()).unwrap();
        writer.replace_prices(PriceOrigin::Bundled, prices).unwrap();
        for batch in batches {
            writer.apply(&batch).unwrap();
        }
        let mut store = ReadOnlyStore::open(&database).unwrap();
        let replica = Replica::open(folder.path().join("analytics.duckdb"), &mut store).unwrap();
        Self(Arc::new(Mutex::new(State {
            replica: replica.replica,
            store,
            running: LiveUpdate {
                sessions: running,
                ended: Vec::new(),
            },
            overview: None,
            sessions: None,
            _folder: folder,
        })))
    }

    pub fn surroundings(&self) -> Surroundings {
        self.surroundings_in("Europe/London")
    }

    /// The same present moment, on the clock of another zone.
    pub fn surroundings_in(&self, zone: &str) -> Surroundings {
        let analytics = self.clone();
        let noon = NOON.parse::<ZonedDateTime>().unwrap();
        let noon = noon.with_time_zone(TimeZone::get(zone).unwrap());
        let instant = noon.timestamp();
        Surroundings {
            version: "0.2.0",
            connector: Arc::new(move || {
                let link: Arc<dyn Link> = Arc::new(analytics.clone());
                Box::pin(future::ready(Ok(link)))
            }),
            clock: Arc::new(move || noon.clone()),
            instant: Arc::new(move || instant),
            state_folder: Arc::new(|| None),
            send_out: |_, _| {},
        }
    }

    /// The latest answer.
    pub fn overview(&self) -> Overview {
        self.0.lock().unwrap().overview.clone().unwrap()
    }

    /// The latest answer, and what was asked.
    pub fn sessions(&self) -> (SessionsRequest, SessionPage) {
        self.0.lock().unwrap().sessions.clone().unwrap()
    }

    /// What the latest question would have been answered with under another filter.
    pub fn sessions_under(&self, filter: Filter) -> SessionPage {
        let state = self.0.lock().unwrap();
        let (request, _) = state.sessions.clone().unwrap();
        state.replica.sessions(&SessionsRequest { filter, ..request }).unwrap()
    }
}

fn running_session(session: &str, state: LiveState) -> LiveSessionUpdate {
    LiveSessionUpdate {
        summary: LiveSession {
            session: session_key(session),
            sources: vec![source().name],
            state: Some(state),
            title: Some(session.to_owned()),
            project: None,
            started_at: None,
            model: None,
            cost: None,
            context_tokens: None,
            active_subagents: 0,
            at_work: FirstOf::default(),
        },
        events: Vec::new(),
        replaces_events: false,
    }
}

impl Link for Analytics {
    fn program_version(&self) -> String {
        healthy().program_version
    }

    fn ask(&self, request: Request, _: &str) -> Answering {
        let state = &mut *self.0.lock().unwrap();
        let value = match request {
            Request::Status => Answer::Status(Box::new(healthy())),
            Request::Overview(request) => {
                // The panel asks as of the real present, on which nothing here may depend.
                let request = OverviewRequest { now: now(), ..request };
                let overview = state.replica.overview(&request).unwrap();
                state.overview = Some(overview.clone());
                Answer::Overview(Box::new(overview))
            }
            Request::Sessions(request) => {
                let page = state.replica.sessions(&request).unwrap();
                state.sessions = Some((request, page.clone()));
                Answer::Sessions(page)
            }
            Request::Session(request) => {
                let snapshot = state.store.snapshot().unwrap();
                let id = snapshot.find_session(&request.id, request.agent_type.as_deref());
                let session = snapshot.session(id.unwrap().unwrap()).unwrap();
                Answer::Session(Box::new(session))
            }
            Request::Report(request) => Answer::Report(state.replica.report(&request).unwrap()),
            Request::Tool(request) => Answer::Tool(Box::new(state.replica.tool(&request).unwrap())),
            Request::Efficiency(request) => {
                let snapshot = state.store.snapshot().unwrap();
                Answer::Efficiency(state.replica.efficiency(&request, snapshot).unwrap())
            }
            Request::Projects => Answer::Projects(state.store.snapshot().unwrap().projects().unwrap()),
            Request::FilterOptions => Answer::FilterOptions(state.store.snapshot().unwrap().filter_options().unwrap()),
            // Such as the one that only wakes the analytics.
            _ => return Box::pin(future::pending()),
        };
        let freshness = FRESHNESS;
        Box::pin(future::ready(Ok(Fresh { freshness, value })))
    }

    fn changes(&self) -> Told<Freshness> {
        Box::pin(stream::once(Ok(FRESHNESS)).chain(stream::pending()))
    }

    fn live(&self) -> Told<LiveUpdate> {
        let running = self.0.lock().unwrap().running.clone();
        Box::pin(stream::once(Ok(running)).chain(stream::pending()))
    }
}
