use std::{cell::RefCell, fs, rc::Rc, sync::Arc};

use gpui_kit::{
    Entity, Pixels, TestAppContext, VisualTestContext, size,
    test::{ElementSnapshot, TestQueryExt, TestWindowExt},
};
use jiff::tz::TimeZone;
use lustrum_model::{Cost, SessionDetail, ThreadId, Timestamp, Tokens, TranscriptLocation, Usage};

use super::{SessionPage, words};
use crate::{
    data::stand_in::StandIn,
    frame::Frame,
    timeline::made_up::{AFTERNOON, MINUTE, SECOND, afternoon_page, call, main_thread, session, subagent, thread},
    window::{open, options},
};

struct App {
    frame: Entity<Frame>,
    page: Entity<SessionPage>,
    cx: VisualTestContext,
}

impl App {
    async fn open(detail: SessionDetail, cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        let data = cx.update(|cx| StandIn::default().data(cx));
        let (window, frame) = cx
            .update(|cx| open(options(cx), data, || {}, cx))
            .await
            .expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        let navigation = frame.read_with(&cx, |frame, _| frame.navigation().clone());
        let key = detail.summary.session.clone();
        navigation.update(&mut cx, |navigation, cx| navigation.open_session(key, cx));
        cx.run_until_parked();
        let page = frame.read_with(&cx, |frame, _| frame.session.clone().expect("the session is open"));
        let mut app = Self { frame, page, cx };
        app.show(detail);
        app
    }

    fn show(&mut self, detail: SessionDetail) {
        self.frame.update(&mut self.cx, |frame, cx| {
            frame.show_session(Arc::new(detail), None, TimeZone::UTC, cx);
        });
        self.draw();
    }

    fn draw(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| window.render_frame(cx));
        }
    }

    fn press(&mut self, key: &str) {
        self.cx.update(|window, cx| window.press(key, cx));
        self.draw();
    }

    fn focused(&mut self) -> String {
        self.cx.update(|window, _| {
            window
                .elements()
                .into_iter()
                // The timeline's groups track no handle of their own, which the test platform can't answer for.
                .filter(|element| !format!("{:?}", element.path().last()).contains("\"group\""))
                .filter(|element| element.focused() == Some(true))
                .max_by_key(|element| element.path().len())
                .and_then(|element| element.label().map(str::to_owned))
                .unwrap_or_default()
        })
    }

    fn tab_to(&mut self, start: &str) {
        for _ in 0..60 {
            if self.focused().starts_with(start) {
                return;
            }
            self.press("tab");
        }
        let seen: Vec<_> = (0..24)
            .map(|_| {
                self.press("tab");
                self.focused()
            })
            .collect();
        panic!("Tab doesn't reach {start}, only {seen:#?}");
    }

    fn scrolled(&self) -> Pixels {
        self.page.read_with(&self.cx, |page, _| page.scroll.offset().y)
    }

    fn click(&mut self, name: &str) {
        let centre = self.element(name).bounds().center();
        self.cx.update(|window, cx| window.drag(centre, centre, cx));
        self.draw();
    }

    fn find(&mut self, start: &str) -> Option<ElementSnapshot> {
        self.cx.update(|window, _| {
            window
                .elements()
                .into_iter()
                .find(|element| element.label().is_some_and(|label| label.starts_with(start)))
        })
    }

    fn element(&mut self, start: &str) -> ElementSnapshot {
        self.find(start).unwrap_or_else(|| panic!("nothing is called {start}"))
    }

    fn resize(&mut self, width: f32, height: f32) {
        self.cx.simulate_resize(size(gpui_kit::px(width), gpui_kit::px(height)));
        self.draw();
    }
}

#[gpui_kit::test]
async fn the_page_has_the_numbers_of_the_session(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    for name in [
        "Cost, API-equivalent: $10.72. 66.3% in the main thread",
        "Unattributed cost: $0.29. of $11.01 recorded",
        "Tokens: 28.7M. 96.4% cache hit rate",
        "Active time: 51m 25s. of 55m 10s in all",
        "Subagents: 5. 35m 46s combined",
        "Tool calls: 395. 9 failed",
        "Context size: 59K. 2 compactions",
        "Tue 22 Dec 2026, 14:02 to 14:57",
        "Claude Code 2.1.354",
        "Move the tide tables to the new importer",
    ] {
        app.element(name);
    }
}

#[gpui_kit::test]
async fn a_session_of_which_nothing_is_known_says_so(cx: &mut TestAppContext) {
    let unknown = Usage {
        cost: Cost {
            nanodollars: None,
            unpriced_tokens: 12_300,
        },
        tokens: Tokens::default(),
    };
    let mut detail = session(vec![thread(ThreadId::Main)]);
    detail.summary.title = None;
    detail.summary.branches.clear();
    detail.summary.usage = unknown;
    detail.client_version = None;
    let mut app = App::open(detail, cx).await;
    for name in [
        "Session without a title",
        "Project not known",
        "Branch not known",
        "Time not known",
        "Claude Code, version not known",
        "Cost, API-equivalent: No price. 12K unpriced",
        "Unattributed cost: Not known. Some usage has no price",
        "Tokens: 0. Cache hit rate not known",
        "Active time: 0s. End not known",
        "Subagents: 0",
        "Context size: Not known. No compactions",
        "No transcript file is known",
        "No times are known",
    ] {
        app.element(name);
    }
    assert!(app.find("Timeline").is_none());
}

#[gpui_kit::test]
async fn a_single_message_and_a_negative_difference_are_written_as_they_are(cx: &mut TestAppContext) {
    let mut detail = session(vec![main_thread(vec![call(
        "a",
        "Read",
        AFTERNOON..AFTERNOON + SECOND,
    )])]);
    detail.summary.usage.cost.nanodollars = Some(1_000_000_000);
    detail.unattributed_nanodollars = Some(-120_000_000);
    let mut app = App::open(detail, cx).await;
    app.element("Unattributed cost: -$0.12. of $0.88 recorded");
    app.element("Cost, API-equivalent: $1.00. All in the main thread");
}

#[gpui_kit::test]
async fn very_long_names_stay_within_a_narrow_window(cx: &mut TestAppContext) {
    let long = "a-very-long-name-that-goes-on-".repeat(20);
    let mut detail = session(vec![
        main_thread(vec![call("a", &long, AFTERNOON..AFTERNOON + SECOND)]),
        subagent("one", &long, vec![call("b", "Read", AFTERNOON..AFTERNOON + SECOND)]),
    ]);
    detail.summary.title = Some(long.clone());
    detail.summary.branches = vec![long.clone()];
    detail.transcript = Some(TranscriptLocation {
        source: "wsl".to_owned(),
        path: long.clone(),
        expired: false,
    });
    let mut app = App::open(detail, cx).await;
    app.resize(900., 520.);
    for name in [long.as_str(), "Show transcript file"] {
        let right = app.element(name).bounds().right();
        assert!(right <= gpui_kit::px(900.), "{name}: {right:?}");
    }
}

#[gpui_kit::test]
async fn the_transcript_file_is_shown_only_if_it_is_there(cx: &mut TestAppContext) {
    let folder = std::env::temp_dir().join(format!("lustrum-app-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("made-up.jsonl");
    fs::write(&file, "").unwrap();
    let at = |path: &std::path::Path| {
        let mut detail = afternoon_page();
        detail.transcript = Some(TranscriptLocation {
            source: "windows".to_owned(),
            path: path.display().to_string(),
            expired: false,
        });
        detail
    };
    let mut app = App::open(at(&file), cx).await;
    let revealed = Rc::new(RefCell::new(Vec::new()));
    let telling = revealed.clone();
    app.page.update(&mut app.cx, |page, _| {
        page.reveal = Rc::new(move |path, _| telling.borrow_mut().push(path.to_owned()));
    });

    app.click("Show transcript file");
    assert_eq!(*revealed.borrow(), std::slice::from_ref(&file));
    assert!(app.find("The file can't be reached").is_none());

    app.show(at(&folder.join("gone.jsonl")));
    app.click("Show transcript file");
    assert_eq!(revealed.borrow().len(), 1);
    app.element("The file can't be reached from here");
    app.show(at(&file));
    assert!(app.find("The file can't be reached").is_none());
    fs::remove_dir_all(folder).unwrap();
}

#[gpui_kit::test]
async fn an_expired_transcript_is_said_in_words(cx: &mut TestAppContext) {
    let mut detail = afternoon_page();
    if let Some(transcript) = &mut detail.transcript {
        transcript.expired = true;
    }
    let mut app = App::open(detail, cx).await;
    app.element("Transcript has expired");
    assert!(app.find("Show transcript file").is_none());
}

#[test]
fn a_running_session_goes_on_until_now_and_a_long_one_names_both_days() {
    const DAY: Timestamp = 24 * 60 * MINUTE;
    let mut detail = afternoon_page();
    let period = |detail: &SessionDetail, now| match words::facts(detail, now, &TimeZone::UTC).get(2) {
        Some(words::Fact::Other(period)) => period.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(period(&detail, Some(AFTERNOON)), "Tue 22 Dec 2026, 14:02 to now");
    detail.ended_at = Some(AFTERNOON + DAY);
    assert_eq!(
        period(&detail, None),
        "Tue 22 Dec 2026, 14:02 to Wed 23 Dec 2026, 14:00"
    );
    detail.ended_at = None;
    assert_eq!(period(&detail, None), "Began Tue 22 Dec 2026, 14:02, end not known");
}

#[gpui_kit::test]
async fn models_are_coloured_by_cost_and_keep_their_colour_as_the_session_grows(cx: &mut TestAppContext) {
    let of = |id: &str, model: &str, nanodollars| {
        let mut agent = subagent(id, "Explore", vec![call(id, "Read", AFTERNOON..AFTERNOON + SECOND)]);
        agent.model = Some(model.to_owned());
        agent.usage.cost.nanodollars = Some(nanodollars);
        agent
    };
    let mut app = App::open(session(vec![of("a", "cheap", 1), of("b", "dear", 2)]), cx).await;
    let places = |app: &App, models: [&str; 3]| {
        app.page.read_with(&app.cx, |page, _| {
            let colours = page.shown.as_ref().map(|shown| shown.model_colours.clone());
            models.map(|model| colours.as_ref().and_then(|colour| colour(model)))
        })
    };
    assert_eq!(places(&app, ["dear", "cheap", "new"]), [Some(0), Some(1), None]);

    app.show(session(vec![
        of("a", "cheap", 5),
        of("b", "dear", 2),
        of("c", "new", 9),
    ]));
    assert_eq!(places(&app, ["dear", "cheap", "new"]), [Some(0), Some(1), Some(2)]);
}

#[gpui_kit::test]
async fn a_session_that_begins_to_have_times_and_then_ends_is_followed(cx: &mut TestAppContext) {
    let mut app = App::open(session(vec![thread(ThreadId::Main)]), cx).await;
    app.element("No times are known");

    let mut running = afternoon_page();
    running.ended_at = None;
    app.frame.update(&mut app.cx, |frame, cx| {
        frame.show_session(Arc::new(running), Some(AFTERNOON + MINUTE), TimeZone::UTC, cx);
    });
    app.draw();
    app.element("Timeline");
    app.element("Tue 22 Dec 2026, 14:02 to now");

    app.show(afternoon_page());
    app.element("Tue 22 Dec 2026, 14:02 to 14:57");
}

#[gpui_kit::test]
async fn a_total_that_cant_be_compared_is_not_called_missing(cx: &mut TestAppContext) {
    let mut detail = afternoon_page();
    detail.unattributed_nanodollars = None;
    let mut app = App::open(detail, cx).await;
    app.element("Unattributed cost: Not known. No total to compare with");
}

#[gpui_kit::test]
async fn page_up_and_page_down_scroll_the_page_and_the_top_bar_brings_back_its_top(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.resize(900., 520.);
    app.press("pagedown");
    let below = app.scrolled();
    assert!(below < gpui_kit::px(0.), "{below:?}");
    app.press("pageup");
    assert_eq!(app.scrolled(), gpui_kit::px(0.));

    app.press("pagedown");
    app.tab_to("Back to Overview");
    assert_eq!(app.scrolled(), gpui_kit::px(0.));
}
