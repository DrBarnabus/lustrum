use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use gpui_kit::{
    AppContext, Bounds, Pixels, Role, ScrollDelta, ScrollHandle, TestAppContext, point, px, size,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_model::{
    FirstOf, LiveEvent, LiveEventKind, LivePicture, LiveSession, LiveSessionUpdate, LiveState, LiveUpdate, Project,
    ProjectKey, SessionKey, ThreadAtWork, ThreadId, Timestamp,
};
use lustrum_protocol::{Answer, Request};

use super::testing::*;
use crate::{
    data::{
        Chosen, Dates, Surroundings,
        stand_in::{NOON, SetClock, StandIn, as_of},
    },
    navigation::Page,
    running::testing::{in_call, session},
    test_app::{App as TestApp, TestWindow},
    timeline::{Selection, made_up::afternoon_page},
    ui::ActiveColours,
};
use LiveState::{Background, Busy, Idle, Waiting};

const AT_NOON: Timestamp = 1_798_545_600_000;
const SECOND: Timestamp = 1000;

struct App {
    app: TestApp,
    clock: SetClock,
}

impl App {
    /// On the page, with these sessions and nothing that they did.
    async fn open(sessions: Vec<LiveSession>, cx: &mut TestAppContext) -> Self {
        let clock = SetClock::at(NOON);
        let mut app = Self {
            app: TestApp::open_at(&clock, cx).await,
            clock,
        };
        app.tell(sessions);
        app.go_to(Page::Live);
        app
    }

    /// With one session, which has done this.
    async fn open_with(events: Vec<LiveEvent>, cx: &mut TestAppContext) -> Self {
        let mut app = Self::open(vec![session("a", Some(Busy), 1)], cx).await;
        app.does("a", events);
        app
    }

    /// What the layout finds out is only in one of the next frames.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.app.draw();
        }
    }

    fn go_to(&mut self, page: Page) {
        self.app
            .navigation()
            .update(&mut self.app.cx, |navigation, cx| navigation.open_page(page, cx));
        self.settle();
    }

    fn tell(&mut self, sessions: Vec<LiveSession>) {
        let sessions = sessions.into_iter().map(|summary| LiveSessionUpdate {
            summary,
            events: Vec::new(),
            replaces_events: false,
        });
        self.send(&LiveUpdate {
            sessions: sessions.collect(),
            ended: Vec::new(),
        });
    }

    fn send(&mut self, update: &LiveUpdate) {
        self.app.service.tell_live(update);
        self.settle();
    }

    fn end(&mut self, id: &str) {
        self.send(&LiveUpdate {
            sessions: Vec::new(),
            ended: vec![key(id)],
        });
    }

    /// New or changed events of a busy session.
    fn does(&mut self, id: &str, events: Vec<LiveEvent>) {
        self.feed(id, events, false);
    }

    fn feed(&mut self, id: &str, events: Vec<LiveEvent>, replaces_events: bool) {
        self.send(&LiveUpdate {
            sessions: vec![LiveSessionUpdate {
                summary: session(id, Some(Busy), 1),
                events,
                replaces_events,
            }],
            ended: Vec::new(),
        });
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

    fn change_filter(&mut self, change: impl FnOnce(&mut Chosen)) {
        self.app.data.filter.update(&mut self.app.cx, |filter, cx| {
            filter.change(change, cx);
        });
        self.settle();
    }

    /// The times in this part, from the first to the last.
    fn drawn_in(&mut self, id: &'static str) -> Vec<String> {
        self.app.cx.update(|window, cx| {
            // A part that hasn't changed isn't drawn again, and its text is only known from the frame that it is drawn in.
            window.refresh();
            window.render_frame(cx);
            let texts = gpui_kit::base::test_support::texts(window).into_iter();
            let texts = texts.filter(|text| text.path().contains(&id.into()));
            texts.map(|text| text.text().to_owned()).collect()
        })
    }

    /// Each group with its cards.
    fn board(&mut self) -> Vec<(String, Vec<String>)> {
        self.app.cx.update(|window, _| {
            let groups = window.find_all_by_role(Role::Group);
            let groups = groups.iter().filter(|group| group.path().contains(&"board".into()));
            let cards = window.find_all_by_role(Role::ListBoxOption);
            let of = |group: Bounds<Pixels>| {
                let cards = cards.iter().filter(|card| group.contains(&card.bounds().center()));
                cards.map(|card| id_in(card.label().unwrap())).collect()
            };
            groups
                .map(|group| (group.label().unwrap().to_owned(), of(group.bounds())))
                .collect()
        })
    }

    fn chosen(&mut self) -> Vec<String> {
        let chosen = self
            .app
            .names_of(Role::ListBoxOption, |card| card.selected() == Some(true));
        chosen.iter().map(|name| id_in(name)).collect()
    }

    fn card(&mut self, id: &str) -> String {
        let cards = self.app.names_of(Role::ListBoxOption, |_| true);
        cards.into_iter().find(|name| id_in(name) == id).unwrap()
    }

    /// The names of the calls that can be seen, with where they are.
    fn rows(&mut self) -> Vec<(String, Bounds<Pixels>)> {
        self.app.cx.update(|window, _| {
            let list = window.find("activity").bounds();
            let rows = window.find_all_by_role(Role::Button);
            let rows = rows.iter().filter(|row| row.path().contains(&"activity".into()));
            let mut rows: Vec<_> = rows
                .filter(|row| row.bounds().top() < list.bottom() && row.bounds().bottom() > list.top())
                .filter(|row| !row.label().unwrap().starts_with("Go to the end"))
                .map(|row| (row.label().unwrap().to_owned(), row.bounds()))
                .collect();
            rows.sort_by_key(|(_, bounds)| bounds.top());
            rows
        })
    }

    fn row_names(&mut self) -> Vec<String> {
        self.rows().into_iter().map(|(name, _)| call_in(&name)).collect()
    }

    fn place_of(&mut self, call: &str) -> Bounds<Pixels> {
        let rows = self.rows();
        let row = rows.iter().find(|(name, _)| call_in(name) == call);
        row.unwrap_or_else(|| panic!("{call} is not in {rows:?}")).1
    }

    /// The row with the focus ring, if it isn't around the whole list.
    fn current(&mut self) -> Option<String> {
        let ring = self.app.cx.update(|window, cx| {
            let accent = cx.colours().accent;
            let quads = window.painted_quads().into_iter();
            let mut rings = quads.filter(|quad| quad.border_color == accent && quad.border_widths.top.0 > 0.);
            let bounds = rings.next()?.bounds;
            let middle = bounds.origin.y.0 + bounds.size.height.0 / 2.;
            Some((
                px(middle / window.scale_factor()),
                px(bounds.size.height.0 / window.scale_factor()),
            ))
        });
        let (middle, height) = ring?;
        let mut rows = self.rows().into_iter();
        let row = rows.find(|(_, row)| height < px(40.) && row.top() < middle && middle < row.bottom());
        row.map(|(name, _)| call_in(&name))
    }

    /// What the button says that leads back to the end.
    fn way_back(&mut self) -> Option<String> {
        let buttons = self.app.names_of(Role::Button, |_| true);
        let mut names = buttons.iter().filter_map(|name| name.strip_prefix("Go to the end, "));
        names.next().map(str::to_owned)
    }

    fn scroll(&mut self, by: f32) {
        self.app.cx.update(|window, cx| {
            window.scroll("activity", ScrollDelta::Pixels(point(px(0.), px(by))), cx);
        });
        self.settle();
    }

    fn open_session(&self) -> Option<SessionKey> {
        self.app
            .navigation()
            .read_with(&self.app.cx, |navigation, _| navigation.session().cloned())
    }

    fn resize(&mut self, width: f32, height: f32) {
        self.app.cx.simulate_resize(size(px(width), px(height)));
        self.settle();
    }

    fn message(&mut self) -> Vec<String> {
        self.app
            .names_of(Role::Status, |message| message.path().contains(&"message".into()))
    }
}

fn key(id: &str) -> SessionKey {
    session(id, None, 0).session
}

fn id_in(card: &str) -> String {
    let title = card.split('.').next().unwrap();
    title.trim_start_matches("Session ").to_owned()
}

fn call_in(row: &str) -> String {
    let call = row.split(',').next().unwrap();
    call.trim_start_matches("Bash cargo ").to_owned()
}

fn group(heading: &str, cards: &[&str]) -> (String, Vec<String>) {
    (
        heading.to_owned(),
        cards.iter().map(|card| (*card).to_owned()).collect(),
    )
}

fn some(name: &str) -> Option<String> {
    Some(name.to_owned())
}

/// Calls named by their number, one a second.
fn calls(numbers: std::ops::Range<i64>) -> Vec<LiveEvent> {
    numbers.map(numbered).collect()
}

fn numbered(number: i64) -> LiveEvent {
    let started_at = AT_NOON - 1_000_000 + number * SECOND;
    call(&number.to_string(), started_at, Some(started_at + 500))
}

fn in_project(id: &str, state: LiveState, project: &str) -> LiveSession {
    LiveSession {
        project: Some(Project {
            root_path: format!("/work/{project}"),
            host: None,
            display_name: project.to_owned(),
        }),
        ..session(id, Some(state), 1)
    }
}

/// Its main thread in a call, and subagents.
fn at_work(id: &str, threads: u64) -> LiveSession {
    let subagent = |number: u64| ThreadAtWork {
        thread: ThreadId::Subagent(number.to_string()),
        subagent_type: Some("Explore".to_owned()),
        open_call: None,
    };
    let mut at_work = FirstOf::default();
    if threads > 0 {
        at_work = in_call(Some("cargo test"), AT_NOON);
        at_work.first.extend((1..threads).map(subagent));
        at_work.total = threads;
    }
    LiveSession {
        at_work,
        ..session(id, Some(Busy), 1)
    }
}

#[track_caller]
fn assert_same_place(now: Bounds<Pixels>, before: Bounds<Pixels>, when: &str) {
    let moved = (now.top() - before.top()).abs();
    assert!(moved < px(0.01), "{when}, {now:?} is not where {before:?} was");
}

fn only(project: &str) -> Vec<Option<ProjectKey>> {
    vec![Some(ProjectKey {
        root_path: format!("/work/{project}"),
        host: None,
    })]
}

#[gpui_kit::test]
async fn the_groups_stand_in_their_order_and_a_card_follows_its_group(cx: &mut TestAppContext) {
    let sessions = vec![
        session("a", Some(Busy), 1),
        session("b", Some(Idle), 2),
        session("c", Some(Background), 3),
        session("d", None, 4),
        session("e", Some(Waiting), 5),
    ];
    let app = &mut App::open(sessions, cx).await;
    assert_eq!(
        app.board(),
        [
            group("1 waits for you", &["e"]),
            group("2 busy", &["a", "c"]),
            group("1 idle", &["b"]),
            group("1 not known", &["d"]),
        ]
    );
    assert_eq!(app.card("c"), "Session c. In the background. Project not known");

    app.tell(vec![session("a", Some(Idle), 1)]);
    assert_eq!(app.board()[1], group("2 busy", &["a", "c"]), "it has only just changed");
    assert!(app.card("a").contains(". Idle. "));
    app.pass(5000);
    assert_eq!(
        app.board()[1..3],
        [group("1 busy", &["c"]), group("2 idle", &["a", "b"])]
    );

    app.tell(vec![session("b", Some(Waiting), 2)]);
    assert_eq!(app.board()[0], group("2 wait for you", &["b", "e"]));
}

#[gpui_kit::test]
async fn the_first_card_is_chosen_and_no_update_changes_that(cx: &mut TestAppContext) {
    let app = &mut App::open(vec![session("a", Some(Busy), 1), session("b", Some(Busy), 2)], cx).await;
    assert_eq!(app.chosen(), ["a"]);
    app.tell(vec![session("b", Some(Waiting), 2)]);
    assert_eq!(app.board()[0].1, ["b"]);
    assert_eq!(app.chosen(), ["a"]);

    app.does("b", calls(0..2));
    assert_eq!(app.row_names(), Vec::<String>::new());
    let name = app.card("b");
    app.click(&name);
    assert_eq!(app.chosen(), ["b"]);
    assert_eq!(app.row_names(), ["0", "1"]);

    app.go_to(Page::Overview);
    app.go_to(Page::Live);
    assert_eq!(app.chosen(), ["b"]);
}

#[gpui_kit::test]
async fn a_chosen_session_that_ends_stays_until_another_is_chosen(cx: &mut TestAppContext) {
    let app = &mut App::open(vec![session("a", Some(Busy), 1), session("b", Some(Busy), 2)], cx).await;
    app.does("a", calls(0..3));
    app.end("a");
    assert_eq!(app.board(), [group("1 busy", &["b"]), group("1 ended", &["a"])]);
    assert_eq!(app.card("a"), "Session a. Ended 12:00. Project not known");
    assert_eq!((app.chosen(), app.row_names().len()), (vec!["a".to_owned()], 3));

    // It is back under the same ID.
    app.does("a", vec![numbered(3)]);
    assert_eq!(app.board(), [group("2 busy", &["a", "b"])]);
    assert_eq!(app.row_names().last(), Some(&"3".to_owned()));

    app.end("a");
    let other = app.card("b");
    app.click(&other);
    assert_eq!(app.board(), [group("1 busy", &["b"])]);
}

#[gpui_kit::test]
async fn an_ended_session_goes_with_the_page_but_not_for_a_look_at_a_session(cx: &mut TestAppContext) {
    let app = &mut App::open(vec![session("a", Some(Busy), 1), session("b", Some(Busy), 2)], cx).await;
    app.click("Open session");
    assert_eq!(app.open_session(), Some(key("a")));
    app.end("a");
    app.pass(60_000);
    app.press("escape");
    assert_eq!(app.chosen(), ["a"]);
    assert_eq!(app.card("a"), "Session a. Ended. Project not known", "nobody saw when");
    assert_eq!(app.app.focused().as_deref(), Some("Open session"));

    app.go_to(Page::Overview);
    app.go_to(Page::Live);
    assert_eq!(
        (app.board(), app.chosen()),
        (vec![group("1 busy", &["b"])], vec!["b".to_owned()])
    );
}

#[gpui_kit::test]
async fn an_end_that_nobody_followed_has_no_time(cx: &mut TestAppContext) {
    let app = &mut App::open(vec![session("a", Some(Busy), 1), session("b", Some(Busy), 2)], cx).await;
    let shown = app.app.data.shown.clone();
    shown.update(&mut app.app.cx, |shown, cx| shown.set_window_visible(false, cx));
    app.end("a");
    app.pass(60_000);
    shown.update(&mut app.app.cx, |shown, cx| shown.set_window_visible(true, cx));
    app.settle();
    assert_eq!(app.card("a"), "Session a. Ended. Project not known");
}

#[gpui_kit::test]
async fn the_activity_follows_its_end(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    for number in 100..105 {
        assert_eq!(app.row_names().last(), Some(&(number - 1).to_string()));
        assert_eq!(app.way_back(), None);
        app.does("a", vec![numbered(number)]);
    }
}

#[gpui_kit::test]
async fn what_is_being_read_never_moves(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    for scale in [1., 1.25, 1.5, 2.] {
        app.app.cx.simulate_scale_factor_change(scale);
        app.settle();
        app.scroll(-10_000.);
        app.scroll(700.);
        assert_eq!(app.way_back(), some("Latest"));
        let names = app.row_names();
        let read = names[2].clone();
        let place = app.place_of(&read);

        // At the end, above it, in what is in view and a change of what is there.
        app.does("a", calls(100..107));
        assert_eq!((app.way_back(), app.place_of(&read)), (some("7 new"), place));
        let started_at = AT_NOON - 1_000_000 + 500;
        app.does("a", vec![call("late", started_at, None)]);
        assert_eq!((app.way_back(), app.place_of(&read)), (some("8 new"), place));
        app.does("a", vec![call("late", started_at, Some(started_at + 9))]);
        assert_eq!((app.way_back(), app.place_of(&read)), (some("8 new"), place));

        // Some go above, and some have never been there.
        let left: Vec<_> = calls(0..107).split_off(3);
        app.feed("a", left, true);
        assert_eq!((app.way_back(), app.place_of(&read)), (some("7 new"), place));
        app.feed("a", calls(0..100), true);
        assert_eq!((app.way_back(), app.place_of(&read)), (some("3 new"), place));
    }
}

#[gpui_kit::test]
async fn the_next_row_takes_the_place_of_the_first_one_in_view_if_that_goes(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..200), cx).await;
    app.scroll(100_000.);
    let top = app.place_of("0");
    assert_eq!(app.rows().len(), app.row_names().len());

    app.does("a", calls(200..203));
    assert_eq!(app.row_names()[0], "3");
    assert_eq!(app.place_of("3"), top);
    assert_eq!(app.way_back(), some("3 new"));

    // Another feed altogether is read from its start.
    app.feed("a", calls(1000..1200), true);
    assert_eq!(app.place_of("1000"), top);
    assert_eq!(app.way_back(), some("200 new"));
}

#[gpui_kit::test]
async fn the_button_the_end_key_and_scrolling_take_hold_of_the_end_again(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    let mut next = 100;
    let mut is_followed_after = |app: &mut App, step: &mut dyn FnMut(&mut App)| {
        app.scroll(500.);
        app.does("a", calls(next..next + 2));
        assert_eq!(app.way_back(), some("2 new"));
        step(app);
        assert_eq!(app.way_back(), None);
        app.does("a", vec![numbered(next + 2)]);
        assert_eq!(app.row_names().last(), Some(&(next + 2).to_string()));
        assert_eq!(app.way_back(), None);
        next += 3;
    };
    is_followed_after(app, &mut |app| app.click("Go to the end, 2 new"));
    assert_eq!(app.app.focused().as_deref(), Some("Activity"));
    is_followed_after(app, &mut |app| app.press("end"));
    is_followed_after(app, &mut |app| app.scroll(-10_000.));
}

#[gpui_kit::test]
async fn a_row_that_the_keys_are_at_stays_in_view_and_leads_to_its_place(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    app.app.tab_to("Activity");
    app.does("a", vec![numbered(100)]);
    assert_eq!(
        app.row_names().last(),
        Some(&"100".to_owned()),
        "the list as a whole goes on"
    );

    let is_current = |app: &mut App, call: &str| {
        assert_eq!(app.current(), some(call));
        let list = app.app.cx.update(|window, _| window.find("activity").bounds());
        let row = app.place_of(call);
        assert!(
            row.top() >= list.top() && row.bottom() <= list.bottom(),
            "{row:?} in {list:?}"
        );
    };
    app.press("up");
    app.press("up");
    is_current(app, "99");
    app.does("a", calls(101..104));
    is_current(app, "99");
    assert_eq!(app.way_back(), some("3 new"));

    app.press("pageup");
    app.press("home");
    is_current(app, "0");
    app.press("down");
    app.press("enter");
    assert_eq!(app.open_session(), Some(key("a")));
    app.press("escape");
    assert_eq!(app.app.focused().as_deref(), Some("Activity"));
    is_current(app, "1");
}

#[gpui_kit::test]
async fn a_row_leads_to_its_call_in_the_session(cx: &mut TestAppContext) {
    let page = afternoon_page();
    let id = page.summary.session.id.clone();
    let made = page.threads[0].tool_calls[3].clone();
    let app = &mut App::open(vec![session(&id, Some(Busy), 1)], cx).await;
    let event = LiveEvent {
        event: LiveEventKind::ToolCall(made.clone()),
        ..numbered(0)
    };
    app.does(&id, vec![event]);

    let (_, bounds) = app.rows().remove(0);
    app.app
        .cx
        .update(|window, cx| window.drag(bounds.center(), bounds.center(), cx));
    app.settle();
    assert_eq!(app.open_session(), Some(key(&id)));
    let mut asked = app.app.service.take(|request| matches!(request, Request::Session(_)));
    asked.remove(0).answer(Answer::Session(Box::new(page)), as_of(0));
    app.settle();
    let selected = app.app.frame.read_with(&app.app.cx, |frame, cx| {
        let timeline = frame.session.as_ref()?.read(cx).timeline()?;
        timeline.read(cx).selection().cloned()
    });
    let expected = Selection::Call {
        thread: ThreadId::Main,
        id: made.id,
        started_at: made.started_at,
    };
    assert_eq!(selected, Some(expected));
}

#[gpui_kit::test]
async fn the_neighbour_of_a_row_that_goes_has_the_keys(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..5), cx).await;
    app.app.tab_to("Activity");
    app.press("home");
    app.press("down");
    let mut left = calls(0..5);
    left.remove(1);
    app.feed("a", left.clone(), true);
    assert_eq!(app.current(), some("2"));
    app.feed("a", left[..1].to_vec(), true);
    assert_eq!(app.current(), some("0"));
    app.feed("a", Vec::new(), true);
    assert_eq!(app.current(), None);
    assert_eq!(app.app.focused().as_deref(), Some("Activity"));
}

#[gpui_kit::test]
async fn nothing_moves_under_a_button_that_is_held_down(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    let row = app.place_of("99").center();
    app.app
        .cx
        .simulate_mouse_down(row, gpui_kit::MouseButton::Left, gpui_kit::Modifiers::default());
    app.does("a", calls(100..102));
    app.tell(vec![session("b", Some(Waiting), 2)]);
    assert_eq!(app.row_names().last(), Some(&"99".to_owned()));
    assert_eq!(app.board().len(), 1);

    app.app
        .cx
        .simulate_mouse_up(row, gpui_kit::MouseButton::Left, gpui_kit::Modifiers::default());
    app.settle();
    assert_eq!(app.open_session(), Some(key("a")), "it is a click on what was pressed");
    app.press("escape");
    assert_eq!(app.board().len(), 2);
}

#[gpui_kit::test]
async fn a_lost_connection_and_a_hidden_window_leave_the_place(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    app.scroll(700.);
    let read = app.row_names()[3].clone();
    let place = app.place_of(&read);
    app.app.service.go_away();
    app.pass(1000);
    assert_eq!((app.place_of(&read), app.board().len()), (place, 1));

    app.app.service.come_back();
    app.app.service.upgrade();
    app.tell(vec![session("a", Some(Busy), 1)]);
    app.feed("a", calls(0..104), true);
    app.pass(5000);
    assert_eq!((app.place_of(&read), app.way_back()), (place, some("4 new")));

    let shown = app.app.data.shown.clone();
    shown.update(&mut app.app.cx, |shown, cx| shown.set_window_visible(false, cx));
    app.settle();
    app.feed("a", calls(0..106), true);
    shown.update(&mut app.app.cx, |shown, cx| shown.set_window_visible(true, cx));
    app.settle();
    assert_eq!((app.place_of(&read), app.way_back()), (place, some("6 new")));
}

#[gpui_kit::test]
async fn times_count_while_they_are_known_and_stand_still_without_the_service(cx: &mut TestAppContext) {
    let calling = LiveSession {
        at_work: in_call(Some("cargo test"), AT_NOON - 72 * SECOND),
        ..session("a", Some(Busy), 1)
    };
    let app = &mut App::open(vec![calling.clone()], cx).await;
    let times = |app: &mut App| {
        app.app
            .names_of(Role::Label, |time| time.path().contains(&"at-work".into()))
    };
    assert_eq!(times(app), ["1m 12s"]);
    app.pass(1000);
    assert_eq!(times(app), ["1m 13s"]);

    app.app.service.go_away();
    app.settle();
    app.pass(10_000);
    assert_eq!(times(app), ["1m 13s"]);
    app.tell(vec![LiveSession {
        state: Some(Waiting),
        ..calling
    }]);
    app.app.service.come_back();
    app.pass(10_000);
    assert_eq!(times(app), Vec::<String>::new());
}

#[gpui_kit::test]
async fn every_time_counts_from_the_start_of_its_own_call_or_turn(cx: &mut TestAppContext) {
    let began = |seconds| AT_NOON - seconds * SECOND;
    let of_thread = |id: &str, open_call| ThreadAtWork {
        thread: ThreadId::Subagent(id.to_owned()),
        subagent_type: Some(id.to_owned()),
        open_call,
    };
    let mut at_work = in_call(Some("cargo test"), began(72));
    at_work.first.extend([
        of_thread("pear", Some(detail("pear", began(5), None))),
        of_thread("plum", None),
        of_thread("fig", Some(detail("fig", began(340), None))),
    ]);
    at_work.total = 4;
    let calling = LiveSession {
        at_work,
        ..session("a", Some(Busy), 1)
    };
    let app = &mut App::open(vec![calling.clone()], cx).await;
    app.send(&LiveUpdate {
        sessions: vec![LiveSessionUpdate {
            summary: calling,
            events: vec![
                turn("one", began(400), began(9)),
                of_subagent("fig", call("fig", began(340), None)),
                call("test", began(72), None),
                call("done", began(20), Some(began(18))),
                of_subagent("pear", call("pear", began(5), None)),
            ],
            replaces_events: false,
        }],
        ended: Vec::new(),
    });

    let threads = |app: &mut App| -> Vec<_> {
        app.app.cx.update(|window, _| {
            let times = window.find_all_by_role(Role::Label);
            let threads = window.find_all_by_role(Role::ListItem);
            let time_of = |thread: Bounds<Pixels>| {
                let time = times.iter().find(|time| thread.contains(&time.bounds().center()));
                time.map_or("none", |time| time.label().unwrap()).to_owned()
            };
            let threads = threads.iter();
            threads
                .map(|thread| format!("{}: {}", thread.label().unwrap(), time_of(thread.bounds())))
                .collect()
        })
    };
    assert_eq!(
        threads(app),
        [
            "Main thread, Bash cargo test: 1m 12s",
            "pear, Bash cargo pear: 5s",
            "plum, Between calls: none",
            "fig, Bash cargo fig: 5m 40s",
        ]
    );
    assert_eq!(app.drawn_in("board"), [", 1m 12s"]);
    assert_eq!(
        app.drawn_in("activity"),
        ["6m 40s so far", "5m 40s", "1m 12s", "2.00s", "5s"]
    );

    app.pass(3000);
    let times: Vec<_> = threads(app)
        .iter()
        .map(|thread| thread.split(": ").nth(1).unwrap().to_owned())
        .collect();
    assert_eq!(times, ["1m 15s", "8s", "none", "5m 43s"]);
    assert_eq!(app.drawn_in("board"), [", 1m 15s"]);
    assert_eq!(
        app.drawn_in("activity"),
        ["6m 43s so far", "5m 43s", "1m 15s", "2.00s", "8s"]
    );
}

#[gpui_kit::test]
async fn at_work_now_shows_eight_and_counts_the_others(cx: &mut TestAppContext) {
    let subagent = |number: u64| ThreadAtWork {
        thread: ThreadId::Subagent(number.to_string()),
        subagent_type: Some("Explore".to_owned()),
        open_call: None,
    };
    let mut busy = LiveSession {
        at_work: in_call(Some("cargo test"), AT_NOON),
        ..session("a", Some(Busy), 1)
    };
    busy.at_work.first.extend((0..19).map(subagent));
    busy.at_work.total = 24;
    let app = &mut App::open(vec![busy.clone()], cx).await;
    let threads = |app: &mut App| {
        app.app
            .names_of(Role::ListItem, |item| item.path().contains(&"at-work".into()))
    };
    let shown = threads(app);
    assert_eq!(shown.len(), 9);
    assert_eq!(
        (shown[0].as_str(), shown[8].as_str()),
        ("Main thread, Bash cargo test", "and 16 more")
    );

    busy.at_work.first.truncate(8);
    busy.at_work.total = 8;
    app.tell(vec![busy]);
    assert_eq!(threads(app).len(), 8);
    app.tell(vec![LiveSession {
        at_work: FirstOf::default(),
        ..session("a", Some(Idle), 1)
    }]);
    assert_eq!(threads(app), Vec::<String>::new());
}

#[gpui_kit::test]
async fn the_filter_chooses_among_what_it_leaves_and_has_a_way_out(cx: &mut TestAppContext) {
    let sessions = vec![in_project("a", Busy, "tidewater"), in_project("b", Busy, "lantern-api")];
    let app = &mut App::open(sessions, cx).await;
    assert_eq!(app.chosen(), ["a"]);
    app.change_filter(|chosen| chosen.projects = only("lantern-api"));
    assert_eq!(
        (app.board(), app.chosen()),
        (vec![group("1 busy", &["b"])], vec!["b".to_owned()])
    );

    app.change_filter(|chosen| {
        chosen.projects = only("harbour-docs");
        chosen.dates = Dates::AllTime;
    });
    assert_eq!(
        app.message(),
        ["Nothing is running in harbour-docs. 2 sessions are running in other projects."]
    );
    app.click("Show all projects");
    assert_eq!((app.board().len(), app.chosen()), (1, vec!["b".to_owned()]));
    let dates = app
        .app
        .data
        .filter
        .read_with(&app.app.cx, |filter, _| filter.chosen().dates);
    assert_eq!(dates, Dates::AllTime);

    app.change_filter(|chosen| chosen.sources = vec!["wsl".to_owned()]);
    assert_eq!(
        app.message(),
        ["Nothing is running in wsl. 2 sessions are running in other sources."]
    );
    app.end("b");
    app.change_filter(|chosen| chosen.projects = only("harbour-docs"));
    assert_eq!(
        app.message(),
        ["Nothing that is running passes the filters. 1 session is running."]
    );
    app.click("Clear filters");
    assert_eq!(app.chosen(), ["b"]);
    assert_eq!(app.board()[1], group("1 ended", &["b"]));
}

#[gpui_kit::test]
async fn without_sessions_the_page_says_so_until_one_begins(cx: &mut TestAppContext) {
    let app = &mut App::open(Vec::new(), cx).await;
    assert_eq!(
        app.message(),
        ["Nothing is running. Sessions show up here as soon as Claude Code starts one."]
    );
    app.tell(vec![session("a", Some(Busy), 1)]);
    assert_eq!((app.message(), app.chosen()), (vec![], vec!["a".to_owned()]));
    app.end("a");
    assert_eq!(app.board(), [group("1 ended", &["a"])]);
}

#[gpui_kit::test]
async fn a_screen_reader_hears_who_begins_to_wait(cx: &mut TestAppContext) {
    let sessions = vec![
        session("a", Some(Waiting), 1),
        session("b", Some(Busy), 2),
        session("c", Some(Busy), 3),
    ];
    let app = &mut App::open(sessions, cx).await;
    app.app.cx.simulate_accessibility_activation();
    assert!(!app.app.is_read_out("Session a waits for you"), "it did before");
    app.tell(vec![session("b", Some(Waiting), 2), session("c", Some(Waiting), 3)]);
    assert!(app.app.is_read_out("Session b and Session c wait for you, 3 in all"));
    app.tell(vec![session("c", Some(Busy), 3)]);
    assert!(!app.app.is_read_out("wait for you, 3 in all"));

    app.tell(vec![session("c", Some(Waiting), 3)]);
    assert!(app.app.is_read_out("Session c waits for you, 3 in all"));
    app.click("Open session");
    app.press("escape");
    assert!(!app.app.is_read_out("Session c waits for you, 3 in all"));
}

#[gpui_kit::test]
async fn the_arrows_move_over_the_cards_and_enter_chooses(cx: &mut TestAppContext) {
    let sessions = (1..=7).map(|number| {
        session(
            &number.to_string(),
            Some(if number < 3 { Waiting } else { Busy }),
            number,
        )
    });
    let app = &mut App::open(sessions.collect(), cx).await;
    app.resize(1360., 900.);
    let focused = |app: &mut App| app.app.focused().map(|name| id_in(&name));
    let first = app.card("1");
    app.app.tab_to(&first);
    for (key, id) in [
        ("down", "3"),
        ("right", "4"),
        ("down", "7"),
        ("up", "4"),
        ("up", "2"),
        ("end", "7"),
        ("home", "1"),
    ] {
        app.press(key);
        assert_eq!(focused(app).as_deref(), Some(id), "after {key}");
        assert_eq!(app.chosen(), ["1"]);
    }
    app.press("down");
    app.press("enter");
    assert_eq!(app.chosen(), ["3"]);

    // The focus stays with its card, and goes to the neighbour with its end.
    app.tell(vec![session("3", Some(Waiting), 0)]);
    assert_eq!(
        (app.board()[0].1.clone(), focused(app)),
        (vec!["3".into(), "1".into(), "2".into()], some("3"))
    );
    app.press("right");
    app.end("1");
    assert_eq!(focused(app), some("2"));
}

#[gpui_kit::test]
async fn cards_and_rows_fit_at_every_scale_and_width(cx: &mut TestAppContext) {
    let long = "Fix pairing when the network drops in the middle of the key exchange, and say so in the log";
    let sessions = (0..9).map(|number| LiveSession {
        title: Some(format!("{number}. {long}")),
        model: Some("claude-sonnet-5-6-20261101-preview".to_owned()),
        context_tokens: Some(1_234_000),
        cost: Some(lustrum_model::Cost {
            nanodollars: Some(12_345_000_000_000),
            unpriced_tokens: 5,
        }),
        active_subagents: 14,
        at_work: in_call(Some(&long.replace(' ', "/")), AT_NOON - 3_725 * SECOND),
        ..session(
            &number.to_string(),
            Some(if number < 2 { Waiting } else { Busy }),
            number,
        )
    });
    let app = &mut App::open(sessions.collect(), cx).await;
    for scale in [1., 1.25, 1.5, 2.] {
        app.app.cx.simulate_scale_factor_change(scale);
        for width in [900., 1267., 1268., 1360., 2000.] {
            app.resize(width, 640.);
            let (board, cards, list, page) = app.app.cx.update(|window, _| {
                let cards = window.find_all_by_role(Role::ListBoxOption);
                let cards: Vec<_> = cards.iter().map(|card| card.bounds()).collect();
                (
                    window.find("board").bounds(),
                    cards,
                    window.find("activity").bounds(),
                    window.find("page").bounds(),
                )
            });
            assert!(list.right() <= page.right() && board.right() <= list.left());
            for card in &cards {
                assert!(card.size.width >= px(219.), "{card:?} at {width}");
                assert!(
                    card.right() <= board.right() - px(23.),
                    "{card:?} in {board:?} at {width}"
                );
            }
            let lowest = cards.iter().map(|card| card.bottom()).max().unwrap();
            assert!(lowest <= board.bottom(), "{lowest:?} in {board:?} at {scale}");
            let overlap = cards
                .iter()
                .any(|one| cards.iter().any(|other| one != other && one.intersects(other)));
            assert!(!overlap);
        }
    }
}

#[gpui_kit::test]
async fn a_feed_that_is_full_keeps_what_is_read_while_the_oldest_go(cx: &mut TestAppContext) {
    let most = LivePicture::MOST_EVENTS as i64;
    let app = &mut App::open_with(calls(0..most), cx).await;
    app.scroll(2000.);
    let read = app.row_names()[1].clone();
    let place = app.place_of(&read);
    for number in most..most + 20 {
        app.does("a", vec![numbered(number)]);
        assert_eq!(app.place_of(&read), place);
    }
    assert_eq!(app.way_back(), some("20 new"));
}

#[gpui_kit::test]
async fn a_second_that_passes_only_draws_what_counts(cx: &mut TestAppContext) {
    let calling = LiveSession {
        at_work: in_call(Some("cargo test"), AT_NOON - 72 * SECOND),
        ..session("b", Some(Busy), 2)
    };
    let app = &mut App::open(vec![session("a", Some(Waiting), 1), calling], cx).await;
    app.does("a", calls(0..3));
    app.tell(vec![session("a", Some(Waiting), 1)]);
    app.pass(5000);
    let data = app.app.data.clone();
    let page = app.app.cx.new(|cx| super::LivePage::new(data, ScrollHandle::new(), cx));
    page.update(&mut app.app.cx, super::LivePage::look);
    let drawn = Rc::new(Cell::new((0, 0)));
    let _subscriptions = page.update(&mut app.app.cx, |page, cx| {
        let (of_board, of_activity) = (drawn.clone(), drawn.clone());
        [
            cx.observe(&page.board, move |_, _, _| {
                of_board.update(|(board, activity)| (board + 1, activity));
            }),
            cx.observe(&page.activity, move |_, _, _| {
                of_activity.update(|(board, activity)| (board, activity + 1));
            }),
        ]
    });
    for _ in 0..3 {
        app.pass(1000);
    }
    assert_eq!(drawn.take(), (3, 0));

    app.tell(vec![session("b", Some(Idle), 2)]);
    app.pass(5000);
    drawn.take();
    for _ in 0..3 {
        app.pass(1000);
    }
    assert_eq!(drawn.take(), (0, 0));
}

#[gpui_kit::test]
async fn a_clock_that_jumps_back_leaves_the_order_and_counts_from_nothing(cx: &mut TestAppContext) {
    let calling = LiveSession {
        at_work: in_call(Some("cargo test"), AT_NOON - 72 * SECOND),
        ..session("a", Some(Busy), 1)
    };
    let app = &mut App::open(vec![calling.clone(), session("b", Some(Idle), 2)], cx).await;
    app.does("a", calls(0..3));
    app.tell(vec![calling]);
    let before = (app.board(), app.row_names());
    app.clock.set("2026-12-29T11:00:00+00:00[Europe/London]");
    app.pass(1000);
    assert_eq!((app.board(), app.row_names()), before);
    let time = app
        .app
        .names_of(Role::Label, |time| time.path().contains(&"at-work".into()));
    assert_eq!(time, ["0s"]);
}

#[gpui_kit::test]
async fn a_session_that_another_takes_the_place_of_ends_and_stays_chosen(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..3), cx).await;
    let next = LiveSessionUpdate {
        summary: session("b", Some(Busy), 2),
        events: calls(10..11),
        replaces_events: true,
    };
    app.send(&LiveUpdate {
        sessions: vec![next],
        ended: vec![key("a")],
    });
    assert_eq!(app.board(), [group("1 busy", &["b"]), group("1 ended", &["a"])]);
    assert_eq!((app.chosen(), app.row_names().len()), (vec!["a".to_owned()], 3));
}

#[gpui_kit::test]
async fn without_a_service_from_the_start_the_page_says_so_and_can_try_again(cx: &mut TestAppContext) {
    cx.update(crate::init);
    let service = StandIn::default();
    service.go_away();
    let clock = SetClock::at(NOON);
    let app = &mut App {
        app: TestApp::open_after_init(service, cx).await,
        clock,
    };
    app.go_to(Page::Live);
    app.pass(60_000);
    assert!(app.app.has_button("Try again"), "{:?}", app.message());

    app.app.service.come_back();
    app.click("Try again");
    app.tell(vec![session("a", Some(Busy), 1)]);
    assert_eq!((app.message(), app.chosen()), (vec![], vec!["a".to_owned()]));
}

#[gpui_kit::test]
async fn what_is_being_read_stays_while_threads_come_to_work_and_go(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    let early = call("early", AT_NOON - 1_000_000 + 500, None);
    let early_turn = turn("early", AT_NOON - 1_000_000 + 700, AT_NOON - 1_000_000 + 800);
    for scale in [1., 1.25, 1.5] {
        app.app.cx.simulate_scale_factor_change(scale);
        app.settle();
        app.scroll(-10_000.);
        app.scroll(700.);
        let read = app.row_names()[12].clone();
        let place = app.place_of(&read);
        let mut late = calls(3..102);
        late.insert(1, early.clone());
        for (threads, events, replaces_events) in [
            (1, Vec::new(), false),
            (4, vec![early.clone(), early_turn.clone(), numbered(100)], false),
            (12, late, true),
            (0, calls(0..102), true),
            (2, vec![early_turn.clone(), early.clone()], false),
            (0, Vec::new(), false),
        ] {
            app.send(&LiveUpdate {
                sessions: vec![LiveSessionUpdate {
                    summary: at_work("a", threads),
                    events,
                    replaces_events,
                }],
                ended: Vec::new(),
            });
            assert_same_place(app.place_of(&read), place, &format!("{threads} at work at {scale}"));
        }
        app.feed("a", calls(0..100), true);
    }
}

#[gpui_kit::test]
async fn the_end_stays_in_sight_while_threads_come_to_work(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    for threads in [1, 12, 0] {
        app.tell(vec![at_work("a", threads)]);
        assert_eq!((app.row_names().last(), app.way_back()), (Some(&"99".to_owned()), None));
    }
}

#[gpui_kit::test]
async fn the_next_row_stays_where_it_was_if_the_first_one_in_view_goes(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    for gone in [1, 3] {
        app.scroll(-10_000.);
        app.scroll(700.);
        let names = app.row_names();
        let place = app.place_of(&names[gone]);
        let list = app.app.cx.update(|window, _| window.find("activity").bounds());
        assert!(app.place_of(&names[0]).top() < list.top(), "the first one is cut");
        let mut left = calls(0..100);
        left.retain(|event| !matches!(&event.event, LiveEventKind::ToolCall(call) if names[..gone].contains(&call.id)));
        app.feed("a", left, true);
        assert_same_place(app.place_of(&names[gone]), place, &format!("{gone} have gone"));
        app.feed("a", calls(0..100), true);
    }
}

#[gpui_kit::test]
async fn without_the_service_an_empty_page_says_what_is_wrong(cx: &mut TestAppContext) {
    let app = &mut App::open(Vec::new(), cx).await;
    let empty = app.message();
    app.app.service.go_away();
    app.pass(60_000);
    assert_ne!(app.message(), empty);
    assert!(app.app.has_button("Try again"));

    app.app.service.come_back();
    app.click("Try again");
    app.tell(vec![in_project("a", Busy, "tidewater")]);
    app.change_filter(|chosen| chosen.projects = only("harbour-docs"));
    assert!(app.app.has_button("Show all projects"));
    app.app.service.go_away();
    app.pass(60_000);
    assert!(app.app.has_button("Try again") && !app.app.has_button("Show all projects"));
}

#[gpui_kit::test]
async fn the_activity_says_that_its_session_has_ended(cx: &mut TestAppContext) {
    let app = &mut App::open(vec![at_work("a", 1), session("b", Some(Busy), 2)], cx).await;
    let ended = |app: &mut App| {
        app.app
            .names_of(Role::Label, |label| label.path().contains(&"ended".into()))
    };
    assert_eq!(ended(app), Vec::<String>::new());
    app.end("a");
    assert_eq!(ended(app), ["Ended 12:00"]);
    app.tell(vec![at_work("a", 1)]);
    assert_eq!(ended(app), Vec::<String>::new());

    app.click("Open session");
    app.end("a");
    app.press("escape");
    assert_eq!(ended(app), ["Ended"]);
    let other = app.card("b");
    app.click(&other);
    assert_eq!(ended(app), Vec::<String>::new());
}

#[gpui_kit::test]
async fn one_that_goes_on_waiting_after_a_gap_is_not_read_out_again(cx: &mut TestAppContext) {
    let app = &mut App::open(vec![session("a", Some(Busy), 1), session("b", Some(Busy), 2)], cx).await;
    app.app.cx.simulate_accessibility_activation();
    app.tell(vec![session("a", Some(Waiting), 1)]);
    assert!(app.app.is_read_out("Session a waits for you"));
    app.end("a");
    app.tell(vec![session("a", Some(Waiting), 1)]);
    assert!(!app.app.is_read_out("Session a waits for you"));
}

#[gpui_kit::test]
async fn leaving_a_session_gives_the_focus_back_to_what_opened_it(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    let leave = |app: &mut App, by_key_of_page| {
        assert_eq!(app.open_session(), Some(key("a")));
        if by_key_of_page {
            app.app.press_with_main_modifier("2");
            app.settle();
        } else {
            app.press("escape");
        }
        assert_eq!(app.open_session(), None);
    };
    for by_key_of_page in [false, true] {
        app.app.tab_to("Activity");
        app.press("home");
        app.press("down");
        app.press("enter");
        leave(app, by_key_of_page);
        assert_eq!(app.app.focused().as_deref(), Some("Activity"));
        assert_eq!(app.current(), some("1"));

        app.app.tab_to("Open session");
        app.press("enter");
        leave(app, by_key_of_page);
        assert_eq!(app.app.focused().as_deref(), Some("Open session"));
    }
}

#[gpui_kit::test]
async fn a_screen_reader_is_told_of_every_row_once_while_threads_come_to_work(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    app.app.cx.simulate_accessibility_activation();
    app.scroll(700.);
    let read = app.row_names()[12].clone();
    let place = app.place_of(&read);
    app.app.service.tell_live(&LiveUpdate {
        sessions: vec![LiveSessionUpdate {
            summary: at_work("a", 3),
            events: calls(100..102),
            replaces_events: false,
        }],
        ended: Vec::new(),
    });
    app.app.draw();
    let names = app.row_names();
    let mut once = names.clone();
    once.dedup();
    assert_eq!(names, once);
    assert_same_place(app.place_of(&read), place, "in the first frame");
    let name = format!("\"Bash cargo {read}, ");
    let tree = app.app.cx.update(|window, _| window.debug_a11y_tree_json()).unwrap();
    assert_eq!(tree.matches(&name).count(), 1);
}

#[gpui_kit::test]
async fn the_row_that_the_keys_are_at_stays_in_view_while_threads_come_to_work(cx: &mut TestAppContext) {
    let app = &mut App::open_with(calls(0..100), cx).await;
    app.resize(1360., 560.);
    let assert_in_view = |app: &mut App, when: &str| {
        let list = app.app.cx.update(|window, _| window.find("activity").bounds());
        let current = app.current().unwrap_or_else(|| panic!("no row has the ring {when}"));
        let row = app.place_of(&current);
        // Scrolling rounds a little.
        let half = px(0.5);
        assert!(
            row.top() >= list.top() - half && row.bottom() <= list.bottom() + half,
            "{when}: {row:?} in {list:?}"
        );
        current
    };
    // By as many rows as fit, but for some.
    let walk_up = |app: &mut App, but_for: usize| {
        for _ in 0..app.row_names().len() - but_for {
            app.app.press("up");
        }
        app.settle();
    };
    for scale in [1., 1.25, 1.5, 2.] {
        app.app.cx.simulate_scale_factor_change(scale);
        app.settle();
        app.app.tab_to("Activity");
        app.press("end");
        walk_up(app, 0);
        for threads in [1, 8, 12] {
            app.press("up");
            let current = assert_in_view(app, "before");
            app.tell(vec![at_work("a", threads)]);
            assert_eq!(
                assert_in_view(app, &format!("with {threads} at work at {scale}")),
                current
            );
            app.tell(vec![at_work("a", 0)]);
            assert_eq!(assert_in_view(app, "with nobody at work"), current);
        }

        // At the end, from where the list would otherwise be followed.
        app.press("end");
        walk_up(app, 2);
        let current = assert_in_view(app, "at the end");
        app.tell(vec![at_work("a", 8)]);
        assert_eq!(assert_in_view(app, &format!("at the end at {scale}")), current);
        app.tell(vec![at_work("a", 0)]);
    }

    // Somebody has scrolled away from it.
    app.scroll(-10_000.);
    app.scroll(1000.);
    let read = app.row_names()[8].clone();
    let place = app.place_of(&read);
    app.tell(vec![at_work("a", 1)]);
    assert_same_place(app.place_of(&read), place, "scrolled away from the keys");
}

#[gpui_kit::test]
async fn nothing_counts_while_the_filter_hides_every_session(cx: &mut TestAppContext) {
    let calling = LiveSession {
        at_work: in_call(Some("cargo test"), AT_NOON - 72 * SECOND),
        ..in_project("a", Busy, "tidewater")
    };
    let looks = Arc::new(AtomicUsize::new(0));
    cx.update(crate::init);
    let clock = SetClock::at(NOON);
    let surroundings = |service: &StandIn| {
        let (counted, time) = (looks.clone(), clock.instant());
        Surroundings {
            clock: clock.clock(),
            instant: Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                time()
            }),
            ..service.surroundings()
        }
    };
    let app = &mut App {
        app: TestApp::open_with_surroundings(StandIn::default(), surroundings, cx).await,
        clock: clock.clone(),
    };
    app.tell(vec![calling, in_project("b", Idle, "lantern-api")]);
    app.go_to(Page::Live);
    let in_five_seconds = |app: &mut App| {
        looks.store(0, Ordering::Relaxed);
        for _ in 0..5 {
            app.pass(1000);
        }
        looks.load(Ordering::Relaxed)
    };
    assert!(in_five_seconds(app) >= 5);
    app.change_filter(|chosen| chosen.projects = only("harbour-docs"));
    app.pass(5000);
    assert_eq!(in_five_seconds(app), 0, "its call goes on");
    app.end("a");
    app.pass(5000);
    assert_eq!(in_five_seconds(app), 0);
}

#[gpui_kit::test]
async fn one_that_begins_to_wait_while_the_filter_hides_every_session_is_noticed(cx: &mut TestAppContext) {
    let calling = |state| LiveSession {
        at_work: in_call(Some("cargo test"), AT_NOON - 72 * SECOND),
        ..in_project("a", state, "tidewater")
    };
    let app = &mut App::open(vec![calling(Busy), in_project("b", Busy, "tidewater")], cx).await;
    app.app.cx.simulate_accessibility_activation();
    app.change_filter(|chosen| chosen.projects = only("harbour-docs"));
    app.tell(vec![calling(Waiting)]);
    app.change_filter(|chosen| chosen.projects = Vec::new());
    assert_eq!(app.board()[0], group("1 waits for you", &["a"]));
    assert!(
        !app.app.is_read_out("Session a waits for you"),
        "it only came into view"
    );

    // It goes to another group five seconds later, also if nobody sees that.
    app.change_filter(|chosen| chosen.projects = only("harbour-docs"));
    app.tell(vec![calling(Busy)]);
    app.pass(5000);
    app.change_filter(|chosen| chosen.projects = Vec::new());
    assert_eq!(app.board(), [group("2 busy", &["a", "b"])]);
    app.tell(vec![calling(Waiting)]);
    assert!(app.app.is_read_out("Session a waits for you"));
}
