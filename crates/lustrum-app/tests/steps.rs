//! Back leads from everything that can be followed to the same question as before, and Forward to the same as then. Each
//! asks for what it leads to once, and for nothing else.

#![allow(
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

#[path = "following/app.rs"]
#[expect(dead_code, reason = "shared with the tests of what is followed, which use all of it")]
mod app;
#[path = "../examples/made_up/mod.rs"]
mod made_up;
#[path = "../examples/made_up_charts/mod.rs"]
mod made_up_charts;
#[path = "../examples/made_up_service/mod.rs"]
#[expect(dead_code, reason = "shared with the pictures, which use all of it")]
mod made_up_service;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use app::{App, Hand, name};
use async_channel::{Receiver, Sender};
use gpui_kit::TestAppContext;
use lustrum_app::data::{Answering, Link, Surroundings, Told};
use lustrum_model::LiveUpdate;
use lustrum_protocol::{Freshness, Request};

const IS_MACOS: bool = cfg!(target_os = "macos");
const BACK: &str = if IS_MACOS { "cmd-[" } else { "alt-left" };
const FORWARD: &str = if IS_MACOS { "cmd-]" } else { "alt-right" };

type Questions = Arc<Mutex<Vec<Request>>>;

/// Holds back the answers to the pages while it is shut.
#[derive(Clone, Default)]
struct Gate(Arc<Mutex<Option<Lock>>>);

type Lock = (Sender<()>, Receiver<()>);

impl Gate {
    fn shut(&self) {
        *self.0.lock().unwrap() = Some(async_channel::bounded(1));
    }

    fn open(&self) {
        *self.0.lock().unwrap() = None;
    }

    /// Never gives anything, but ends with the gate.
    fn before(&self, request: &Request) -> Option<Receiver<()>> {
        let gate = self.0.lock().unwrap();
        let (_, opened) = gate.as_ref()?;
        asked_by(request).map(|_| opened.clone())
    }
}

struct Overheard {
    link: Arc<dyn Link>,
    questions: Questions,
    gate: Gate,
}

impl Link for Overheard {
    fn program_version(&self) -> String {
        self.link.program_version()
    }

    fn ask(&self, request: Request, slot: &str) -> Answering {
        self.questions.lock().unwrap().push(request.clone());
        let gate = self.gate.before(&request);
        let answering = self.link.ask(request, slot);
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.recv().await;
            }
            answering.await
        })
    }

    fn changes(&self) -> Told<Freshness> {
        self.link.changes()
    }

    fn live(&self) -> Told<LiveUpdate> {
        self.link.live()
    }
}

fn overheard(questions: &Questions, gate: &Gate) -> Surroundings {
    let surroundings = made_up_service::surroundings(&[], Some(made_up::afternoon_page()));
    let (connector, questions, gate) = (surroundings.connector, questions.clone(), gate.clone());
    Surroundings {
        connector: Arc::new(move || {
            let (connecting, questions, gate) = (connector(), questions.clone(), gate.clone());
            Box::pin(async move {
                let link = connecting.await?;
                Ok(Arc::new(Overheard { link, questions, gate }) as Arc<dyn Link>)
            })
        }),
        ..surroundings
    }
}

/// The page that asks this, and which of its questions it is.
fn asked_by(request: &Request) -> Option<(&'static str, u8)> {
    match request {
        Request::Overview(_) => Some(("Overview", 0)),
        Request::Sessions(_) => Some(("Sessions", 0)),
        Request::Report(_) => Some(("Tools", 0)),
        Request::Tool(_) => Some(("Tools", 1)),
        Request::Efficiency(_) => Some(("Efficiency", 0)),
        Request::Session(_) => Some(("Session", 0)),
        _ => None,
    }
}

#[derive(Debug, PartialEq)]
struct Shown {
    page: String,
    questions: Vec<Request>,
    /// In the timeline.
    selected: Option<String>,
}

struct Trail {
    app: App,
    questions: Questions,
    gate: Gate,
}

impl Trail {
    async fn begin(hand: Hand, cx: &mut TestAppContext) -> Self {
        let (questions, gate) = (Questions::default(), Gate::default());
        let mut app = App::open(overheard(&questions, &gate), hand, cx).await;
        app.make_room();
        Self { app, questions, gate }
    }

    fn start(&mut self, way: &Way) {
        self.app.change_filter(|chosen| *chosen = Default::default());
        (way.begin)(&mut self.app);
    }

    fn shown(&mut self) -> Shown {
        let page = self.app.page();
        let questions = self.questions.lock().unwrap();
        let latest = |which: u8| {
            let is_wanted = |request: &&Request| asked_by(request) == Some((page.as_str(), which));
            let mut request = questions.iter().rev().find(is_wanted).cloned()?;
            if let Request::Overview(request) = &mut request {
                request.now = 0;
            }
            Some(request)
        };
        Shown {
            questions: [0, 1].into_iter().filter_map(latest).collect(),
            selected: self.app.says_if_there("selected"),
            page: page.clone(),
        }
    }

    /// Returns what is shown after a step.
    #[track_caller]
    fn after(&mut self, words: &str, step: impl FnOnce(&mut App)) -> Shown {
        let before = self.questions.lock().unwrap().len();
        step(&mut self.app);
        let shown = self.shown();
        let mut asked: Vec<_> = self.questions.lock().unwrap()[before..]
            .iter()
            .filter_map(asked_by)
            .collect();
        assert!(
            asked.iter().all(|(page, _)| *page == shown.page),
            "{words}: {asked:?} on {}",
            shown.page
        );
        let count = asked.len();
        asked.sort_unstable();
        asked.dedup();
        assert_eq!(asked.len(), count, "{words}: a question was asked twice");
        shown
    }
}

struct Way {
    from: &'static str,
    begin: fn(&mut App),
    step: fn(&mut App),
    to: &'static str,
}

fn way(from: &'static str, begin: fn(&mut App), step: fn(&mut App), to: &'static str) -> Way {
    Way { from, begin, step, to }
}

fn on_overview(app: &mut App) {
    app.press_with_main_modifier("1");
}

fn on_live(app: &mut App) {
    app.press_with_main_modifier("2");
}

fn on_sessions(app: &mut App) {
    app.press_with_main_modifier("3");
}

fn on_tools(app: &mut App) {
    app.press_with_main_modifier("4");
}

fn on_efficiency(app: &mut App) {
    app.press_with_main_modifier("5");
}

fn in_session(app: &mut App) {
    on_sessions(app);
    app.follow("session-body", "", "down");
}

fn follow_last_bar(app: &mut App, chart: &str) {
    let mark = app.go_to_mark(chart, "left", "");
    app.activate_mark(&mark, true);
}

fn follow_last_point(app: &mut App, chart: &str) {
    let mark = app.go_to_mark(chart, "left", "");
    app.activate_mark(&mark, false);
}

fn ways() -> Vec<Way> {
    vec![
        way(
            "a headline number",
            on_overview,
            |app| drop(app.follow("Headline numbers", "Cache hit rate", "right")),
            "Sessions",
        ),
        way(
            "a bar of the cost",
            on_overview,
            |app| follow_last_bar(app, "cost-over-time"),
            "Sessions",
        ),
        way(
            "an hour of activity",
            on_overview,
            |app| follow_last_point(app, "activity-by-hour"),
            "Sessions",
        ),
        way(
            "sessions at once",
            on_overview,
            |app| follow_last_bar(app, "sessions-at-once"),
            "Sessions",
        ),
        way(
            "a row of a breakdown",
            on_overview,
            |app| drop(app.follow("by-project", "lantern-api. ", "down")),
            "Overview",
        ),
        way(
            "all that are running",
            on_overview,
            |app| drop(app.follow("running", "Show all", "right")),
            "Live",
        ),
        way(
            "a session that waits",
            on_overview,
            |app| drop(app.follow("running", "Fix pairing", "right")),
            "Session",
        ),
        way(
            "the chosen card",
            on_live,
            |app| drop(app.follow("chosen", "Open session", "right")),
            "Session",
        ),
        way(
            "a row of the activity",
            on_live,
            |app| {
                app.tab_into("activity");
                app.press("home");
                app.enter();
            },
            "Session",
        ),
        way(
            "a row of the sessions",
            on_sessions,
            |app| drop(app.follow("session-body", "", "down")),
            "Session",
        ),
        way(
            "a tool of a session",
            in_session,
            |app| drop(app.follow_row("tools", "Read. ")),
            "Tools",
        ),
        way(
            "a day of a tool",
            on_tools,
            |app| follow_last_bar(app, "calls-over-time"),
            "Tools",
        ),
        way(
            "a call",
            on_tools,
            |app| {
                let calls = app.names_in("calls", |name| name.contains(". Session: "));
                app.follow_row("calls", &calls[1]);
            },
            "Session",
        ),
        way(
            "a day of the cache hit rate",
            on_efficiency,
            |app| follow_last_point(app, "cache-hit-rate"),
            "Sessions",
        ),
        way(
            "a day of the failure rate",
            on_efficiency,
            |app| follow_last_point(app, "failure-rate"),
            "Tools",
        ),
        way(
            "a compaction",
            on_efficiency,
            |app| follow_last_point(app, "compactions-over-time"),
            "Session",
        ),
        way(
            "a finding",
            on_efficiency,
            |app| {
                let findings = app.names_in("findings", |name| name.contains(". "));
                app.follow_row("findings", &findings[0]);
            },
            "Session",
        ),
        way(
            "the search, to a page",
            on_overview,
            |app| app.go_to("Efficiency"),
            "Efficiency",
        ),
        way(
            "the search, to a project",
            on_tools,
            |app| {
                app.search("copperline");
                app.enter();
            },
            "Tools",
        ),
        way(
            "the search, to a project from a session",
            in_session,
            |app| {
                app.search("copperline");
                app.enter();
            },
            "Sessions",
        ),
        way(
            "the search, to a session",
            in_session,
            |app| {
                app.search("handbook");
                app.enter();
            },
            "Session",
        ),
        way(
            "the navigation",
            on_overview,
            |app| {
                let tools = app.named("navigation", "Tools").bounds().center();
                app.click_at(tools);
            },
            "Tools",
        ),
    ]
}

async fn go_and_come_back(hand: Hand, cx: &mut TestAppContext) {
    let mut trail = Trail::begin(hand, cx).await;
    for way in ways() {
        trail.start(&way);
        let Way { from, step, to, .. } = way;
        trail.app.step = from.to_owned();
        let before = trail.shown();

        let after = trail.after(from, step);
        assert_eq!(after.page, to, "{from}");
        assert_ne!(after, before, "{from}");

        assert_eq!(trail.after("Back", |app| app.press(BACK)), before, "Back from {from}");
        assert_eq!(
            trail.after("Forward", |app| app.press(FORWARD)),
            after,
            "Forward to {from}"
        );
        assert_eq!(
            trail.after("Back", |app| app.press(BACK)),
            before,
            "Back again from {from}"
        );
        if ["a compaction", "a finding"].contains(&from) {
            assert!(after.selected.is_some(), "{from}");
        }
    }
}

#[gpui_kit::test]
async fn back_leads_from_whatever_the_mouse_follows_to_the_same_question(cx: &mut TestAppContext) {
    go_and_come_back(Hand::Mouse, cx).await;
}

#[gpui_kit::test]
async fn back_leads_from_whatever_the_keyboard_follows_to_the_same_question(cx: &mut TestAppContext) {
    go_and_come_back(Hand::Keyboard, cx).await;
}

/// What a person does after a step.
#[derive(Debug, Clone, Copy)]
enum Then {
    Back,
    Forward,
    Page(&'static str),
    /// The late answers arrive, wherever the person is by now.
    Answers,
}

/// What a step comes to in the end.
#[derive(Debug, PartialEq)]
struct Outcome {
    after: String,
    page: String,
    names: Vec<String>,
    selected: Option<String>,
    focused: String,
}

/// Enough for every page to be left and reached. A day of the failure rate can't be one of them, because its first tool
/// is only chosen if its table was seen.
const WITH_LATE_ANSWERS: [&str; 7] = [
    "a headline number",
    "a row of a breakdown",
    "a row of the sessions",
    "a tool of a session",
    "a day of a tool",
    "a call",
    "a finding",
];

async fn outcomes(then: &[Then], are_answers_late: bool, cx: &mut TestAppContext) -> Vec<Outcome> {
    let mut trail = Trail::begin(Hand::Keyboard, cx).await;
    let mut outcomes = Vec::new();
    for way in ways().into_iter().filter(|way| WITH_LATE_ANSWERS.contains(&way.from)) {
        // Otherwise, what the way before has left on Tools would count as well.
        on_tools(&mut trail.app);
        trail.app.follow_row("by-tool", "Bash. ");
        trail.start(&way);
        let after = format!("{}, then {then:?}", way.from);
        trail.app.step.clone_from(&after);

        if are_answers_late {
            trail.gate.shut();
        }
        (way.step)(&mut trail.app);
        for then in then {
            match then {
                Then::Back => trail.app.press(BACK),
                Then::Forward => trail.app.press(FORWARD),
                Then::Page(key) => trail.app.press_with_main_modifier(key),
                Then::Answers => {
                    trail.gate.open();
                    trail.app.pass(Duration::ZERO);
                }
            }
        }
        trail.gate.open();
        trail.app.pass(Duration::ZERO);

        let elements = trail.app.elements_in("page");
        let names = elements.iter().map(|element| {
            // The present moment of a question is that of the real clock.
            let name = name(element);
            name.split(", the last day up to").next().unwrap_or_default().to_owned()
        });
        let names = names.collect();
        let Shown { page, selected, .. } = trail.shown();
        outcomes.push(Outcome {
            after,
            page,
            names,
            selected,
            focused: trail.app.focused_name(),
        });
    }
    outcomes
}

async fn compare(then: &[Then], prompt: &mut TestAppContext, late: &mut TestAppContext) {
    let expected = outcomes(then, false, prompt).await;
    let found = outcomes(then, true, late).await;
    assert_eq!([found.len(), expected.len()], [WITH_LATE_ANSWERS.len(); 2]);
    for (found, expected) in found.iter().zip(&expected) {
        assert_eq!(found, expected);
    }
}

#[gpui_kit::test]
async fn answers_that_come_after_the_way_back_change_nothing(prompt: &mut TestAppContext, late: &mut TestAppContext) {
    compare(&[Then::Back, Then::Answers, Then::Page("4")], prompt, late).await;
}

#[gpui_kit::test]
async fn answers_that_come_after_back_and_forward_change_nothing(
    prompt: &mut TestAppContext,
    late: &mut TestAppContext,
) {
    compare(&[Then::Back, Then::Forward], prompt, late).await;
}
