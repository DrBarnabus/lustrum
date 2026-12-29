//! The real service, with a note of when a page asks it something and has the answer.

use std::{sync::Arc, time::Instant};

use async_channel::Sender;
use jiff::ZonedDateTime;
use lustrum_app::{
    data::{Answering, Link, Surroundings, Told},
    navigation::Page,
};
use lustrum_model::{DateRange, LiveUpdate, OverviewRequest, Timestamp};
use lustrum_protocol::{Answer, Fresh, Freshness, Request};

#[derive(Debug, Clone, Copy)]
pub struct Event {
    pub at: Instant,
    pub what: What,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Connected,
    Asked,
    Answered(Answered),
    Presented,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answered {
    pub page: Page,
    pub dates: DateRange,
    pub sessions: u64,
}

#[derive(Clone)]
pub struct Notes(pub Sender<Event>);

impl Notes {
    pub fn add(&self, what: What) {
        let at = Instant::now();
        // Nobody reads them any more once everything is measured.
        let _ = self.0.try_send(Event { at, what });
    }
}

/// Those of the program itself, but for the present moment, which is always `now`.
pub fn surroundings(now: ZonedDateTime, notes: Notes) -> Surroundings {
    let own = Surroundings::own();
    let connect = own.connector;
    let moment = now.timestamp();
    Surroundings {
        connector: Arc::new(move || {
            let (connecting, notes) = (connect(), notes.clone());
            Box::pin(async move {
                let service = connecting.await?;
                notes.add(What::Connected);
                let now = moment.as_millisecond();
                Ok(Arc::new(Watched { service, now, notes }) as Arc<dyn Link>)
            })
        }),
        clock: Arc::new(move || now.clone()),
        instant: Arc::new(move || moment),
        state_folder: own.state_folder,
    }
}

struct Watched {
    service: Arc<dyn Link>,
    now: Timestamp,
    notes: Notes,
}

impl Link for Watched {
    fn program_version(&self) -> String {
        self.service.program_version()
    }

    fn ask(&self, request: Request, slot: &str) -> Answering {
        let (request, page, dates) = match request {
            Request::Overview(request) => {
                let dates = request.filter.dates;
                // The panel asks as of the real present.
                let request = OverviewRequest {
                    now: self.now,
                    ..request
                };
                (Request::Overview(request), Page::Overview, dates)
            }
            Request::Sessions(request) => {
                let dates = request.filter.dates;
                (Request::Sessions(request), Page::Sessions, dates)
            }
            other => return self.service.ask(other, slot),
        };
        self.notes.add(What::Asked);
        let answering = self.service.ask(request, slot);
        let notes = self.notes.clone();
        Box::pin(async move {
            let answer = answering.await;
            let sessions = match &answer {
                Ok(Fresh { value, .. }) => sessions_in(value),
                Err(_) => None,
            };
            if let Some(sessions) = sessions {
                notes.add(What::Answered(Answered { page, dates, sessions }));
            }
            answer
        })
    }

    fn changes(&self) -> Told<Freshness> {
        self.service.changes()
    }

    fn live(&self) -> Told<LiveUpdate> {
        self.service.live()
    }
}

fn sessions_in(answer: &Answer) -> Option<u64> {
    match answer {
        Answer::Overview(overview) => Some(overview.totals.sessions),
        Answer::Sessions(page) => Some(page.total),
        _ => None,
    }
}
