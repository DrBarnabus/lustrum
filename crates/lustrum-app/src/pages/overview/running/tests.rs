use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use gpui_kit::{
    Role, TestAppContext, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_model::{LiveSession, LiveSessionUpdate, LiveState, LiveUpdate, SessionKey, Timestamp};

use crate::{
    data::{
        Surroundings,
        stand_in::{NOON, SetClock, StandIn},
    },
    running::testing::{in_call, session},
    test_app::{App as TestApp, TestWindow},
};
use LiveState::{Background, Busy, Waiting};

const AT_NOON: Timestamp = 1_798_545_600_000;

struct App {
    app: TestApp,
    clock: SetClock,
    looks_at_clock: Arc<AtomicUsize>,
}

impl App {
    async fn open(sessions: Vec<LiveSession>, cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        let service = StandIn::default();
        service.tell_live(&news(sessions));
        let clock = SetClock::at(NOON);
        let looks_at_clock = Arc::new(AtomicUsize::new(0));
        let surroundings = |service: &StandIn| {
            let (counted, time) = (looks_at_clock.clone(), clock.instant());
            Surroundings {
                clock: clock.clock(),
                instant: Arc::new(move || {
                    counted.fetch_add(1, Ordering::Relaxed);
                    time()
                }),
                ..service.surroundings()
            }
        };
        let mut app = Self {
            app: TestApp::open_with_surroundings(service, surroundings, cx).await,
            clock,
            looks_at_clock,
        };
        app.settle();
        app
    }

    /// The focus can move while a frame is drawn, which then only the next one shows.
    fn settle(&mut self) {
        self.app.draw();
        self.app.draw();
    }

    fn tell(&mut self, sessions: Vec<LiveSession>) {
        self.app.service.tell_live(&news(sessions));
        self.settle();
    }

    fn end(&mut self, id: &str) {
        self.app.service.tell_live(&LiveUpdate {
            sessions: Vec::new(),
            ended: vec![key(id)],
        });
        self.settle();
    }

    fn pass(&mut self, milliseconds: u64) {
        let time = Duration::from_millis(milliseconds);
        self.clock.advance(time);
        self.app.pass(time);
        self.settle();
    }

    fn press(&mut self, key: &str) {
        self.app.press(key);
        self.settle();
    }

    fn click(&mut self, name: &str) {
        self.app.click(name);
        self.settle();
    }

    fn line(&mut self) -> String {
        self.app
            .cx
            .update(|window, _| window.find("running").label().unwrap().to_owned())
    }

    /// Those of the line, from left to right.
    fn buttons(&mut self) -> Vec<String> {
        self.app.cx.update(|window, _| {
            let buttons = window.find_all_by_role(Role::Button);
            let mut buttons: Vec<_> = buttons
                .iter()
                .filter(|button| button.path().contains(&"running".into()))
                .collect();
            buttons.sort_by_key(|button| button.bounds().left());
            let names = buttons.iter().map(|button| button.label().unwrap().to_owned());
            names.collect()
        })
    }

    fn resize(&mut self, width: f32) {
        self.app.cx.simulate_resize(size(px(width), px(700.)));
        self.settle();
    }

    fn open_session(&self) -> Option<SessionKey> {
        self.app
            .navigation()
            .read_with(&self.app.cx, |navigation, _| navigation.session().cloned())
    }

    fn tab_to(&mut self, name: &str) {
        for _ in 0..40 {
            if self.app.focused().as_deref() == Some(name) {
                return;
            }
            self.press("tab");
        }
        panic!("the keyboard doesn't reach {name}");
    }
}

fn news(sessions: Vec<LiveSession>) -> LiveUpdate {
    let sessions = sessions.into_iter().map(|summary| LiveSessionUpdate {
        summary,
        events: Vec::new(),
        replaces_events: true,
    });
    LiveUpdate {
        sessions: sessions.collect(),
        ended: Vec::new(),
    }
}

fn key(id: &str) -> SessionKey {
    session(id, None, 0).session
}

fn titled(id: &str, state: LiveState, title: &str) -> LiveSession {
    LiveSession {
        title: Some(title.to_owned()),
        ..session(id, Some(state), 1)
    }
}

fn three() -> Vec<LiveSession> {
    vec![
        session("a", Some(Waiting), 1),
        LiveSession {
            active_subagents: 2,
            ..session("b", Some(Busy), 2)
        },
        session("c", Some(Background), 3),
    ]
}

#[gpui_kit::test]
async fn the_line_says_who_runs_and_names_who_waits(cx: &mut TestAppContext) {
    let app = &mut App::open(Vec::new(), cx).await;
    assert_eq!(app.line(), "Running now: Nothing is running");
    assert_eq!(app.buttons(), Vec::<String>::new());

    let busy = LiveSession {
        at_work: in_call(Some("cargo test"), AT_NOON - 72_000),
        ..session("b", Some(Busy), 2)
    };
    app.tell(vec![busy]);
    assert_eq!(app.line(), "Running now: 1 running: Session b, busy, cargo test");
    assert_eq!(app.buttons(), ["Session b"]);

    app.tell(vec![session("b", Some(Waiting), 2)]);
    assert_eq!(app.line(), "Running now: 1 running: Session b, Waits for you");
    assert_eq!(app.buttons(), ["Session b"]);

    app.tell(three());
    assert_eq!(
        app.line(),
        "Running now: 3 running, 1 waits for you, 1 busy with 2 subagents, 1 in the background"
    );
    assert_eq!(app.buttons(), ["Session a", "Show all"]);
}

#[gpui_kit::test]
async fn what_was_known_stays_after_the_service_has_gone(cx: &mut TestAppContext) {
    let app = &mut App::open(three(), cx).await;
    let line = app.line();
    app.app.service.go_away();
    app.pass(1000);
    assert_eq!(app.line(), line);

    app.looks_at_clock.store(0, Ordering::Relaxed);
    app.pass(10_000);
    assert_eq!(app.looks_at_clock.load(Ordering::Relaxed), 0);
}

#[gpui_kit::test]
async fn nothing_is_said_before_it_is_known(cx: &mut TestAppContext) {
    let app = &mut App::open(three(), cx).await;
    let service = StandIn::default();
    service.go_away();
    let other = &mut TestApp::open_after_init(service, cx).await;
    other.pass(Duration::from_secs(1));
    assert!(app.app.has_button("Show all") && !other.has_button("Show all"));
}

#[gpui_kit::test]
async fn never_more_than_three_are_named_and_the_rest_is_on_the_live_page(cx: &mut TestAppContext) {
    let sessions = (1..=5).map(|number| session(&number.to_string(), Some(Waiting), number));
    let app = &mut App::open(sessions.collect(), cx).await;
    app.resize(2560.);
    assert_eq!(
        app.buttons(),
        ["Session 1", "Session 2", "Session 3", "and 2 more", "Show all"]
    );
    app.click("and 2 more");
    assert_eq!(app.app.shown_page(), "Live");
}

#[gpui_kit::test]
async fn show_all_leads_to_the_live_page(cx: &mut TestAppContext) {
    let app = &mut App::open(three(), cx).await;
    app.tab_to("Session a");
    app.press("right");
    assert_eq!(app.app.focused().as_deref(), Some("Show all"));
    app.press("enter");
    assert_eq!(app.app.shown_page(), "Live");

    app.app.press_with_main_modifier("1");
    app.settle();
    app.click("Show all");
    assert_eq!(app.app.shown_page(), "Live");
}

#[gpui_kit::test]
async fn with_less_room_the_others_become_a_number_and_then_names_go(cx: &mut TestAppContext) {
    let long = "Fix pairing when the network drops in the middle of the key exchange, and say so in the log";
    let mut sessions = three();
    sessions.extend([
        titled("d", Waiting, "Sort the stations by their names"),
        titled("e", Waiting, long),
    ]);
    let app = &mut App::open(sessions, cx).await;
    for scale in [1., 1.5, 2.] {
        app.app.cx.simulate_scale_factor_change(scale);
        app.resize(2560.);
        assert_eq!(app.buttons().len(), 4, "all names and the button");
        app.resize(900.);
        let buttons = app.buttons();
        assert!(buttons.contains(&"and 1 more".to_owned()) || buttons.contains(&"and 2 more".to_owned()));
        assert_eq!(buttons.last().unwrap(), "Show all");

        let bounds = app.app.cx.update(|window, _| {
            let line = window.find("running").bounds();
            let button = window.within("running").find_by_label("Show all").bounds();
            (line, button)
        });
        assert!(
            bounds.1.right() <= bounds.0.right(),
            "at a scale of {scale}: {bounds:?}"
        );
    }
}

#[gpui_kit::test]
async fn a_long_name_on_its_own_is_cut(cx: &mut TestAppContext) {
    let app = &mut App::open(
        vec![titled("a", Waiting, &"very long ".repeat(40)), three().remove(1)],
        cx,
    )
    .await;
    app.resize(900.);
    let (line, button) = app.app.cx.update(|window, _| {
        let line = window.find("running").bounds();
        (line, window.within("running").find_by_label("Show all").bounds())
    });
    assert!(
        button.right() <= line.right() && button.left() > line.left(),
        "{button:?}"
    );
}

#[gpui_kit::test]
async fn a_click_on_a_name_opens_the_session_and_the_focus_comes_back(cx: &mut TestAppContext) {
    let app = &mut App::open(three(), cx).await;
    app.click("Session a");
    assert_eq!(app.open_session(), Some(key("a")));
    app.press("escape");
    assert_eq!(app.open_session(), None);
    assert_eq!(app.app.focused().as_deref(), Some("Session a"));

    app.end("b");
    app.end("c");
    assert!(app.line().starts_with("Running now: 1 running"), "{}", app.line());
    app.click("Session a");
    assert_eq!(app.open_session(), Some(key("a")));
}

#[gpui_kit::test]
async fn a_call_is_named_after_three_seconds_and_goes_with_its_end(cx: &mut TestAppContext) {
    let app = &mut App::open(vec![session("a", Some(Busy), 1)], cx).await;
    let calling = |started_at| LiveSession {
        at_work: in_call(Some("cargo test"), started_at),
        ..session("a", Some(Busy), 1)
    };
    app.tell(vec![calling(AT_NOON)]);
    app.pass(2900);
    assert_eq!(app.line(), "Running now: 1 running: Session a, busy");
    app.pass(100);
    assert_eq!(app.line(), "Running now: 1 running: Session a, busy, cargo test");
    app.tell(vec![session("a", Some(Busy), 1)]);
    assert_eq!(app.line(), "Running now: 1 running: Session a, busy");
}

#[gpui_kit::test]
async fn nobody_looks_at_the_clock_while_the_page_is_hidden(cx: &mut TestAppContext) {
    let busy = LiveSession {
        at_work: in_call(Some("cargo test"), AT_NOON - 60_000),
        ..session("a", Some(Busy), 1)
    };
    let app = &mut App::open(vec![busy], cx).await;
    let looks_in_ten_seconds = |app: &mut App| {
        app.looks_at_clock.store(0, Ordering::Relaxed);
        for _ in 0..10 {
            app.pass(1000);
        }
        app.looks_at_clock.load(Ordering::Relaxed)
    };
    assert!(looks_in_ten_seconds(app) >= 10);

    app.app.press_with_main_modifier("3");
    assert_eq!(app.app.shown_page(), "Sessions");
    assert_eq!(looks_in_ten_seconds(app), 0);

    app.app.press_with_main_modifier("1");
    app.settle();
    assert_eq!(app.line(), "Running now: 1 running: Session a, busy, cargo test");
    assert!(looks_in_ten_seconds(app) >= 10);
}
