//! The real service, with a note of when a page asks it something and has the answer.

use std::{
    sync::Arc,
    time::{Instant, SystemTime},
};

use async_channel::Sender;
use futures_lite::StreamExt;
use jiff::ZonedDateTime;
use lustrum_app::{
    data::{Answering, Link, Surroundings, Told},
    navigation::Page,
};
use lustrum_format::{counted, exact_count};
use lustrum_model::{DateRange, Dimension, LiveEventKind, LiveUpdate, OverviewRequest, Report};
use lustrum_protocol::{Answer, Fresh, Freshness, Request};

use crate::measured::SeenCall;

#[derive(Debug)]
pub struct Event {
    pub at: Instant,
    pub what: What,
}

#[derive(Debug, PartialEq, Eq)]
pub enum What {
    Connected,
    Asked,
    Answered(Answered),
    /// Anything else that a page can show was answered.
    AnsweredOther,
    /// The running sessions have done something.
    Told(Vec<SeenCall>),
    Presented,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Answered {
    pub page: Page,
    pub dates: DateRange,
    /// A number of the answer, in the words that the page has for it.
    pub says: String,
    /// Of an overview.
    pub tokens: Option<u64>,
}

/// The present moment for the app.
#[derive(Clone)]
pub struct Clock {
    pub start: ZonedDateTime,
    /// Since when it has gone on from there. Without it, the clock stands still.
    pub goes_since: Option<SystemTime>,
}

impl Clock {
    fn now(&self) -> ZonedDateTime {
        let elapsed = self.goes_since.and_then(|since| since.elapsed().ok());
        self.start.saturating_add(elapsed.unwrap_or_default())
    }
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

/// Those of the program itself, but for the present moment.
pub fn surroundings(clock: Clock, notes: Notes) -> Surroundings {
    let own = Surroundings::own();
    let connect = own.connector;
    let (of_service, of_instant) = (clock.clone(), clock.clone());
    Surroundings {
        connector: Arc::new(move || {
            let (connecting, clock, notes) = (connect(), of_service.clone(), notes.clone());
            Box::pin(async move {
                let service = connecting.await?;
                notes.add(What::Connected);
                Ok(Arc::new(Watched { service, clock, notes }) as Arc<dyn Link>)
            })
        }),
        clock: Arc::new(move || clock.now()),
        instant: Arc::new(move || of_instant.now().timestamp()),
        state_folder: own.state_folder,
    }
}

struct Watched {
    service: Arc<dyn Link>,
    clock: Clock,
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
                    now: self.clock.now().timestamp().as_millisecond(),
                    ..request
                };
                (Request::Overview(request), Page::Overview, dates)
            }
            Request::Sessions(request) => {
                let dates = request.filter.dates;
                (Request::Sessions(request), Page::Sessions, dates)
            }
            Request::Report(request) if request.by == Dimension::Tool => {
                let dates = request.filter.dates;
                (Request::Report(request), Page::Tools, dates)
            }
            Request::Tool(request) => {
                let dates = request.filter.dates;
                (Request::Tool(request), Page::Tools, dates)
            }
            Request::Efficiency(request) => {
                let dates = request.filter.dates;
                (Request::Efficiency(request), Page::Efficiency, dates)
            }
            other => {
                let (answering, notes) = (self.service.ask(other, slot), self.notes.clone());
                return Box::pin(async move {
                    let answer = answering.await;
                    notes.add(What::AnsweredOther);
                    answer
                });
            }
        };
        self.notes.add(What::Asked);
        let answering = self.service.ask(request, slot);
        let notes = self.notes.clone();
        Box::pin(async move {
            let answer = answering.await;
            let says = answer.as_ref().ok().and_then(|Fresh { value, .. }| number_in(value));
            if let Some(says) = says {
                let tokens = match &answer {
                    Ok(Fresh {
                        value: Answer::Overview(overview),
                        ..
                    }) => Some(overview.totals.usage.tokens.total()),
                    _ => None,
                };
                notes.add(What::Answered(Answered {
                    page,
                    dates,
                    says,
                    tokens,
                }));
            }
            answer
        })
    }

    fn changes(&self) -> Told<Freshness> {
        self.service.changes()
    }

    fn live(&self) -> Told<LiveUpdate> {
        let notes = self.notes.clone();
        Box::pin(self.service.live().inspect(move |update| {
            if let Ok(update) = update {
                notes.add(What::Told(calls_in(update)));
            }
        }))
    }
}

fn calls_in(update: &LiveUpdate) -> Vec<SeenCall> {
    let sessions = update.sessions.iter();
    let calls = sessions.flat_map(|session| {
        session.events.iter().filter_map(|event| match &event.event {
            LiveEventKind::ToolCall(call) => Some(SeenCall {
                session: session.summary.session.id.clone(),
                id: call.id.clone(),
                is_over: call.ended_at.is_some(),
            }),
            _ => None,
        })
    });
    calls.collect()
}

fn number_in(answer: &Answer) -> Option<String> {
    let says = match answer {
        Answer::Overview(overview) => format!("Exactly {} tokens", exact_count(overview.totals.usage.tokens.total())),
        Answer::Sessions(page) => counted(page.total, "session"),
        Answer::Report(Report::Tools(report)) => exact_count(report.rows.first()?.totals.calls),
        Answer::Tool(tool) => counted(tool.totals.calls, "call"),
        Answer::Efficiency(efficiency) => {
            format!(
                "Compactions, by context size: {}",
                exact_count(efficiency.compactions.total)
            )
        }
        _ => return None,
    };
    Some(says)
}
