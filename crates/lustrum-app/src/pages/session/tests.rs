use std::{cell::RefCell, fs, ops::Range, rc::Rc, time::Duration};

use gpui_kit::{
    AppContext, Context, Entity, InputEvent, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement,
    Pixels, Point, Render, Role, ScrollDelta, ScrollEvent, ScrollHandle, Styled, TestAppContext, VisualTestContext,
    Window, div, point, px, size,
    test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt},
};
use jiff::tz::TimeZone;
use lustrum_model::{
    Cost, Evidence, Finding, FirstOf, Involved, LiveSession, LiveSessionUpdate, LiveState, LiveUpdate, ResultSizes,
    SessionDetail, SessionKey, ThreadDetail, ThreadId, Timestamp, Tokens, Tool, ToolCallDetail, ToolKind, ToolRow,
    ToolTime, ToolTotals, TranscriptLocation, Usage,
};
use lustrum_protocol::{Answer, Request, RequestError};

use super::{SessionPage, subagents, words};
use crate::{
    data::{
        Data,
        stand_in::{NOON, SetClock, StandIn, as_of},
    },
    findings,
    frame::Frame,
    navigation::{Navigation, Opening, Page, Way},
    test_app::App as TestApp,
    timeline::{
        Selection,
        made_up::{
            AFTERNOON, MINUTE, SECOND, afternoon_page, call, compaction, main_thread, many_subagents_page, session,
            subagent, thread,
        },
    },
    ui::{
        ActiveColours, Column, GAP_BEFORE_NUMBER, Link, LinkList, Roving, Row, Table, Tone, scroll_area,
        with_scroll_keys,
    },
};

const MAIN_MODIFIER: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

struct App {
    frame: Entity<Frame>,
    data: Data,
    service: StandIn,
    page: Option<Entity<SessionPage>>,
    cx: VisualTestContext,
    told: i64,
}

impl App {
    async fn open(detail: SessionDetail, cx: &mut TestAppContext) -> Self {
        let mut app = Self::ask_for(detail.summary.session.clone(), cx).await;
        app.answer(detail);
        app
    }

    /// Opens the page of a session, which hasn't been answered yet.
    async fn ask_for(session: SessionKey, cx: &mut TestAppContext) -> Self {
        let mut app = Self::of(TestApp::open(cx).await);
        app.open_another(session);
        app
    }

    fn of(app: TestApp) -> Self {
        let TestApp {
            frame,
            data,
            service,
            cx,
            ..
        } = app;
        Self {
            frame,
            data,
            service,
            page: None,
            cx,
            told: 0,
        }
    }

    fn open_another(&mut self, session: SessionKey) {
        self.data.navigation.update(&mut self.cx, |navigation, cx| {
            navigation.open_session(session, cx);
        });
        self.cx.run_until_parked();
        self.page = self.frame.read_with(&self.cx, |frame, _| frame.session.clone());
        self.draw();
    }

    fn open_at(&mut self, selection: Selection) {
        self.begin_with(Opening::At(selection));
    }

    fn begin_with(&mut self, opening: Opening) {
        let session = self.page().read_with(&self.cx, |page, _| page.session().clone());
        self.data.navigation.update(&mut self.cx, |navigation, cx| {
            navigation.open_session_at(session, opening, cx);
        });
        self.draw();
    }

    fn page(&self) -> Entity<SessionPage> {
        self.page.clone().expect("a session is open")
    }

    fn pass(&mut self, time: Duration) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(time);
        self.draw();
    }

    fn zoom_label(&mut self) -> String {
        self.label("Timeline from")
    }

    fn answer(&mut self, detail: SessionDetail) {
        let answer = Answer::Session(Box::new(detail));
        let mut asked = self.service.take(|request| matches!(request, Request::Session(_)));
        asked.remove(0).answer(answer, as_of(self.told));
        self.draw();
    }

    /// The data changes, so the page asks again and gets this.
    fn show(&mut self, detail: SessionDetail) {
        self.told += 1;
        self.service.tell(as_of(self.told));
        self.cx.run_until_parked();
        self.answer(detail);
    }

    fn run(&mut self, session: &SessionKey) {
        self.run_as(session, Some(LiveState::Busy));
    }

    fn run_as(&mut self, session: &SessionKey, state: Option<LiveState>) {
        let summary = LiveSession {
            session: session.clone(),
            sources: Vec::new(),
            state,
            title: None,
            project: None,
            started_at: None,
            model: None,
            cost: None,
            context_tokens: None,
            active_subagents: 0,
            at_work: FirstOf::default(),
        };
        self.service.tell_live(&LiveUpdate {
            sessions: vec![LiveSessionUpdate {
                summary,
                events: Vec::new(),
                replaces_events: false,
            }],
            ended: Vec::new(),
        });
        self.draw();
    }

    fn end(&mut self, session: &SessionKey) {
        self.service.tell_live(&LiveUpdate {
            sessions: Vec::new(),
            ended: vec![session.clone()],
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

    fn label(&mut self, start: &str) -> String {
        self.element(start).label().unwrap_or_default().to_owned()
    }

    fn names_of(&mut self, role: Role) -> Vec<String> {
        self.cx.update(|window, _| {
            let found = window.find_all_by_role(role);
            found
                .iter()
                .map(|element| element.label().unwrap_or_default().to_owned())
                .collect()
        })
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

    fn selection(&self) -> Option<Selection> {
        let timeline = self.page().read_with(&self.cx, |page, _| page.timeline().cloned());
        timeline.and_then(|timeline| timeline.read_with(&self.cx, |timeline, _| timeline.selection().cloned()))
    }

    fn scrolled(&self) -> Pixels {
        self.page().read_with(&self.cx, |page, _| page.scroll.offset().y)
    }

    fn is_in_sight(&mut self, start: &str) -> bool {
        let element = self.element(start).bounds();
        let seen = self.page().read_with(&self.cx, |page, _| page.scroll.bounds());
        element.top() >= seen.top() && element.bottom() <= seen.bottom()
    }

    fn wheel(&mut self, modifiers: Modifiers, at: Point<Pixels>, down_or_up: f32) {
        self.cx.update(|window, cx| {
            window.pointer_move(at, None, cx);
            let event = ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.), px(down_or_up))),
                modifiers,
                ..ScrollEvent::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        });
        self.draw();
    }

    /// What resting the pointer there shows, as the title and then each label with its value.
    fn hover_at(&mut self, at: Point<Pixels>) -> Vec<String> {
        for position in [point(px(0.), px(0.)), at] {
            self.cx.update(|window, cx| window.pointer_move(position, None, cx));
            self.pass(Duration::from_secs(1));
        }
        let texts = self.cx.update(|window, _| gpui_kit::base::test_support::texts(window));
        let Some((title, rest)) = texts.split_first() else {
            return Vec::new();
        };
        let pairs = rest.chunks(2).map(|pair| match pair {
            [label, value] => format!("{}: {}", label.text(), value.text()),
            alone => format!("{alone:?}"),
        });
        [title.text().to_owned()].into_iter().chain(pairs).collect()
    }

    fn hover(&mut self, start: &str) -> Vec<String> {
        let centre = self.element(start).bounds().center();
        self.hover_at(centre)
    }

    fn resize(&mut self, width: f32, height: f32) {
        self.cx.simulate_resize(size(gpui_kit::px(width), gpui_kit::px(height)));
        self.draw();
    }
}

const NO_SUBAGENT: &str = "This session has no such subagent";
const LOW_CACHE: &str = "Low cache hit rate in 1 message";
const FAILURES: &str = "cargo test failed 3 times in a row";

#[gpui_kit::test]
async fn the_page_has_the_numbers_tables_and_findings_of_the_session(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    for name in [
        "Cost, API-equivalent: $10.72. 66.3% in the main thread",
        "Unattributed cost: $0.29. of $11.01 recorded",
        "Tokens: 28.7M. 96.4% cache hit rate",
        "Active time: 51m 25s. of 55m 10s in all",
        "Subagents: 5. 35m 46s combined",
        "Tool calls: 395. 9 failed",
        "Context size: 107K. 2 compactions",
        "Bash. Calls: 74. Failed: 5. p50: 0.77s. p95: 47.2s. Total time: 11m 41s. Results: 343 KB",
        "code-reviewer. Active: 6m 10s. Cost: $1.25. Share: 11.7%",
        "Combined. Active: 35m 46s. Cost: $3.61. Share: 33.7%",
        "Low cache hit rate in 1 message, over 5 minutes after the one before. Main thread, 14:38. At most $0.68 avoidable",
        "cargo test failed 3 times in a row. Main thread, 14:31 to 14:34",
        "2 compactions. The largest context before one was 168K",
        "1 call of cargo build took over 2 minutes. Main thread, 14:23, 2m 48s",
        "Tue 22 Dec 2026, 14:02 to 14:57",
        "Claude Code 2.1.354",
        "Move the tide tables to the new importer",
    ] {
        app.element(name);
    }
    assert_eq!(app.names_of(Role::Table), ["Tools", "Subagents"]);
    assert!(app.find("No subagents").is_none());
    let buttons = app.names_of(Role::Button);
    assert!(buttons.iter().all(|name| !name.is_empty()), "{buttons:?}");
}

#[gpui_kit::test]
async fn a_finding_leads_to_its_place_and_the_keys_of_the_timeline_work_from_there(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    let whole = app.label("Timeline from");

    app.click(FAILURES);
    assert!(matches!(app.selection(), Some(Selection::Call { .. })));
    assert_ne!(app.label("Timeline from"), whole);
    assert!(app.focused().starts_with(FAILURES));

    app.press(&format!("{MAIN_MODIFIER}-0"));
    assert!(app.label("Timeline from").starts_with("Timeline from 14:02 to 14:57"));
    assert!(app.selection().is_some());

    app.press("escape");
    assert_eq!(app.selection(), None);
    assert!(app.find(FAILURES).is_some());

    app.press("escape");
    assert!(app.find(FAILURES).is_none(), "the second Escape goes back");
}

#[gpui_kit::test]
async fn a_finding_brings_the_timeline_into_view(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.resize(900., 520.);
    app.tab_to(LOW_CACHE);
    assert!(app.scrolled() < gpui_kit::px(0.), "the page follows the focus");
    assert!(app.is_in_sight(LOW_CACHE));

    app.press("enter");
    assert!(matches!(app.selection(), Some(Selection::Message { .. })));
    let timeline = app.element("Timeline").bounds();
    let seen = app.page().read_with(&app.cx, |page, _| page.scroll.bounds());
    assert_eq!(timeline.top(), seen.top());
}

#[gpui_kit::test]
async fn what_is_shown_in_the_timeline_is_brought_into_view_with_its_lane(cx: &mut TestAppContext) {
    let calls = |id: &str| vec![call(id, "Read", AFTERNOON..AFTERNOON + SECOND)];
    let mut threads = vec![main_thread(calls("main"))];
    threads.extend((10..22).map(|number| subagent(&number.to_string(), "Explore", calls("one"))));
    let mut app = App::open(session(threads), cx).await;
    app.resize(900., 520.);
    app.tab_to("Explore. Active");
    app.press("end");
    app.press("enter");

    let timeline = app.page().read_with(&app.cx, |page, _| page.timeline().cloned());
    let lane = timeline.and_then(|timeline| timeline.read_with(&app.cx, |timeline, _| timeline.selected_lane()));
    let lane = lane.expect("a thread is selected");
    let seen = app.page().read_with(&app.cx, |page, _| page.scroll.bounds());
    assert!(
        lane.start >= seen.top() && lane.end <= seen.bottom(),
        "{lane:?} {seen:?}"
    );
}

#[gpui_kit::test]
async fn the_arrows_move_between_findings_and_between_rows(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.tab_to(LOW_CACHE);
    app.press("down");
    assert!(app.focused().starts_with(FAILURES));
    app.press("end");
    assert!(app.focused().starts_with("1 call of cargo build"));
    app.press("up");
    app.press("home");
    assert!(app.focused().starts_with(LOW_CACHE));

    app.press("shift-tab");
    assert!(
        app.focused().starts_with("general-purpose. Active: 13m 50s"),
        "{}",
        app.focused()
    );
    app.press("down");
    app.press("down");
    assert!(app.focused().starts_with("general-purpose. Active: 8m 10s"));
    app.press("enter");
    assert_eq!(
        app.selection(),
        Some(Selection::Thread(ThreadId::Subagent("subagent-2".to_owned())))
    );
    assert_eq!(app.element("general-purpose. Active: 8m 10s").selected(), Some(true));
    assert_eq!(app.element("general-purpose. Active: 13m 50s").selected(), None);
}

#[gpui_kit::test]
async fn a_row_of_a_subagent_selects_its_thread(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.click("code-reviewer. Active");
    assert_eq!(
        app.selection(),
        Some(Selection::Thread(ThreadId::Subagent("subagent-4".to_owned())))
    );
}

#[gpui_kit::test]
async fn many_subagents_are_listed_by_type_until_one_is_opened(cx: &mut TestAppContext) {
    let mut app = App::open(many_subagents_page(), cx).await;
    let table = app.element("Subagents").bounds();
    assert!(table.size.height < gpui_kit::px(200.), "{table:?}");
    let row = "code-reviewer, 6. Active";
    assert_eq!(app.element(row).expanded(), Some(false));

    app.tab_to("general-purpose, 18");
    app.press("down");
    app.press("enter");
    assert_eq!(app.element(row).expanded(), Some(true));
    assert!(app.focused().starts_with(row));
    app.press("down");
    app.press("enter");
    assert!(matches!(
        app.selection(),
        Some(Selection::Thread(ThreadId::Subagent(_)))
    ));

    app.press("up");
    app.press("enter");
    assert_eq!(app.element(row).expanded(), Some(false));
}

#[gpui_kit::test]
async fn a_session_that_grows_keeps_the_scroll_position_the_selection_and_the_focus(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.resize(900., 520.);
    app.tab_to(LOW_CACHE);
    app.press("down");
    app.press("enter");
    app.tab_to(FAILURES);
    let (scrolled, selection) = (app.scrolled(), app.selection());

    let mut grown = afternoon_page();
    grown.summary.tool_calls = 396;
    grown.findings.first.reverse();
    grown.threads[0]
        .tool_calls
        .push(call("later", "Read", AFTERNOON + 58 * MINUTE..AFTERNOON + 59 * MINUTE));
    app.show(grown);

    assert!(app.find("Tool calls: 396").is_some());
    assert_eq!(app.scrolled(), scrolled);
    assert_eq!(app.selection(), selection);
    assert!(app.focused().starts_with(FAILURES));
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
    detail.tools.clear();
    let mut app = App::open(detail, cx).await;
    for name in [
        "Untitled session",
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
        "No subagents",
    ] {
        app.element(name);
    }
    assert!(app.find("Timeline").is_none());
    assert!(app.find("Combined").is_none());
    assert_eq!(app.label("Subagents: 0"), "Subagents: 0");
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
    detail.tools.truncate(1);
    detail.tools[0].tool.name = long.clone();
    detail.transcript = Some(TranscriptLocation {
        source: "wsl".to_owned(),
        path: long.clone(),
        expired: false,
    });
    let mut app = App::open(detail, cx).await;
    app.resize(900., 520.);
    for name in [long.as_str(), "Show transcript file", "Tools", "Subagents"] {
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
    app.page().update(&mut app.cx, |page, _| {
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
    assert_eq!(period(&detail, true), "Tue 22 Dec 2026, 14:02 to now");
    detail.ended_at = Some(AFTERNOON + DAY);
    assert_eq!(
        period(&detail, false),
        "Tue 22 Dec 2026, 14:02 to Wed 23 Dec 2026, 14:00"
    );
    detail.ended_at = None;
    assert_eq!(period(&detail, false), "Began Tue 22 Dec 2026, 14:02, end not known");
}

#[test]
fn every_rule_is_said_in_words() {
    let detail = afternoon_page();
    let said = |evidence, avoidable| {
        let finding = Finding {
            evidence,
            avoidable_nanodollars: avoidable,
            ..detail.findings.first[0].clone()
        };
        let words = findings::words(&finding, &detail, &TimeZone::UTC);
        format!("{}. {}", words.title, words.detail_with_avoidable())
    };
    let bash = || "Bash".to_owned();
    for (evidence, words) in [
        (
            Evidence::RepeatedFailure {
                tool: bash(),
                descriptor: Some(bash()),
                failures: 3,
            },
            "Bash (command not known) failed 3 times. Main thread, 14:38",
        ),
        (
            Evidence::OversizedResult {
                tool: bash(),
                results: 1,
                largest_bytes: 340_000,
                total_bytes: 340_000,
            },
            "Bash returned a result of 340 KB. Main thread, 14:38",
        ),
        (
            Evidence::OversizedResult {
                tool: bash(),
                results: 2,
                largest_bytes: 340_000,
                total_bytes: 500_000,
            },
            "2 large results of Bash, 500 KB in all. Main thread, 14:38, the largest 340 KB",
        ),
        (
            Evidence::RepeatedRead {
                path: "/srv/tides.rs".to_owned(),
                reads: 5,
                result_bytes: 4_200,
            },
            "tides.rs was read 5 times. Main thread, 14:38, 4.2 KB each",
        ),
        (
            Evidence::LowCacheHit {
                messages: 2,
                cache_read_tokens: 0,
                uncached_tokens: 1,
                after_5m_lifetime: 0,
                after_1h_lifetime: 0,
            },
            "Low cache hit rate in 2 messages. Main thread, 14:38. What could have been saved isn't known",
        ),
        (
            Evidence::ContextPressure {
                compactions: 3,
                in_subagents: 1,
                largest_tokens_before: None,
            },
            "3 compactions, 1 in subagents. No context size is known",
        ),
        (
            Evidence::SlowTool {
                tool: bash(),
                descriptor: None,
                calls: 2,
                longest_ms: 182_000,
                total_ms: 310_000,
            },
            "2 calls of Bash took over 2 minutes. Main thread, 14:38, the longest 3m 2s",
        ),
        (
            Evidence::SlowTool {
                tool: "Read".to_owned(),
                descriptor: Some("/srv/tides.rs".to_owned()),
                calls: 1,
                longest_ms: 182_000,
                total_ms: 182_000,
            },
            "1 call of Read (tides.rs) took over 2 minutes. Main thread, 14:38, 3m 2s",
        ),
        (
            Evidence::RepeatedFailure {
                tool: "Read".to_owned(),
                descriptor: Some("Read".to_owned()),
                failures: 3,
            },
            "Read failed 3 times. Main thread, 14:38",
        ),
    ] {
        assert_eq!(said(evidence, None), words);
    }
}

#[test]
fn types_of_subagents_come_by_cost() {
    let detail = many_subagents_page();
    let groups = subagents::groups(&detail);
    let types: Vec<_> = groups.iter().map(|group| group.subagent_type).collect();
    assert_eq!(
        types,
        ["general-purpose", "code-reviewer", "Explore", "test-runner"].map(Some)
    );
    assert_eq!(groups.iter().map(|group| group.agents.len()).sum::<usize>(), 60);
}

#[gpui_kit::test]
async fn no_findings_or_more_than_are_listed_is_said(cx: &mut TestAppContext) {
    let mut detail = afternoon_page();
    detail.findings.total = 7;
    let mut app = App::open(detail, cx).await;
    app.element("3 more aren't listed");

    app.show(afternoon_page());
    assert!(app.find("0 more").is_none());

    let mut none = afternoon_page();
    none.findings = FirstOf {
        total: 0,
        first: Vec::new(),
    };
    app.show(none);
    app.element("Nothing inefficient was found");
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
        app.page().read_with(&app.cx, |page, _| {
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
    app.run(&running.summary.session);
    app.show(running);
    app.element("Timeline");
    app.element("Tue 22 Dec 2026, 14:02 to now");

    app.end(&afternoon_page().summary.session);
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

#[gpui_kit::test]
async fn a_subagent_costs_what_it_spent_itself_and_hover_text_adds_its_subagents(cx: &mut TestAppContext) {
    let of = |id: &str, subagent_type: &str, own: u64, all: u64| {
        let mut agent = subagent(id, subagent_type, vec![call(id, "Read", AFTERNOON..AFTERNOON + SECOND)]);
        agent.usage.cost.nanodollars = Some(own);
        agent.usage_with_subagents.cost.nanodollars = Some(all);
        agent
    };
    let mut detail = session(vec![
        thread(ThreadId::Main),
        of("parent", "general-purpose", 1_000_000_000, 4_000_000_000),
        of("child", "Explore", 3_000_000_000, 3_000_000_000),
    ]);
    detail.summary.usage.cost = Cost {
        nanodollars: Some(5_000_000_000),
        unpriced_tokens: 7,
    };
    let mut app = App::open(detail, cx).await;
    let rows = app.names_of(Role::Row);
    let agents: Vec<_> = rows.iter().filter(|row| row.contains("Cost: $")).collect();
    assert!(
        agents[0].starts_with("Explore. Active: 1.00s. Cost: $3.00"),
        "{agents:?}"
    );
    assert!(
        agents[1].starts_with("general-purpose. Active: 1.00s. Cost: $1.00. Share: 80"),
        "{agents:?}"
    );

    assert_eq!(
        app.hover("general-purpose. Active"),
        [
            "general-purpose",
            "Active: 1.000s",
            "Cost: $1.00, $4.00 with its subagents",
            "Share: 80.0%, with its subagents, of the priced part only",
        ]
    );
    assert_eq!(
        app.hover("Explore. Active"),
        [
            "Explore",
            "Active: 1.000s",
            "Cost: $3.00",
            "Share: 60.0%, of the priced part only",
        ]
    );
    assert_eq!(
        app.hover("Combined. Active"),
        [
            "Combined",
            "Active: 0.000s",
            "Cost: $4.00",
            "Share: 80.0%, of the priced part only",
        ]
    );

    let mut priced = session(vec![
        thread(ThreadId::Main),
        of("parent", "general-purpose", 1_000_000_000, 4_000_000_000),
        of("child", "Explore", 3_000_000_000, 3_000_000_000),
    ]);
    priced.summary.usage.cost.nanodollars = Some(5_000_000_000);
    app.show(priced);
    assert_eq!(
        app.hover("general-purpose. Active"),
        [
            "general-purpose",
            "Active: 1.000s",
            "Cost: $1.00, $4.00 with its subagents",
            "Share: 80.0%, with its subagents",
        ]
    );
    assert_eq!(
        app.hover("Explore. Active"),
        ["Explore", "Active: 1.000s", "Cost: $3.00",]
    );
    assert_eq!(
        app.hover("Combined. Active"),
        ["Combined", "Active: 0.000s", "Cost: $4.00",]
    );
}

#[gpui_kit::test]
async fn tool_rows_mark_times_that_may_include_waiting_and_say_how_many_calls_were_denied(cx: &mut TestAppContext) {
    let mut detail = afternoon_page();
    detail.tools[0].totals.denied = 2;
    if let Some(time) = &mut detail.tools[0].totals.time {
        time.exactly_timed_calls -= 1;
    }
    detail.tools[1].tool = Tool {
        name: "mcp__fruit_bowl__pick".to_owned(),
        kind: ToolKind::Mcp,
        mcp_server: Some("fruit_bowl".to_owned()),
    };
    let mut app = App::open(detail, cx).await;
    let read = app.label("Read. Calls");
    assert!(read.contains("p50: 0.13s*. p95: 0.27s*. Total time: 19.5s*"), "{read}");
    assert!(read.contains("Denied: 2"), "{read}");
    assert!(
        read.ends_with("* May include waiting for permission or for earlier calls"),
        "{read}"
    );
    app.element("pick · fruit_bowl. Calls: 88");
}

#[gpui_kit::test]
async fn a_tool_says_what_was_denied_and_marks_times_only_if_a_call_wasnt_timed_exactly(cx: &mut TestAppContext) {
    let row = |name: &str, mcp_server: Option<&str>, denied, exactly_timed_calls| ToolRow {
        tool: Tool {
            name: name.to_owned(),
            kind: ToolKind::Other,
            mcp_server: mcp_server.map(str::to_owned),
        },
        totals: ToolTotals {
            calls: 3 + denied,
            succeeded: 2,
            failed: 1,
            denied,
            time: Some(ToolTime {
                total_ms: 6_000,
                p50_ms: 2_000,
                p95_ms: 3_000,
                exactly_timed_calls,
                exact_p50_ms: None,
                exact_p95_ms: None,
            }),
            results: Some(ResultSizes {
                total_bytes: 2_000,
                largest_bytes: 1_000,
            }),
        },
    };
    let mut never_ran = row("Glob", None, 0, 0);
    never_ran.totals = ToolTotals {
        calls: 1,
        denied: 1,
        time: None,
        results: None,
        ..ToolTotals::ZERO
    };
    let mut detail = session(vec![thread(ThreadId::Main)]);
    detail.tools = vec![
        row("Read", None, 0, 3),
        row("mcp__fruit_bowl__pick", Some("fruit_bowl"), 2, 2),
        never_ran,
    ];
    let mut app = App::open(detail, cx).await;

    let rows = app.names_of(Role::Row);
    let tools: Vec<_> = rows.iter().filter(|row| row.contains("p50")).collect();
    assert_eq!(
        tools,
        [
            "Read. Calls: 3. Failed: 1. p50: 2.00s. p95: 3.00s. Total time: 6.00s. Results: 2.0 KB",
            "pick · fruit_bowl. Calls: 5. Failed: 1. p50: 2.00s*. p95: 3.00s*. Total time: 6.00s*. Results: 2.0 KB. \
             Denied: 2. * May include waiting for permission or for earlier calls",
            "Glob. Calls: 1. Failed: 0. p50: -. p95: -. Total time: -. Results: -. Denied: 1",
        ]
    );
    assert_eq!(
        app.hover("Read. Calls"),
        [
            "Read",
            "Calls: 3",
            "Failed: 1",
            "p50: 2.000s",
            "p95: 3.000s",
            "Total time: 6.000s",
            "Results: 2,000 B",
        ]
    );
    assert_eq!(
        app.hover("pick · fruit_bowl. Calls"),
        [
            "pick · fruit_bowl",
            "Calls: 5",
            "Failed: 1",
            "Denied: 2",
            "p50: 2.000s",
            "p95: 3.000s",
            "Total time: 6.000s",
            "Results: 2,000 B",
            "Full name: mcp__fruit_bowl__pick",
            "*: May include waiting for permission or for earlier calls",
        ]
    );
    assert_eq!(
        app.hover("Glob. Calls"),
        [
            "Glob",
            "Calls: 1",
            "Failed: 0",
            "Denied: 1",
            "Time: No call ran and finished",
        ]
    );
}

#[gpui_kit::test]
async fn a_type_of_subagents_says_its_share_is_of_the_priced_part_only_if_a_price_is_missing(cx: &mut TestAppContext) {
    let mut app = App::open(many_subagents_page(), cx).await;
    assert_eq!(
        app.hover("code-reviewer, 6. Active"),
        [
            "code-reviewer, 6",
            "Agents: 6",
            "Active: 49m 9.562s combined",
            "Cost: $5.58",
        ]
    );

    let mut detail = many_subagents_page();
    detail.summary.usage.cost.unpriced_tokens = 7;
    let reviewers = detail.threads.iter_mut();
    let mut reviewers = reviewers.filter(|thread| thread.subagent_type.as_deref() == Some("code-reviewer"));
    if let Some(agent) = reviewers.next() {
        agent.usage.cost.unpriced_tokens = 7;
    }
    app.show(detail);
    assert_eq!(
        app.hover("code-reviewer, 6. Active"),
        [
            "code-reviewer, 6",
            "Agents: 6",
            "Active: 49m 9.562s combined",
            "Cost: ≥ $5.58, without 7 tokens that have no price",
            "Share: 15.6%, of the priced part only",
        ]
    );
    assert_eq!(
        app.hover("Explore, 26. Active"),
        [
            "Explore, 26",
            "Agents: 26",
            "Active: 3h 38m 16.088s combined",
            "Cost: $0.52",
            "Share: 1.5%, of the priced part only",
        ]
    );
}

#[gpui_kit::test]
async fn a_type_has_the_colour_of_its_model_only_if_all_its_agents_used_the_same(cx: &mut TestAppContext) {
    let mut detail = many_subagents_page();
    let reviewers = detail.threads.iter_mut();
    let mut reviewers = reviewers.filter(|thread| thread.subagent_type.as_deref() == Some("code-reviewer"));
    if let Some(agent) = reviewers.next() {
        agent.model = Some("claude-haiku-5-5".to_owned());
    }
    let mut app = App::open(detail, cx).await;
    let square = |app: &mut App, row: &str| {
        let row = app.element(row).bounds();
        app.cx.update(|window, cx| {
            let scale = window.scale_factor();
            let within = row.scale(scale);
            let size = px(9.).scale(scale);
            let squares: Vec<_> = window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds.size.width == size && quad.bounds.size.height == size)
                .filter(|quad| within.contains(&quad.bounds.center()))
                .map(|quad| quad.background)
                .collect();
            let mut squares = squares;
            squares.dedup();
            assert_eq!(squares.len(), 1, "{squares:?}");
            (squares[0], squares[0] == cx.colours().slate.into())
        })
    };

    let (sonnet, is_slate) = square(&mut app, "general-purpose, 18. Active");
    assert!(!is_slate);
    let (haiku, is_slate) = square(&mut app, "Explore, 26. Active");
    assert!(!is_slate);
    assert_ne!(sonnet, haiku);
    assert!(square(&mut app, "code-reviewer, 6. Active").1);
}

#[gpui_kit::test]
async fn a_session_that_cost_nothing_has_no_shares(cx: &mut TestAppContext) {
    let mut detail = session(vec![
        thread(ThreadId::Main),
        subagent("one", "Explore", vec![call("a", "Read", AFTERNOON..AFTERNOON + SECOND)]),
    ]);
    detail.threads[0].usage.cost.nanodollars = Some(0);
    detail.threads[1].usage.cost.nanodollars = Some(0);
    detail.summary.usage.cost.nanodollars = Some(0);
    let mut app = App::open(detail, cx).await;

    assert_eq!(
        app.label("Cost, API-equivalent"),
        "Cost, API-equivalent: $0.00. Exactly $0.00"
    );
    assert_eq!(
        app.label("Combined. Active"),
        "Combined. Active: 0s. Cost: $0.00. Share: -"
    );
}

#[test]
fn the_numbers_at_the_top_add_only_what_there_is() {
    let mut detail = session(vec![
        ThreadDetail {
            compactions: vec![compaction("first", AFTERNOON, 100, 10)],
            ..thread(ThreadId::Main)
        },
        subagent("one", "Explore", Vec::new()),
    ]);
    detail.unattributed_nanodollars = Some(0);
    let said = |detail: &SessionDetail| {
        let [_, unattributed, .., tool_calls, context] = words::headlines(detail);
        [
            unattributed.value,
            unattributed.exact,
            tool_calls.second,
            context.second,
        ]
    };
    assert_eq!(said(&detail), ["$0.00", "$0.00", "0 failed", "1 compaction"]);

    detail.tools[0].totals.denied = 2;
    detail.threads[1].compactions = vec![
        compaction("second", AFTERNOON, 100, 10),
        compaction("third", AFTERNOON, 100, 10),
    ];
    assert_eq!(
        said(&detail)[2..],
        ["0 failed, 2 denied", "3 compactions, 2 in subagents"]
    );
}

#[gpui_kit::test]
async fn a_cost_of_which_only_a_part_is_known_keeps_clear_of_the_column_before_it(cx: &mut TestAppContext) {
    let mut agent = subagent(
        "one",
        "general-purpose",
        vec![call("a", "Read", AFTERNOON..AFTERNOON + SECOND)],
    );
    agent.active_ms = 5_999_000;
    agent.usage.cost = Cost {
        nanodollars: Some(1_035_000_000_000),
        unpriced_tokens: 1,
    };
    let mut app = App::open(session(vec![thread(ThreadId::Main), agent]), cx).await;
    app.element("general-purpose. Active: 1h 39m. Cost: ≥ $1,035");
    let (texts, cells) = app.cx.update(|window, _| {
        let elements = window.elements();
        let of_row = |last: &str| -> Vec<_> {
            elements
                .iter()
                .filter(|element| {
                    let path = format!("{:?}", element.path());
                    path.contains("subagent Subagent") && format!("{:?}", element.path().last()).contains(last)
                })
                .map(ElementSnapshot::bounds)
                .collect()
        };
        (of_row("\"text\""), of_row("\"cell\""))
    });
    assert_eq!((texts.len(), cells.len()), (3, 4));
    for (text, cell) in texts.iter().zip(&cells[1..]) {
        assert!(text.left() >= cell.left() + GAP_BEFORE_NUMBER, "{text:?} {cell:?}");
    }
}

#[gpui_kit::test]
async fn the_arrows_in_the_lanes_keep_the_selected_lane_in_view(cx: &mut TestAppContext) {
    let calls = |id: &str| vec![call(id, "Read", AFTERNOON..AFTERNOON + SECOND)];
    let mut threads = vec![main_thread(calls("main"))];
    threads.extend((10..20).map(|number| subagent(&number.to_string(), "Explore", calls(&number.to_string()))));
    let mut app = App::open(session(threads), cx).await;
    app.resize(900., 520.);
    app.tab_to("Timeline from");
    for _ in 0..11 {
        app.press("down");
    }
    let timeline = app.page().read_with(&app.cx, |page, _| page.timeline().cloned());
    let lane = timeline.and_then(|timeline| timeline.read_with(&app.cx, |timeline, _| timeline.selected_lane()));
    let lane = lane.expect("something is selected");
    let seen = app.page().read_with(&app.cx, |page, _| page.scroll.bounds());
    assert!(
        lane.start >= seen.top() && lane.end <= seen.bottom(),
        "{lane:?} {seen:?}"
    );
}

#[gpui_kit::test]
async fn the_focus_goes_to_the_row_that_takes_the_place_of_a_focused_one(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.tab_to(LOW_CACHE);
    app.press("down");
    let mut without = afternoon_page();
    without.findings.first.remove(1);
    without.findings.total -= 1;
    app.show(without);
    assert!(app.focused().starts_with("2 compactions"), "{}", app.focused());
}

#[gpui_kit::test]
async fn a_finding_about_the_longest_call_leads_to_that_one(cx: &mut TestAppContext) {
    let mut detail = session(vec![main_thread(vec![
        call("short", "Bash", AFTERNOON..AFTERNOON + 3 * MINUTE),
        call("long", "Bash", AFTERNOON + 4 * MINUTE..AFTERNOON + 14 * MINUTE),
    ])]);
    let involved = |id: &str, occurred_at| Involved {
        thread: ThreadId::Main,
        id: id.to_owned(),
        occurred_at,
    };
    let slow = Finding {
        evidence: Evidence::SlowTool {
            tool: "Bash".to_owned(),
            descriptor: None,
            calls: 2,
            longest_ms: 600_000,
            total_ms: 780_000,
        },
        involved: vec![involved("short", AFTERNOON), involved("long", AFTERNOON + 4 * MINUTE)],
        ..afternoon_page().findings.first[0].clone()
    };
    detail.findings = FirstOf {
        total: 1,
        first: vec![slow],
    };
    let mut app = App::open(detail, cx).await;
    app.click("2 calls of");
    assert!(matches!(app.selection(), Some(Selection::Call { id, .. }) if id == "long"));
}

#[gpui_kit::test]
async fn a_finding_about_the_largest_result_leads_to_that_one(cx: &mut TestAppContext) {
    let of = |id: &str, at, result_bytes| ToolCallDetail {
        result_bytes: Some(result_bytes),
        ..call(id, "Read", at..at + SECOND)
    };
    let mut detail = session(vec![main_thread(vec![
        of("small", AFTERNOON, 200_000),
        of("large", AFTERNOON + MINUTE, 900_000),
    ])]);
    let involved = |id: &str, occurred_at| Involved {
        thread: ThreadId::Main,
        id: id.to_owned(),
        occurred_at,
    };
    let oversized = Finding {
        evidence: Evidence::OversizedResult {
            tool: "Read".to_owned(),
            results: 2,
            largest_bytes: 900_000,
            total_bytes: 1_100_000,
        },
        involved: vec![involved("small", AFTERNOON), involved("large", AFTERNOON + MINUTE)],
        ..afternoon_page().findings.first[0].clone()
    };
    detail.findings = FirstOf {
        total: 1,
        first: vec![oversized],
    };
    let mut app = App::open(detail, cx).await;
    app.click("2 large results");
    assert!(matches!(app.selection(), Some(Selection::Call { id, .. }) if id == "large"));
}

#[test]
fn a_finding_has_its_day_only_in_a_session_of_several() {
    const DAY: Timestamp = 24 * 60 * MINUTE;
    let mut detail = afternoon_page();
    let first = detail.findings.first[0].clone();
    let at = first.first_at;
    let said = |detail: &SessionDetail, last_at| {
        let finding = Finding {
            last_at,
            ..first.clone()
        };
        findings::words(&finding, detail, &TimeZone::UTC).detail_with_avoidable()
    };
    assert!(said(&detail, at).starts_with("Main thread, 14:38. "));

    detail.ended_at = Some(at + DAY);
    assert!(said(&detail, at).starts_with("Main thread, 22 Dec, 14:38. "));

    detail.ended_at = None;
    assert!(said(&detail, at).starts_with("Main thread, 14:38. "));
    assert!(said(&detail, at + DAY).starts_with("Main thread, 22 Dec, 14:38 to 23 Dec, 14:38. "));
}

#[test]
fn findings_about_files_name_the_tool_and_the_file_and_keep_the_path_for_hover() {
    let detail = afternoon_page();
    for path in ["/srv/site/index.md", r"C:\site\index.md"] {
        let finding = Finding {
            evidence: Evidence::RepeatedFailure {
                tool: "Edit".to_owned(),
                descriptor: Some(path.to_owned()),
                failures: 4,
            },
            ..detail.findings.first[0].clone()
        };
        let words = findings::words(&finding, &detail, &TimeZone::UTC);
        assert_eq!(words.title, "Edit of index.md failed 4 times in a row");
        assert_eq!(words.path.as_deref(), Some(path));
    }
}

#[gpui_kit::test]
async fn a_closed_type_is_marked_while_one_of_its_agents_is_selected(cx: &mut TestAppContext) {
    let mut app = App::open(many_subagents_page(), cx).await;
    let row = "code-reviewer, 6. Active";
    app.click(row);
    app.tab_to(row);
    app.press("down");
    app.press("enter");
    assert_eq!(app.element(row).selected(), None);
    assert_eq!(app.element("Explore, 26. Active").selected(), None);
    app.click(row);
    assert_eq!(app.element(row).selected(), Some(true));
}

const BACK: &str = "Back to Overview";
const GONE: &str = "There is no such session. Lustrum doesn't have it, or not any more.";

#[gpui_kit::test]
async fn the_way_back_works_before_anything_has_loaded(cx: &mut TestAppContext) {
    let mut app = App::ask_for(afternoon_page().summary.session, cx).await;
    app.pass(Duration::from_secs(1));
    assert!(app.find("Timeline").is_none());

    app.click(BACK);
    assert!(
        app.page()
            .read_with(&app.cx, |page, cx| page.data.navigation.read(cx).session().is_none())
    );
}

#[gpui_kit::test]
async fn a_session_that_isnt_there_is_said_with_the_way_back(cx: &mut TestAppContext) {
    let mut app = App::ask_for(afternoon_page().summary.session, cx).await;
    app.service.next().refuse(RequestError::UnknownSession);
    app.draw();
    app.element(GONE);
    app.element(BACK);
}

#[gpui_kit::test]
async fn an_older_value_stays_with_the_trouble_above_it(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.service.tell(as_of(1));
    app.cx.run_until_parked();
    app.service.next().refuse(RequestError::UnknownSession);
    app.draw();
    app.element("Try again");
    app.element("Tool calls: 395");
}

#[gpui_kit::test]
async fn a_lost_connection_keeps_what_is_shown_and_catches_up(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.service.go_away();
    app.pass(Duration::from_secs(10));
    app.element("Tool calls: 395");

    app.service.tell(as_of(1));
    app.told = 1;
    app.service.come_back();
    app.pass(Duration::from_mins(1));
    let mut newer = afternoon_page();
    newer.summary.tool_calls = 396;
    app.answer(newer);
    app.element("Tool calls: 396");
}

#[gpui_kit::test]
async fn a_running_session_is_followed_only_while_it_can_be_seen(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    assert_eq!(app.service.followers_of_live(), 1);

    let shown = app.data.shown.clone();
    shown.update(&mut app.cx, |shown, cx| shown.set_window_visible(false, cx));
    app.service.tell(as_of(5));
    app.draw();
    assert_eq!(app.service.followers_of_live(), 0);
    assert!(app.service.is_asked_nothing());

    shown.update(&mut app.cx, |shown, cx| shown.set_window_visible(true, cx));
    app.draw();
    assert_eq!(app.service.followers_of_live(), 1);
    app.answer(afternoon_page());

    app.click(BACK);
    app.click("Sessions");
    assert_eq!(app.service.followers_of_live(), 0);
}

#[gpui_kit::test]
async fn a_late_answer_to_the_session_before_changes_nothing(cx: &mut TestAppContext) {
    let first = afternoon_page();
    let mut second = many_subagents_page();
    second.summary.session.id = "another".to_owned();
    let mut app = App::ask_for(first.summary.session.clone(), cx).await;
    let late = app.service.next();

    app.open_another(second.summary.session.clone());
    app.answer(second);
    assert!(!late.is_awaited());
    late.answer(Answer::Session(Box::new(first)), as_of(9));
    app.draw();
    app.element("Move the handbook to the new page format");
    assert!(app.find("Move the tide tables").is_none());
}

#[gpui_kit::test]
async fn a_session_that_grows_keeps_the_zoom_and_the_open_groups(cx: &mut TestAppContext) {
    let mut app = App::open(many_subagents_page(), cx).await;
    let row = "general-purpose, 18. Active";
    app.click(row);
    app.tab_to("Timeline from");
    app.press("=");
    let zoomed = app.zoom_label();

    let mut grown = many_subagents_page();
    grown.summary.tool_calls += 1;
    app.show(grown);

    assert_eq!(app.zoom_label(), zoomed);
    assert_eq!(app.element(row).expanded(), Some(true));
}

#[gpui_kit::test]
async fn another_time_zone_reaches_the_page_and_its_timeline(cx: &mut TestAppContext) {
    let clock = SetClock::at(NOON);
    let mut app = App::of(TestApp::open_at(&clock, cx).await);
    app.open_another(afternoon_page().summary.session);
    app.answer(afternoon_page());
    assert!(app.zoom_label().starts_with("Timeline from 14:02"));

    clock.set("2026-12-29T13:00:00+01:00[Europe/Paris]");
    app.pass(Duration::from_mins(2));

    assert!(
        app.zoom_label().starts_with("Timeline from 15:02"),
        "{}",
        app.zoom_label()
    );
    app.element("Tue 22 Dec 2026, 15:02 to 15:57");
}

#[gpui_kit::test]
async fn escape_closes_a_pop_up_then_lets_go_and_then_goes_back(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.click(FAILURES);
    app.click("Status: Up to date");
    let is_open = |app: &mut App| {
        app.names_of(Role::Group)
            .iter()
            .any(|name| name.starts_with("default: "))
    };
    assert!(is_open(&mut app));

    app.press("escape");
    assert!(!is_open(&mut app));
    assert!(app.selection().is_some());

    app.press("escape");
    assert_eq!(app.selection(), None);
    assert!(app.find(FAILURES).is_some());

    app.press("escape");
    assert!(app.find(FAILURES).is_none());
}

fn is_searching(app: &mut App) -> bool {
    !app.names_of(Role::Dialog).is_empty()
}

#[gpui_kit::test]
async fn the_search_opens_from_a_session_by_its_keys(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;

    app.press(if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" });

    assert!(is_searching(&mut app));
}

#[gpui_kit::test]
async fn the_title_bar_opens_and_closes_the_search_over_a_session(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;

    app.click("Go to anything");
    assert!(is_searching(&mut app));

    app.click("Go to anything");
    assert!(!is_searching(&mut app));
}

#[gpui_kit::test]
async fn escape_closes_the_search_before_it_lets_go_of_anything(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.click(FAILURES);
    app.click("Go to anything");

    app.press("escape");

    assert!(!is_searching(&mut app));
    assert!(app.selection().is_some());
    assert!(app.find(FAILURES).is_some());
}

#[gpui_kit::test]
async fn a_detached_checkout_is_named_so_on_its_session(cx: &mut TestAppContext) {
    let mut session = afternoon_page();
    session.summary.branches = vec!["HEAD".to_owned()];

    let mut app = App::open(session, cx).await;

    assert!(app.find("Branch: detached").is_some());
    assert!(app.find("Branch: HEAD").is_none());
}

#[gpui_kit::test]
async fn two_findings_about_the_same_first_call_are_both_listed(cx: &mut TestAppContext) {
    let mut detail = afternoon_page();
    let slow = |descriptor: &str| Finding {
        evidence: Evidence::SlowTool {
            tool: "Bash".to_owned(),
            descriptor: Some(descriptor.to_owned()),
            calls: 3,
            longest_ms: 160_000,
            total_ms: 400_000,
        },
        ..detail.findings.first[1].clone()
    };
    detail.findings.first = ["cargo test", "cargo build"].map(slow).to_vec();
    detail.findings.total = 2;
    let mut app = App::open(detail, cx).await;
    app.element("3 calls of cargo test took over 2 minutes");
    app.element("3 calls of cargo build took over 2 minutes");
}

#[gpui_kit::test]
async fn the_wheel_over_the_timeline_of_the_page_zooms_pans_and_scrolls(cx: &mut TestAppContext) {
    let mut app = App::open(many_subagents_page(), cx).await;
    app.resize(900., 800.);
    app.click("One lane each");
    let lanes = app.element("Timeline from").bounds();
    let at = point(lanes.center().x, lanes.top() + px(100.));
    let whole = app.zoom_label();
    let first_lane = |app: &mut App| app.element("Explore. Started: 09:18:51.").bounds().top();

    let secondary = app.cx.update(|_, cx| Modifiers::secondary_key(cx));
    app.wheel(secondary, at, 300.);
    let zoomed = app.zoom_label();
    assert_ne!(zoomed, whole);
    assert_eq!(app.scrolled(), px(0.));

    app.wheel(Modifiers::shift(), at, -200.);
    assert_ne!(app.zoom_label(), zoomed);
    assert_eq!(app.scrolled(), px(0.));

    let top = first_lane(&mut app);
    app.wheel(Modifiers::default(), at, -100.);
    assert_eq!((first_lane(&mut app), app.scrolled()), (top - px(100.), px(0.)));
    app.wheel(Modifiers::default(), at, -9000.);
    assert_eq!(app.scrolled(), px(0.));
    app.wheel(Modifiers::default(), at, -30.);
    assert_eq!(app.scrolled(), px(-30.));

    app.wheel(Modifiers::default(), at, 9000.);
    assert_eq!(app.scrolled(), px(-30.));
    app.wheel(Modifiers::default(), at, 9000.);
    assert_eq!(app.scrolled(), px(0.));
}

#[gpui_kit::test]
async fn tab_brings_the_lanes_into_view_from_the_buttons_above_them(cx: &mut TestAppContext) {
    let mut app = App::open(many_subagents_page(), cx).await;
    app.click("One lane each");
    app.resize(900., 520.);
    app.tab_to("Show the whole session");
    app.tab_to("Timeline from");

    let lanes = app.element("Timeline from").bounds();
    let seen = app.page().read_with(&app.cx, |page, _| page.scroll.bounds());
    assert!(
        lanes.top() >= seen.top() && lanes.bottom() <= seen.bottom(),
        "{lanes:?} {seen:?}"
    );

    app.press("shift-tab");
    assert!(app.is_in_sight("Show the whole session"), "{}", app.focused());
}

/// The made-up afternoon, on the page and running, with a clock that the test sets.
async fn running_at_three(cx: &mut TestAppContext) -> (App, SetClock) {
    let clock = SetClock::at("2026-12-22T15:00:00+00:00[UTC]");
    let mut app = App::of(TestApp::open_at(&clock, cx).await);
    let session = afternoon_page().summary.session;
    app.open_another(session.clone());
    app.answer(afternoon_page());
    app.run(&session);
    (app, clock)
}

fn is_ticking(app: &App) -> bool {
    app.page().read_with(&app.cx, |page, _| page.tick.is_some())
}

#[gpui_kit::test]
async fn a_running_session_moves_on_without_news(cx: &mut TestAppContext) {
    let (mut app, clock) = running_at_three(cx).await;
    assert!(
        app.zoom_label().starts_with("Timeline from 14:02 to 15:00"),
        "{}",
        app.zoom_label()
    );

    clock.set("2026-12-22T15:10:00+00:00[UTC]");
    app.pass(super::TICK);

    assert!(
        app.zoom_label().starts_with("Timeline from 14:02 to 15:10"),
        "{}",
        app.zoom_label()
    );
}

#[gpui_kit::test]
async fn an_earlier_part_of_a_running_session_stays_in_view(cx: &mut TestAppContext) {
    let (mut app, clock) = running_at_three(cx).await;
    app.click("Zoom in");
    app.click("Zoom in");
    let shown = app.zoom_label();

    clock.set("2026-12-22T15:10:00+00:00[UTC]");
    app.pass(super::TICK);

    assert_eq!(app.zoom_label(), shown);
}

#[gpui_kit::test]
async fn so_far_goes_on_while_only_an_earlier_part_is_shown(cx: &mut TestAppContext) {
    let (mut app, clock) = running_at_three(cx).await;
    let mut session = afternoon_page();
    let mut open = call("open", "Bash", AFTERNOON + 2 * MINUTE..AFTERNOON + 2 * MINUTE);
    open.ended_at = None;
    open.outcome = None;
    session.threads[0].tool_calls.push(open);
    session.threads[0].tool_calls.sort_by_key(|call| call.started_at);
    app.show(session);
    let timeline = app
        .page()
        .read_with(&app.cx, |page, _| page.timeline().unwrap().clone());
    let selection = Selection::Call {
        thread: ThreadId::Main,
        id: "open".to_owned(),
        started_at: AFTERNOON + 2 * MINUTE,
    };
    timeline.update(&mut app.cx, |timeline, cx| timeline.show(selection, cx));
    app.click("Zoom in");
    app.click("Zoom in");
    let before = app.zoom_label();
    assert!(before.contains("so far"), "{before}");

    clock.set("2026-12-22T15:10:00+00:00[UTC]");
    app.pass(super::TICK);

    let after = app.zoom_label();
    assert_ne!(after, before);
    assert_eq!(after.split(". Selected").next(), before.split(". Selected").next());
}

#[gpui_kit::test]
async fn a_view_at_the_live_end_moves_along_unless_it_is_held(cx: &mut TestAppContext) {
    let (mut app, clock) = running_at_three(cx).await;
    app.click("Zoom in");
    app.click("Zoom in");
    app.tab_to("Timeline from");
    for _ in 0..20 {
        app.press("shift-right");
    }
    let before = app.zoom_label();
    assert!(before.ends_with("to 15:00"), "{before}");

    let lanes = app.element("Timeline from").bounds().center();
    app.cx
        .simulate_mouse_down(lanes, MouseButton::Left, Modifiers::default());
    clock.set("2026-12-22T15:05:00+00:00[UTC]");
    app.pass(super::TICK);
    assert_eq!(app.zoom_label(), before);

    app.cx.simulate_mouse_up(lanes, MouseButton::Left, Modifiers::default());
    app.tab_to("Timeline from");
    for _ in 0..20 {
        app.press("shift-right");
    }
    let before = app.zoom_label();
    clock.set("2026-12-22T15:15:00+00:00[UTC]");
    app.pass(super::TICK);

    let after = app.zoom_label();
    assert!(after.ends_with("to 15:15"), "{after}");
    assert_ne!(after.split(" to ").next(), before.split(" to ").next());
}

#[gpui_kit::test]
async fn a_session_that_is_left_open_is_not_drawn_on(cx: &mut TestAppContext) {
    let (mut app, clock) = running_at_three(cx).await;
    let session = afternoon_page().summary.session;
    clock.set("2026-12-23T08:00:00+00:00[UTC]");
    for state in [Some(LiveState::Idle), None] {
        app.run_as(&session, state);

        assert!(
            app.zoom_label().starts_with("Timeline from 14:02 to 14:57"),
            "{}",
            app.zoom_label()
        );
        app.element("Tue 22 Dec 2026, 14:02 to now");
        assert!(!is_ticking(&app));
    }

    for state in [LiveState::Waiting, LiveState::Background] {
        app.run_as(&session, Some(state));
        assert!(is_ticking(&app));
        assert!(app.zoom_label().contains("23 Dec 08:00"), "{}", app.zoom_label());
    }
}

#[gpui_kit::test]
async fn a_lost_connection_leaves_a_running_session_as_it_was(cx: &mut TestAppContext) {
    let (mut app, clock) = running_at_three(cx).await;
    let before = app.zoom_label();

    app.service.go_away();
    app.draw();
    clock.set("2026-12-22T15:10:00+00:00[UTC]");
    app.pass(super::TICK);

    assert_eq!(app.zoom_label(), before);
    app.element("Tue 22 Dec 2026, 14:02 to now");
    assert!(!is_ticking(&app));
}

#[gpui_kit::test]
async fn nothing_ticks_for_a_session_that_has_ended_or_cannot_be_seen(cx: &mut TestAppContext) {
    let (mut app, clock) = running_at_three(cx).await;
    let shown = app.data.shown.clone();
    assert!(is_ticking(&app));

    shown.update(&mut app.cx, |shown, cx| shown.set_window_visible(false, cx));
    app.draw();
    assert!(!is_ticking(&app));

    clock.set("2026-12-22T15:10:00+00:00[UTC]");
    shown.update(&mut app.cx, |shown, cx| shown.set_window_visible(true, cx));
    app.draw();
    assert!(is_ticking(&app));
    assert!(
        app.zoom_label().starts_with("Timeline from 14:02 to 15:10"),
        "{}",
        app.zoom_label()
    );

    app.end(&afternoon_page().summary.session);
    assert!(!is_ticking(&app));
}

#[gpui_kit::test]
async fn the_headline_numbers_take_a_second_row_on_a_narrow_page(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    let top = |app: &mut App, name| app.element(name).bounds().top();
    app.resize(1360., 960.);
    assert_eq!(top(&mut app, "Cost, API-equivalent: "), top(&mut app, "Context size: "));

    app.resize(1100., 960.);
    assert!(top(&mut app, "Context size: ") > top(&mut app, "Cost, API-equivalent: "));
}

#[gpui_kit::test]
async fn titles_names_and_branches_are_on_one_line(cx: &mut TestAppContext) {
    let mut session = afternoon_page();
    session.summary.title = Some("Move the\ntide tables".to_owned());
    session.summary.branches = vec!["feat/tide\nimporter".to_owned()];
    session.summary.project.as_mut().unwrap().display_name = "tide\nwater".to_owned();
    session.tools[0].tool.name = "Re\nad".to_owned();
    let mut app = App::open(session, cx).await;

    app.element("Move the tide tables");
    app.element("Branch: feat/tide importer");
    app.element("Project: tide water");
    assert!(app.names_of(Role::Row).iter().any(|name| name.starts_with("Re ad")));
}

#[gpui_kit::test]
async fn a_finding_is_followed_only_when_it_is_chosen(cx: &mut TestAppContext) {
    let searches = || super::tables::SEARCHES.with(std::cell::Cell::get);
    let mut app = App::open(afternoon_page(), cx).await;
    app.draw();
    assert_eq!(searches(), 0);

    app.click(FAILURES);

    assert_eq!(searches(), 1);
    assert!(app.selection().is_some());
}

#[gpui_kit::test]
async fn page_down_scrolls_the_page_from_the_navigation(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.resize(900., 520.);
    app.tab_to("Overview");
    let top = |app: &App| app.page().read_with(&app.cx, |page, _| page.scroll.offset().y);
    let before = top(&app);

    app.press("pagedown");

    assert!(top(&app) < before);
}

/// Leads into sessions from a table and from links below it, in the way that every page has to.
struct WaysIn {
    navigation: Entity<Navigation>,
    openings: Vec<(&'static str, Opening)>,
    scroll: ScrollHandle,
    row_stops: Entity<Roving>,
    link_stops: Entity<Roving>,
}

impl WaysIn {
    fn open(&self, opening: &Opening) -> impl Fn(&mut gpui_kit::App) + use<> {
        let (navigation, opening) = (self.navigation.clone(), opening.clone());
        move |cx| {
            let session = afternoon_page().summary.session;
            navigation.update(cx, |navigation, cx| {
                navigation.open_session_at(session, opening.clone(), cx);
            });
        }
    }
}

impl Render for WaysIn {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = self.openings.iter().map(|(name, opening)| {
            let open = self.open(opening);
            Row::new(*name, [(format!("Row of {name}"), Tone::Plain)]).on_click(move |_, _, cx| open(cx))
        });
        let links = self.openings.iter().map(|(name, opening)| {
            let open = self.open(opening);
            Link::new(*name, format!("Link to {name}"), "", "", move |_, _, cx| open(cx))
        });
        let rows = Table::new("rows", "Rows", [Column::text("Name")], &self.scroll)
            .rows(rows)
            .stops(&self.row_stops);
        let links = LinkList::new("links", "Links", links, &self.scroll).stops(&self.link_stops);
        // Not everything fits, so that there is something to scroll.
        let above = div().flex_none().h(px(700.));
        let page = div()
            .id("ways-in")
            .flex()
            .flex_col()
            .child(above)
            .child(rows)
            .child(links);
        with_scroll_keys(&self.scroll, div().size_full()).child(scroll_area(&self.scroll, page))
    }
}

fn is_lane_in_sight(app: &App) -> bool {
    app.page().read_with(&app.cx, |page, cx| {
        let lane = page.timeline().and_then(|timeline| timeline.read(cx).selected_lane());
        let seen = page.scroll.bounds();
        lane.is_some_and(|lane| lane.start >= seen.top() && lane.end <= seen.bottom())
    })
}

#[gpui_kit::test]
async fn a_session_opens_at_what_led_to_it_and_leads_back_to_the_same_row(cx: &mut TestAppContext) {
    let detail = afternoon_page();
    let main = &detail.threads[0];
    let (call, compaction) = (&main.tool_calls[7], &main.compactions[1]);
    let at_call = Selection::Call {
        thread: ThreadId::Main,
        id: call.id.clone(),
        started_at: call.started_at,
    };
    let at_message = Selection::Message {
        thread: detail.threads[2].thread.clone(),
        id: "a-message".to_owned(),
        occurred_at: detail.threads[2].tool_calls[0].started_at,
    };
    let at_compaction = Selection::Compaction {
        thread: ThreadId::Main,
        id: compaction.id.clone(),
        occurred_at: compaction.occurred_at,
    };
    let at_thread = Selection::Thread(detail.threads[4].thread.clone());
    let finding = detail.findings.first[1].clone();
    let of_finding = Selection::involved(finding.evidence.rule(), &finding.involved[0]);
    let ways = [
        ("a call", Opening::At(at_call.clone()), at_call),
        ("a message", Opening::At(at_message.clone()), at_message),
        ("a compaction", Opening::At(at_compaction.clone()), at_compaction),
        ("a thread", Opening::At(at_thread.clone()), at_thread),
        ("a finding", Opening::Finding(finding), of_finding),
    ];

    let mut app = TestApp::open(cx).await;
    let (navigation, scroll) = (app.navigation(), ScrollHandle::new());
    app.show_as_overview(|cx| WaysIn {
        navigation,
        openings: ways.iter().map(|(name, opening, _)| (*name, opening.clone())).collect(),
        scroll: scroll.clone(),
        row_stops: cx.new(|_| Roving::default()),
        link_stops: cx.new(|_| Roving::default()),
    });
    let mut app = App::of(app);
    app.resize(900., 520.);

    for kind in ["Row of", "Link to"] {
        for (name, _, selection) in &ways {
            let name = format!("{kind} {name}");
            app.tab_to(&format!("{kind} "));
            app.press("home");
            while !app.focused().starts_with(&name) {
                app.press("down");
            }
            let scrolled = scroll.offset();
            assert!(scrolled.y < px(0.));

            app.press("enter");
            app.page = app.frame.read_with(&app.cx, |frame, _| frame.session.clone());
            app.answer(afternoon_page());
            assert_eq!(app.selection().as_ref(), Some(selection), "{name}");
            assert!(is_lane_in_sight(&app), "{name}");

            app.press("escape");
            app.press("escape");
            assert!(app.focused().starts_with(&name), "{} is not {name}", app.focused());
            assert_eq!(scroll.offset(), scrolled, "{name}");
        }
    }
}

#[gpui_kit::test]
async fn a_session_that_is_open_already_goes_to_another_place(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.click(FAILURES);
    let thread = afternoon_page().threads[3].thread.clone();
    let page = app.page();

    app.open_at(Selection::Thread(thread.clone()));

    assert_eq!(app.selection(), Some(Selection::Thread(thread)));
    assert_eq!(
        app.frame.read_with(&app.cx, |frame, _| frame.session.clone()),
        Some(page)
    );
}

#[gpui_kit::test]
async fn a_thread_that_the_session_does_not_have_is_said_until_something_is_selected(cx: &mut TestAppContext) {
    let mut app = App::ask_for(afternoon_page().summary.session, cx).await;
    app.open_at(Selection::Call {
        thread: ThreadId::Subagent("gone".to_owned()),
        id: "a-call".to_owned(),
        started_at: AFTERNOON,
    });
    assert!(app.find(NO_SUBAGENT).is_none());

    app.answer(afternoon_page());
    app.element(NO_SUBAGENT);
    assert_eq!(app.selection(), None);

    app.show(afternoon_page());
    app.element(NO_SUBAGENT);

    app.click(FAILURES);
    assert!(app.find(NO_SUBAGENT).is_none());

    let mut without_main = afternoon_page();
    without_main.threads.remove(0);
    app.show(without_main);
    app.open_at(Selection::Thread(ThreadId::Main));
    app.element("This session has no main thread");
}

#[gpui_kit::test]
async fn what_a_session_was_opened_at_is_shown_only_once(cx: &mut TestAppContext) {
    let mut app = App::ask_for(afternoon_page().summary.session, cx).await;
    app.open_at(Selection::Thread(ThreadId::Main));
    app.answer(afternoon_page());
    assert!(app.selection().is_some());
    app.press("escape");

    app.show(afternoon_page());

    assert_eq!(app.selection(), None);
}

fn without_a_subagent() -> SessionDetail {
    let mut detail = afternoon_page();
    detail.threads.remove(3);
    detail
}

fn missing_thread() -> Selection {
    Selection::Thread(afternoon_page().threads[3].thread.clone())
}

const LATER: Range<Timestamp> = AFTERNOON + 90 * MINUTE..AFTERNOON + 91 * MINUTE;

fn later_call() -> Selection {
    Selection::Call {
        thread: ThreadId::Main,
        id: "later".to_owned(),
        started_at: LATER.start,
    }
}

fn with_a_later_call() -> SessionDetail {
    let mut detail = afternoon_page();
    detail.threads[0].tool_calls.push(call("later", "Bash", LATER));
    detail.ended_at = Some(LATER.end);
    detail
}

#[gpui_kit::test]
async fn a_thread_that_a_later_answer_has_is_shown_then(cx: &mut TestAppContext) {
    let detail = afternoon_page();
    let thread = &detail.threads[3];
    let started_at = thread.tool_calls[5].started_at;
    let in_thread = thread.thread.clone();
    let finding = Finding {
        involved: vec![Involved {
            thread: in_thread.clone(),
            id: thread.tool_calls[5].id.clone(),
            occurred_at: started_at,
        }],
        ..detail.findings.first[1].clone()
    };
    for opening in [
        Opening::At(Selection::Thread(in_thread.clone())),
        Opening::At(Selection::Call {
            thread: in_thread.clone(),
            id: thread.tool_calls[5].id.clone(),
            started_at,
        }),
        Opening::At(Selection::Message {
            thread: in_thread.clone(),
            id: "a-message".to_owned(),
            occurred_at: started_at,
        }),
        Opening::At(Selection::Compaction {
            thread: in_thread.clone(),
            id: "a-compaction".to_owned(),
            occurred_at: started_at,
        }),
        Opening::Finding(finding),
    ] {
        let mut app = App::ask_for(detail.summary.session.clone(), cx).await;
        app.begin_with(opening.clone());
        app.answer(without_a_subagent());
        app.element(NO_SUBAGENT);

        app.show(afternoon_page());

        assert!(app.find(NO_SUBAGENT).is_none(), "{opening:?}");
        let selection = app.selection();
        assert!(
            selection.is_some_and(|selection| *selection.thread() == in_thread),
            "{opening:?}"
        );
    }
}

#[gpui_kit::test]
async fn a_call_that_a_later_answer_has_comes_into_view_then(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.open_at(later_call());
    assert_eq!(app.selection(), Some(later_call()));

    app.show(with_a_later_call());
    let shown = app.zoom_label();
    assert!(shown.contains("Selected: Bash. "), "{shown}");
    assert!(!shown.contains(" to 14:57"), "{shown}");

    // From then on, the view belongs to whoever looks at it.
    app.click("Show the whole session");
    let whole = app.zoom_label();
    app.show(with_a_later_call());
    assert_eq!(app.zoom_label(), whole);
}

/// A way to move the view, and whether it scrolls the page.
type Move = (fn(&mut App), bool);

const MOVES: [Move; 4] = [
    (|app| app.click("Zoom in"), false),
    (
        |app| {
            app.click("Zoom in");
            app.click("Show the whole session");
        },
        false,
    ),
    (
        |app| {
            app.click("Zoom in");
            let lanes = app.element("Timeline from").bounds();
            let at = point(lanes.center().x, lanes.top() + px(60.));
            app.wheel(Modifiers::shift(), at, 200.);
        },
        false,
    ),
    (|app| app.press("pagedown"), true),
];

#[gpui_kit::test]
async fn a_later_answer_moves_nothing_for_somebody_who_has_moved_on_from_a_thread(cx: &mut TestAppContext) {
    for (number, (move_on, is_scroll)) in MOVES.into_iter().enumerate() {
        let mut app = App::open(without_a_subagent(), cx).await;
        app.resize(1200., 520.);
        app.open_at(missing_thread());
        let before = (app.scrolled(), app.zoom_label());
        move_on(&mut app);
        let view = (app.scrolled(), app.zoom_label());
        assert_eq!(view.0 != before.0, is_scroll, "{number}");

        app.show(afternoon_page());

        assert_eq!((app.scrolled(), app.zoom_label()), view, "{number}");
        assert_eq!(app.selection(), None, "{number}");
        assert!(app.find(NO_SUBAGENT).is_none(), "{number}");
    }
}

#[gpui_kit::test]
async fn a_later_answer_moves_nothing_for_somebody_who_has_moved_on_from_a_call(cx: &mut TestAppContext) {
    let time = |app: &mut App| {
        let label = app.zoom_label();
        label.split(". ").next().unwrap_or_default().to_owned()
    };
    for (number, (move_on, is_scroll)) in MOVES.into_iter().enumerate() {
        let mut app = App::open(afternoon_page(), cx).await;
        app.resize(1200., 520.);
        app.open_at(later_call());
        let before = app.scrolled();
        move_on(&mut app);
        let view = (app.scrolled(), time(&mut app));
        assert_eq!(view.0 != before, is_scroll, "{number}");

        app.show(with_a_later_call());

        assert_eq!(app.scrolled(), view.0, "{number}");
        // The whole session stays whole as it grows.
        let is_whole = view.1.starts_with("Timeline from 14:02");
        let expected = if is_whole {
            view.1.replace("14:57", "15:31")
        } else {
            view.1
        };
        assert_eq!(time(&mut app), expected, "{number}");
        let label = app.zoom_label();
        assert!(label.contains("Selected: Bash. "), "{number}: {label}");
    }
}

#[gpui_kit::test]
async fn a_later_answer_leaves_lanes_that_somebody_has_scrolled(cx: &mut TestAppContext) {
    let whole = many_subagents_page();
    let last = whole.threads.len() - 1;
    let mut without = whole.clone();
    let missing = without.threads.remove(last).thread;
    let mut app = App::open(without, cx).await;
    app.resize(1200., 800.);
    app.click("One lane each");
    app.open_at(Selection::Thread(missing));
    let lanes = app.element("Timeline from").bounds();
    let first_lane = |app: &mut App| {
        let lane = app.element("Explore. Started: 09:18:51.").bounds().top();
        lane - app.element("Timeline from").bounds().top()
    };
    let top = first_lane(&mut app);
    app.wheel(
        Modifiers::default(),
        point(lanes.center().x, lanes.top() + px(100.)),
        -100.,
    );
    assert_eq!((first_lane(&mut app), app.scrolled()), (top - px(100.), px(0.)));

    app.show(whole);

    assert_eq!((first_lane(&mut app), app.scrolled()), (top - px(100.), px(0.)));
    assert_eq!(app.selection(), None);
}

#[gpui_kit::test]
async fn what_moves_by_itself_in_a_running_session_does_not_end_the_wait(cx: &mut TestAppContext) {
    let running = |mut detail: SessionDetail| {
        detail.ended_at = None;
        detail
    };
    let (mut app, clock) = running_at_three(cx).await;
    app.show(running(without_a_subagent()));
    app.open_at(missing_thread());
    let before = app.zoom_label();
    clock.set("2026-12-22T15:02:00+00:00[UTC]");
    app.pass(Duration::from_secs(5));
    assert_ne!(app.zoom_label(), before);

    app.show(running(afternoon_page()));

    assert_eq!(app.selection(), Some(missing_thread()));
}

#[gpui_kit::test]
async fn asking_again_for_what_is_not_there_yet_brings_its_place_back_into_view(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    app.resize(1200., 520.);
    app.open_at(later_call());
    let view = (app.scrolled(), app.zoom_label());
    app.click("Show the whole session");
    app.press("pagedown");
    assert_ne!((app.scrolled(), app.zoom_label()), view);

    app.open_at(later_call());

    assert_eq!(app.zoom_label(), view.1);
    assert!(app.is_in_sight("Main thread"));
}

#[gpui_kit::test]
async fn letting_go_of_something_else_ends_the_wait_but_losing_it_does_not(cx: &mut TestAppContext) {
    let mut app = App::open(without_a_subagent(), cx).await;
    app.click(FAILURES);
    app.open_at(missing_thread());
    app.element(NO_SUBAGENT);
    app.press("escape");
    assert_eq!(app.selection(), None);
    assert!(app.find(NO_SUBAGENT).is_none());
    app.show(afternoon_page());
    assert_eq!(app.selection(), None);

    let other = Selection::Thread(afternoon_page().threads[2].thread.clone());
    app.show(without_a_subagent());
    app.open_at(other);
    app.open_at(missing_thread());
    let mut without_both = without_a_subagent();
    without_both.threads.remove(2);
    app.show(without_both);
    assert_eq!(app.selection(), None);
    app.element(NO_SUBAGENT);
    app.show(afternoon_page());
    assert_eq!(app.selection(), Some(missing_thread()));
}

#[gpui_kit::test]
async fn what_somebody_selects_or_lets_go_of_ends_the_wait_for_what_was_opened(cx: &mut TestAppContext) {
    let mut app = App::open(without_a_subagent(), cx).await;
    app.open_at(missing_thread());
    app.click(FAILURES);
    let selected = app.selection();
    app.show(afternoon_page());
    assert_eq!(app.selection(), selected);

    app.show(without_a_subagent());
    app.open_at(missing_thread());
    app.element(NO_SUBAGENT);
    app.open_at(Selection::Thread(ThreadId::Main));
    assert!(app.find(NO_SUBAGENT).is_none());
    app.show(afternoon_page());
    assert_eq!(app.selection(), Some(Selection::Thread(ThreadId::Main)));

    app.open_at(later_call());
    app.press("escape");
    app.show(with_a_later_call());
    assert_eq!(app.selection(), None);
}

#[gpui_kit::test]
async fn a_step_shows_the_session_as_it_was_opened_and_not_what_was_chosen_since(cx: &mut TestAppContext) {
    let mut app = App::open(afternoon_page(), cx).await;
    let opened_at = Selection::Thread(ThreadId::Main);
    app.open_at(opened_at.clone());
    assert_eq!(app.selection(), Some(opened_at.clone()));
    app.click(FAILURES);
    assert!(matches!(app.selection(), Some(Selection::Call { .. })));

    app.data.navigation.update(&mut app.cx, |navigation, cx| {
        navigation.open_page(Page::Live, cx);
    });
    app.draw();
    for expected in [Some(opened_at), None] {
        app.data
            .navigation
            .update(&mut app.cx, |navigation, cx| navigation.step(Way::Back, cx));
        app.draw();
        app.page = app.frame.read_with(&app.cx, |frame, _| frame.session.clone());
        app.answer(afternoon_page());
        assert_eq!(app.selection(), expected);
        assert!(app.service.is_asked_nothing(), "it asks once");
    }
}
