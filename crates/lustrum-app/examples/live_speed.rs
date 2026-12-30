//! Measures the Live page with ten busy sessions, each with a new event about once a second, in a window that never shows.
//! It takes about a minute.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example live_speed
//! ```
//!
//! A frame is everything the UI thread does to draw it. What it does with an update before that is only in the time from
//! an update to its frame, which a busy machine makes longer.

mod made_up_charts;
#[expect(dead_code, reason = "shared with the pictures, which use all of it")]
mod made_up_service;

use std::{
    cell::Cell,
    fmt::Display,
    process,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use futures_lite::future::yield_now;
use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, InputEvent, ScrollDelta, ScrollEvent, Window, WindowOptions, assets::Assets, point,
    px, size, test::TestWindowExt,
};
use lustrum_app::{
    data::{Answering, Data, Link, Surroundings, Told},
    init,
    navigation::Page,
    window,
};
use lustrum_model::{
    Cost, FirstOf, LiveEvent, LiveEventKind, LivePicture, LiveSession, LiveSessionUpdate, LiveState, LiveUpdate,
    Outcome, Project, SessionKey, ThreadAtWork, ThreadId, Timestamp, ToolCallDetail,
};
use lustrum_protocol::{ClientError, Freshness, Request};

const SESSIONS: usize = 10;
/// As many as the service sends at most.
const UPDATES_A_SECOND: usize = 4;
const SECONDS: usize = 20;
const FRAMES: usize = 600;
const FRAME_AT_60: Duration = Duration::from_micros(16_667);
const LONGEST_WAIT: Duration = Duration::from_secs(5);

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        init(cx);
        let options = WindowOptions {
            show: false,
            focus: false,
            ..window::options(cx)
        };
        let (updates, coming) = async_channel::unbounded();
        let surroundings = surroundings(coming);
        let instant = surroundings.instant.clone();
        let data = Data::new(surroundings, cx);
        let opening = window::open(options, data.clone(), || {}, cx);
        cx.spawn(async move |cx| {
            let (window, _) = match opening.await {
                Ok(opened) => opened,
                Err(error) => fail(&error),
            };
            data.shown.update(cx, |shown, cx| shown.set_window_visible(true, cx));
            data.navigation
                .update(cx, |navigation, cx| navigation.open_page(Page::Live, cx));
            // A window that never shows has no size until it is given one, and the system confirms it later.
            update(window, cx, |window, _| window.resize(size(px(1360.), px(960.))));
            pause(Duration::from_millis(500), cx).await;
            let changes = Rc::new(Cell::new(0));
            let counted = changes.clone();
            let _subscription = cx.update(|cx| cx.observe(&data.running, move |_, _| counted.set(counted.get() + 1)));
            let service = Service {
                now: Box::new(move || instant().as_millisecond()),
                updates,
                changes,
                events: 0,
            };
            measure(window, service, cx).await;
            process::exit(0);
        })
        .detach();
    });
}

/// Those of the made-up service, whose clock stands still, with one that goes on from there, and with other sessions.
fn surroundings(updates: Receiver<LiveUpdate>) -> Surroundings {
    let surroundings = made_up_service::surroundings(&[], None);
    let start = (surroundings.instant)();
    let started_at = Instant::now();
    let connect = surroundings.connector;
    Surroundings {
        connector: Arc::new(move || {
            let (connecting, updates) = (connect(), updates.clone());
            Box::pin(async move {
                let service = connecting.await?;
                Ok(Arc::new(Busy { service, updates }) as Arc<dyn Link>)
            })
        }),
        instant: Arc::new(move || start.checked_add(started_at.elapsed()).unwrap_or(start)),
        ..surroundings
    }
}

struct Busy {
    service: Arc<dyn Link>,
    updates: Receiver<LiveUpdate>,
}

impl Link for Busy {
    fn program_version(&self) -> String {
        self.service.program_version()
    }

    fn ask(&self, request: Request, slot: &str) -> Answering {
        self.service.ask(request, slot)
    }

    fn changes(&self) -> Told<Freshness> {
        self.service.changes()
    }

    fn live(&self) -> Told<LiveUpdate> {
        let updates = self.updates.clone();
        Box::pin(futures_lite::stream::unfold(updates, async |updates| {
            let update = updates.recv().await.map_err(|_| ClientError::Disconnected);
            Some((update, updates))
        }))
    }
}

/// What the sessions do, and when the app has heard of it.
struct Service {
    now: Box<dyn Fn() -> Timestamp>,
    updates: Sender<LiveUpdate>,
    changes: Rc<Cell<usize>>,
    /// That each session has had.
    events: i64,
}

impl Service {
    /// Returns once the app has taken it over.
    async fn tell(&self, sessions: Vec<LiveSessionUpdate>) {
        let before = self.changes.get();
        let told_at = Instant::now();
        let update = LiveUpdate {
            sessions,
            ended: Vec::new(),
        };
        if self.updates.send(update).await.is_err() {
            fail(&"nobody listens");
        }
        while self.changes.get() == before {
            if told_at.elapsed() > LONGEST_WAIT {
                fail(&"the update didn't arrive");
            }
            yield_now().await;
        }
    }

    async fn begin(&mut self) {
        let most = LivePicture::MOST_EVENTS as i64;
        let now = (self.now)();
        let sessions = (0..SESSIONS).map(|number| {
            let events = (0..most).map(|event| {
                let started_at = now - (most - event) * 1000;
                self.event(
                    number,
                    event,
                    started_at,
                    (event + 1 < most).then_some(started_at + 700),
                )
            });
            LiveSessionUpdate {
                summary: self.summary(number, most - 1, now - 1000),
                events: events.collect(),
                replaces_events: true,
            }
        });
        self.tell(sessions.collect()).await;
        self.events = most;
    }

    /// The open call of every session in this part of a second ends, and another one begins.
    async fn go_on(&mut self, part: usize) {
        let now = (self.now)();
        let sessions = (0..SESSIONS).filter(|number| number % UPDATES_A_SECOND == part);
        let sessions = sessions.map(|number| LiveSessionUpdate {
            summary: self.summary(number, self.events, now),
            events: vec![
                self.event(number, self.events - 1, now - 1000, Some(now - 300)),
                self.event(number, self.events, now, None),
            ],
            replaces_events: false,
        });
        self.tell(sessions.collect()).await;
        if part + 1 == UPDATES_A_SECOND {
            self.events += 1;
        }
    }

    /// Every other one is of a subagent.
    fn event(&self, session: usize, number: i64, started_at: Timestamp, ended_at: Option<Timestamp>) -> LiveEvent {
        let subagent = (number % 2 == 1).then(|| "general-purpose".to_owned());
        LiveEvent {
            thread: subagent.clone().map_or(ThreadId::Main, ThreadId::Subagent),
            subagent_type: subagent,
            event: LiveEventKind::ToolCall(call(session, number, started_at, ended_at)),
        }
    }

    fn summary(&self, number: usize, event: i64, started_at: Timestamp) -> LiveSession {
        let threads = [
            ThreadAtWork {
                thread: ThreadId::Main,
                subagent_type: None,
                open_call: Some(call(number, event, started_at, None)),
            },
            ThreadAtWork {
                thread: ThreadId::Subagent("general-purpose".to_owned()),
                subagent_type: Some("general-purpose".to_owned()),
                open_call: None,
            },
        ];
        LiveSession {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: format!("session-{number}"),
            },
            title: Some(format!("Import the readings of station {number}")),
            state: Some(LiveState::Busy),
            project: Some(Project {
                root_path: format!("/work/station-{number}"),
                host: None,
                display_name: format!("station-{number}"),
            }),
            sources: vec!["claude-code".to_owned()],
            started_at: Some(number as i64),
            model: Some("claude-opus-5-6".to_owned()),
            context_tokens: Some(50_000 + event as u64 * 100),
            cost: Some(Cost {
                nanodollars: Some(event as u64 * 10_000_000),
                unpriced_tokens: 0,
            }),
            active_subagents: 1,
            at_work: FirstOf {
                first: threads.to_vec(),
                total: 2,
            },
        }
    }
}

fn call(session: usize, number: i64, started_at: Timestamp, ended_at: Option<Timestamp>) -> ToolCallDetail {
    ToolCallDetail {
        id: format!("toolu_{session}_{number}"),
        tool: "Read".to_owned(),
        descriptor: Some(format!("import/readings_{number}.rs")),
        started_at,
        has_exact_start: true,
        ended_at,
        outcome: ended_at.map(|_| Outcome::Succeeded),
        input_bytes: None,
        result_bytes: None,
    }
}

fn fail(error: &dyn Display) -> ! {
    eprintln!("could not measure: {error}");
    process::exit(1);
}

fn update<T>(window: AnyWindowHandle, cx: &mut AsyncApp, update: impl FnOnce(&mut Window, &mut App) -> T) -> T {
    match window.update(cx, |_, window, cx| update(window, cx)) {
        Ok(value) => value,
        Err(error) => fail(&error),
    }
}

async fn pause(time: Duration, cx: &mut AsyncApp) {
    cx.background_executor().timer(time).await;
}

/// Draws only what has changed.
fn draw(window: &mut Window, cx: &mut App) -> Duration {
    let started_at = Instant::now();
    window.draw(cx).clear(cx);
    started_at.elapsed()
}

fn scroll(by: f32, window: &mut Window, cx: &mut App) {
    let event = ScrollEvent {
        position: window.find("activity").bounds().center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(by))),
        ..ScrollEvent::default()
    };
    window.dispatch_event(event.to_platform_input(), cx);
}

async fn measure(window: AnyWindowHandle, mut service: Service, cx: &mut AsyncApp) {
    service.begin().await;
    update(window, cx, |window, cx| {
        draw(window, cx);
        draw(window, cx);
        println!("drawn at a scale of {}", window.scale_factor());
        if window.try_find("activity").is_none() {
            fail(&"the page has no activity");
        }
    });

    let mut whole = Vec::new();
    for _ in 0..FRAMES {
        whole.push(update(window, cx, |window, cx| {
            window.refresh();
            draw(window, cx)
        }));
    }
    print("the whole page", whole);

    follow(window, &mut service, "at the end", cx).await;

    let mut scrolled = Vec::new();
    for frame in 0..FRAMES {
        let by = if frame % 200 < 100 { 40. } else { -40. };
        scrolled.push(update(window, cx, |window, cx| {
            let started_at = Instant::now();
            scroll(by, window, cx);
            draw(window, cx);
            started_at.elapsed()
        }));
    }
    print("scrolling through the activity", scrolled);

    update(window, cx, |window, cx| {
        scroll(2000., window, cx);
        draw(window, cx);
    });
    follow(window, &mut service, "further up", cx).await;
}

async fn follow(window: AnyWindowHandle, service: &mut Service, place: &str, cx: &mut AsyncApp) {
    let (mut frames, mut all) = (Vec::new(), Vec::new());
    let time = Duration::from_secs(1) / UPDATES_A_SECOND as u32;
    for part in (0..UPDATES_A_SECOND).cycle().take(SECONDS * UPDATES_A_SECOND) {
        pause(time, cx).await;
        let told_at = Instant::now();
        service.go_on(part).await;
        frames.push(update(window, cx, draw));
        all.push(told_at.elapsed());
    }
    print(&format!("an update, {place}"), frames);
    print(&format!("from an update to its frame, {place}"), all);
}

fn print(name: &str, mut frames: Vec<Duration>) {
    frames.sort_unstable();
    let (Some(median), Some(slow), Some(slowest)) = (
        frames.get(frames.len() / 2),
        frames.get(frames.len() * 99 / 100),
        frames.last(),
    ) else {
        return;
    };
    let share = slowest.as_secs_f64() / FRAME_AT_60.as_secs_f64() * 100.;
    let ms = |time: &Duration| time.as_secs_f64() * 1000.;
    println!(
        "{name:<40} {:.2} ms, 99th percentile {:.2} ms, slowest {:.2} ms ({share:.0}% of a frame at 60 a second)",
        ms(median),
        ms(slow),
        ms(slowest)
    );
}
