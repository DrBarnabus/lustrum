use std::{sync::Arc, time::Duration};

use futures_lite::{StreamExt, future};
use gpui_kit::{Context, Entity, EventEmitter, Subscription, Task};
use jiff::civil::date;
use lustrum_model::{DateRange, Dimension, Filter, ReportRequest};
use lustrum_protocol::{ClientError, Freshness, Request, ServiceError};

use super::{
    link::{Connector, Link, Told},
    pause::Pause,
    shown::Shown,
    trouble::Trouble,
};

/// A service that is only restarted is back sooner, and nobody needs to hear of that.
const WORTH_SAYING: Duration = Duration::from_secs(1);
/// How long a service that works needs at most for what it has in memory.
pub(super) const ANSWERS_WITHIN: Duration = Duration::from_secs(5);
/// One that is lost sooner than this doesn't count as one that works.
const WORKS_AFTER: Duration = Duration::from_secs(5);
const KEEPS_STOPPING: u32 = 3;

/// The connection to the service. It is made again by itself whenever it is lost, but only while the window can be seen,
/// because that starts the service.
pub struct Connection {
    connector: Connector,
    shown: Entity<Shown>,
    phase: Phase,
    pause: Pause,
    /// How often in a row it was lost too soon to count as one that works.
    stops: u32,
    program_version: Option<String>,
    freshness: Option<Freshness>,
    trouble: Option<Trouble>,
    is_missed: bool,
    _missing: Task<()>,
    _shown: Subscription,
}

enum Phase {
    /// Until the window can be seen.
    Resting,
    Pausing {
        _task: Task<()>,
    },
    Connecting {
        _task: Task<()>,
    },
    Connected {
        link: Arc<dyn Link>,
        /// Whether it has lasted for a while.
        works: bool,
        _changes: Task<()>,
        _proof: Task<()>,
    },
    /// Nothing but a person can help.
    GivenUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState<'a> {
    /// Not connected, but for so short a time that it isn't worth saying.
    Connecting,
    Connected,
    /// It is tried again and again, even if that succeeds for moments. The trouble is that of the last attempt, if one has
    /// failed yet.
    Missing(Option<&'a Trouble>),
    /// It isn't tried again, because this version can't talk to the service.
    OtherVersion(&'a Trouble),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionEvent {
    Connected {
        freshness: Freshness,
        /// After an upgrade, which can count otherwise.
        is_other_program: bool,
    },
    Lost,
    /// Stored data has changed, or the status if it is as fresh as before.
    Changed(Freshness),
}

impl EventEmitter<ConnectionEvent> for Connection {}

impl Connection {
    pub(super) fn new(connector: Connector, shown: Entity<Shown>, cx: &mut Context<Self>) -> Self {
        let mut connection = Self {
            connector,
            _shown: cx.observe(&shown, |connection, _, cx| {
                if matches!(connection.phase, Phase::Resting) {
                    connection.connect(cx);
                }
            }),
            shown,
            phase: Phase::Resting,
            pause: Pause::default(),
            stops: 0,
            program_version: None,
            freshness: None,
            trouble: None,
            is_missed: false,
            _missing: Task::ready(()),
        };
        connection.miss(cx);
        connection.connect(cx);
        connection
    }

    pub fn state(&self) -> ConnectionState<'_> {
        match (&self.phase, &self.trouble) {
            (Phase::Connected { .. }, None) => ConnectionState::Connected,
            (Phase::GivenUp, Some(trouble)) => ConnectionState::OtherVersion(trouble),
            (_, trouble) if trouble.is_some() || self.is_missed => ConnectionState::Missing(trouble.as_ref()),
            _ => ConnectionState::Connecting,
        }
    }

    /// Why nothing can be asked, as far as that is worth saying.
    pub fn trouble(&self) -> Option<&Trouble> {
        match self.state() {
            ConnectionState::Missing(trouble) => trouble,
            ConnectionState::OtherVersion(trouble) => Some(trouble),
            ConnectionState::Connecting | ConnectionState::Connected => None,
        }
    }

    pub(super) fn freshness(&self) -> Option<Freshness> {
        self.freshness
    }

    pub(super) fn link(&self) -> Option<&Arc<dyn Link>> {
        match &self.phase {
            Phase::Connected { link, .. } => Some(link),
            _ => None,
        }
    }

    /// Does so at once, instead of after the present pause or never.
    pub fn try_again(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Resting | Phase::Pausing { .. } | Phase::GivenUp) {
            self.pause = Pause::default();
            self.connect(cx);
        }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if !self.shown.read(cx).is_window_visible() {
            self.phase = Phase::Resting;
            return;
        }
        let connecting = cx.background_executor().spawn((self.connector)());
        let task = cx.spawn(async move |connection, cx| {
            let result = match connecting.await {
                Ok(link) => {
                    let limit = cx.background_executor().timer(ANSWERS_WITHIN);
                    future::or(greet(link), async {
                        limit.await;
                        Err(ClientError::TimedOut)
                    })
                    .await
                    .map_err(ServiceError::from)
                }
                Err(error) => Err(error),
            };
            let _ = connection.update(cx, |connection, cx| match result {
                Ok(greeted) => connection.begin(greeted, cx),
                Err(ServiceError::Client(ClientError::Disconnected)) => connection.lose(cx),
                Err(error) => connection.fail(&error, cx),
            });
        });
        self.phase = Phase::Connecting { _task: task };
        cx.notify();
    }

    fn begin(&mut self, greeted: Greeted, cx: &mut Context<Self>) {
        let Greeted {
            link,
            freshness,
            mut changes,
        } = greeted;
        let follow = cx.spawn(async move |connection, cx| {
            while let Some(Ok(freshness)) = changes.next().await {
                let told = connection.update(cx, |connection, cx| {
                    connection.freshness = Some(freshness);
                    cx.emit(ConnectionEvent::Changed(freshness));
                });
                if told.is_err() {
                    return;
                }
            }
            let _ = connection.update(cx, Self::lose);
        });
        let a_while = cx.background_executor().timer(WORKS_AFTER);
        let proof = cx.spawn(async move |connection, cx| {
            a_while.await;
            let _ = connection.update(cx, |connection, cx| {
                if let Phase::Connected { works, .. } = &mut connection.phase {
                    *works = true;
                }
                connection.pause = Pause::default();
                connection.stops = 0;
                connection.trouble = None;
                cx.notify();
            });
        });
        self.freshness = Some(freshness);
        let program_version = link.program_version();
        let before = self.program_version.replace(program_version.clone());
        self.phase = Phase::Connected {
            link,
            works: false,
            _changes: follow,
            _proof: proof,
        };
        if self.stops < KEEPS_STOPPING {
            self.trouble = None;
        }
        self.is_missed = false;
        self._missing = Task::ready(());
        cx.emit(ConnectionEvent::Connected {
            freshness,
            is_other_program: before.is_some_and(|before| before != program_version),
        });
        cx.notify();
    }

    pub(super) fn give_up_waiting(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Connected { .. }) {
            self.fail(&ClientError::TimedOut.into(), cx);
            cx.emit(ConnectionEvent::Lost);
        }
    }

    fn lose(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Connected { works: true, .. }) {
            self.stops += 1;
        }
        if self.stops >= KEEPS_STOPPING {
            self.trouble = Some(Trouble::with_service_that_keeps_stopping());
        }
        self.miss(cx);
        self.connect_after_a_pause(cx);
        cx.emit(ConnectionEvent::Lost);
        cx.notify();
    }

    fn fail(&mut self, error: &ServiceError, cx: &mut Context<Self>) {
        tracing::debug!("can't connect to the service: {error}");
        self.trouble = Some(Trouble::with_connection(error));
        if matches!(error, ServiceError::Client(ClientError::OtherVersion(_))) {
            self.phase = Phase::GivenUp;
        } else {
            self.connect_after_a_pause(cx);
        }
        cx.notify();
    }

    fn connect_after_a_pause(&mut self, cx: &mut Context<Self>) {
        let pause = cx.background_executor().timer(self.pause.next());
        let task = cx.spawn(async move |connection, cx| {
            pause.await;
            let _ = connection.update(cx, Self::connect);
        });
        self.phase = Phase::Pausing { _task: task };
    }

    fn miss(&mut self, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(WORTH_SAYING);
        self._missing = cx.spawn(async move |connection, cx| {
            wait.await;
            let _ = connection.update(cx, |connection, cx| {
                connection.is_missed = true;
                cx.notify();
            });
        });
    }
}

struct Greeted {
    link: Arc<dyn Link>,
    freshness: Freshness,
    changes: Told<Freshness>,
}

async fn greet(link: Arc<dyn Link>) -> Result<Greeted, ClientError> {
    // The first question starts the analytics, which would otherwise wait for the first page.
    drop(link.ask(Request::Report(cheapest_report()), "analytics"));
    let status = link.ask(Request::Status, "greeting");
    let mut changes = link.changes();
    let freshness = changes.next().await.unwrap_or(Err(ClientError::Disconnected))?;
    status.await?;
    Ok(Greeted {
        link,
        freshness,
        changes,
    })
}

/// Lustrum has no data from that day.
fn cheapest_report() -> ReportRequest {
    let day = Some(date(2000, 1, 1));
    ReportRequest {
        filter: Filter::new("UTC", DateRange { first: day, last: day }),
        by: Dimension::Day,
    }
}
