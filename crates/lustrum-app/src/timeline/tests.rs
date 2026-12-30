use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    AppContext, Entity, InputEvent, IntoElement, Modifiers, MouseButton, ParentElement, PinchEvent, Render, Role,
    ScrollDelta, ScrollEvent, Styled, Subscription, TestAppContext, VisualTestContext, Window, WindowOptions,
    component::{Theme, ThemeMode},
    div,
    test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt},
};
use lustrum_model::{Outcome, ThreadDetail, ToolCallDetail};

use super::{
    details::Details,
    made_up::{
        AFTERNOON, HOUR, MINUTE, SECOND, afternoon, call, compaction, failed, main_thread, many_subagents, session,
        subagent, thread, unfinished,
    },
    *,
};
use crate::{
    navigation::KEY_CONTEXT,
    ui::{ActiveColours, DARK, LIGHT, scroll_area},
};

const MAIN_MODIFIER: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

struct Holder {
    timeline: Entity<Timeline>,
    scroll: ScrollHandle,
    elsewhere: FocusHandle,
    is_hidden: bool,
    space: Pixels,
    _subscription: Subscription,
}

impl Render for Holder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.is_hidden {
            return div().into_any_element();
        }
        let page = div()
            .id("page")
            .p(px(24.))
            .child(div().h(self.space))
            .child(self.timeline.clone())
            .child(div().track_focus(&self.elsewhere).h(px(2000.)));
        // As the frame does around every page.
        let page = with_keys_of(&self.timeline, page.key_context(KEY_CONTEXT));
        scroll_area(&self.scroll, page).into_any_element()
    }
}

struct Page {
    holder: Entity<Holder>,
    timeline: Entity<Timeline>,
    scroll: ScrollHandle,
    elsewhere: FocusHandle,
    told: Rc<RefCell<Vec<Option<Selection>>>>,
    cx: VisualTestContext,
}

impl Page {
    async fn open(session: SessionDetail, cx: &mut TestAppContext) -> Self {
        Self::open_at(session, None, cx).await
    }

    async fn open_at(session: SessionDetail, now: Option<Timestamp>, cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        let told = Rc::new(RefCell::new(Vec::new()));
        let telling = told.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| {
                let model_colours: ModelColours = Rc::new(|_| Some(4));
                let timeline = cx.new(|cx| Timeline::new(Arc::new(session), now, model_colours, TimeZone::UTC, cx));
                let subscription = cx.subscribe(&timeline, move |_, change: &SelectionChanged, _| {
                    let selection = match change {
                        SelectionChanged::Selected(selection) => Some(selection.clone()),
                        SelectionChanged::LetGo | SelectionChanged::Lost => None,
                    };
                    telling.borrow_mut().push(selection);
                });
                cx.new(|cx| Holder {
                    timeline,
                    scroll: ScrollHandle::new(),
                    elsewhere: cx.focus_handle(),
                    is_hidden: false,
                    space: px(0.),
                    _subscription: subscription,
                })
            })
        });
        let (window, holder) = opening.await.expect("the window opens");
        let opened = holder.clone();
        let mut page = holder.read_with(cx, |holder, _| Self {
            holder: opened,
            timeline: holder.timeline.clone(),
            scroll: holder.scroll.clone(),
            elsewhere: holder.elsewhere.clone(),
            told,
            cx: VisualTestContext::from_window(window, cx),
        });
        page.draw();
        page
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.render_frame(cx));
    }

    fn change_page(&mut self, change: impl FnOnce(&mut Holder)) {
        self.holder.update(&mut self.cx, |holder, cx| {
            change(holder);
            cx.notify();
        });
        self.draw();
    }

    fn press(&mut self, key: &str) {
        self.cx.update(|window, cx| window.press(key, cx));
        self.draw();
    }

    fn press_all(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.press(key);
        }
    }

    fn focus_lanes(&mut self) {
        let focus = self
            .timeline
            .read_with(&self.cx, |timeline, _| timeline.lanes_focus.clone());
        self.cx.update(|window, cx| focus.focus(window, cx));
        self.draw();
    }

    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.cx.update(|window, cx| window.drag(from, to, cx));
        self.draw();
    }

    fn click_at(&mut self, at: Point<Pixels>) {
        self.drag(at, at);
    }

    fn click(&mut self, name: &str) {
        let centre = self.element(name).bounds().center();
        self.click_at(centre);
    }

    fn element(&mut self, name: &str) -> ElementSnapshot {
        self.cx.update(|window, _| {
            let mut elements = window.elements().into_iter();
            let found = elements.find(|element| element.label().is_some_and(|label| label.starts_with(name)));
            found.unwrap_or_else(|| panic!("nothing is called {name}"))
        })
    }

    fn scroll(&mut self, at: Point<Pixels>, by: Point<Pixels>) {
        self.scroll_with(Modifiers::default(), at, by);
    }

    fn zoom_by_wheel(&mut self, at: Point<Pixels>, by: Pixels) {
        let modifiers = self.cx.update(|_, cx| Modifiers::secondary_key(cx));
        self.scroll_with(modifiers, at, point(px(0.), by));
    }

    fn scroll_with(&mut self, modifiers: Modifiers, at: Point<Pixels>, by: Point<Pixels>) {
        self.cx.update(|window, cx| {
            window.pointer_move(at, None, cx);
            let event = ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(by),
                modifiers,
                ..ScrollEvent::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        });
        self.draw();
    }

    fn read<T>(&self, read: impl FnOnce(&Timeline) -> T) -> T {
        self.timeline.read_with(&self.cx, |timeline, _| read(timeline))
    }

    fn change<T>(&mut self, change: impl FnOnce(&mut Timeline, &mut Context<Timeline>) -> T) -> T {
        let changed = self.timeline.update(&mut self.cx, change);
        self.draw();
        changed
    }

    fn shown(&self) -> Range<Timestamp> {
        self.read(Timeline::shown_time)
    }

    fn shown_length(&self) -> Timestamp {
        let shown = self.shown();
        shown.end - shown.start
    }

    fn selected_call(&self) -> Option<String> {
        self.read(|timeline| match timeline.selection() {
            Some(Selection::Call { id, .. }) => Some(id.clone()),
            _ => None,
        })
    }

    fn place(&self, at: Timestamp, below: f32) -> Point<Pixels> {
        self.read(|timeline| {
            let axis = timeline.lanes_bounds;
            let shown = timeline.zoom.shown();
            let share = (at as f64 - shown.start) / (shown.end - shown.start);
            axis.origin + point(axis.size.width * share as f32, px(below))
        })
    }

    fn status(&mut self) -> String {
        self.cx
            .update(|window, _| window.find("selected").label().unwrap_or_default().to_owned())
    }

    fn scrolled(&self) -> Pixels {
        -self.scroll.offset().y
    }

    fn point_at(&mut self, at: Point<Pixels>) {
        self.cx.update(|window, cx| window.pointer_move(at, None, cx));
        self.draw();
    }

    fn rest(&mut self) {
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.draw();
    }

    fn texts_on_hover(&self) -> bool {
        self.read(|timeline| timeline.hover.shown().is_some())
    }
}

fn small() -> SessionDetail {
    let calls = |name: &str, seconds: &[i64]| {
        let calls = seconds.iter().map(|at| {
            let start = AFTERNOON + at * SECOND;
            call(format!("{name}-{at}"), "Read", start..start + 5 * SECOND)
        });
        calls.collect::<Vec<_>>()
    };
    let mut main = calls("main", &[0, 10, 20, 30, 40, 50, 60, 70, 80, 90]);
    main[3] = failed(main[3].clone());
    session(vec![
        ThreadDetail {
            compactions: vec![compaction("compaction", AFTERNOON + 57 * SECOND, 168_000, 24_000)],
            ..main_thread(main)
        },
        subagent("one", "Explore", calls("one", &[20, 30, 40, 50])),
    ])
}

fn second(seconds: i64) -> Timestamp {
    AFTERNOON + seconds * SECOND
}

#[gpui_kit::test]
async fn a_click_selects_what_is_under_it_and_the_holder_is_told(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    assert_eq!(page.status(), "Nothing is selected");

    page.click_at(page.place(second(33), 30.0));
    assert_eq!(page.selected_call().as_deref(), Some("main-30"));
    assert!(page.status().starts_with("Read. Outcome: Failed. Thread: Main thread."));

    page.press("right");
    assert_eq!(page.selected_call().as_deref(), Some("main-40"));

    page.click_at(page.place(second(57), 30.0));
    assert!(page.status().starts_with("Compaction. Thread: Main thread."));

    page.click_at(page.place(second(28), 76.0));
    assert!(page.status().starts_with("Explore."), "{}", page.status());

    page.click_at(page.place(second(10), 76.0));
    assert_eq!(page.status(), "Nothing is selected");

    let told = page.told.borrow();
    let threads: Vec<_> = told
        .iter()
        .map(|selection| selection.as_ref().map(Selection::thread))
        .collect();
    let explore = ThreadId::Subagent("one".to_owned());
    let main = Some(&ThreadId::Main);
    assert_eq!(threads, [main, main, main, Some(&explore), None]);
}

#[gpui_kit::test]
async fn the_arrows_move_in_time_and_between_lanes(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.focus_lanes();
    for (keys, expected) in [
        ("right", Some("main-0")),
        ("right right", Some("main-20")),
        ("left", Some("main-10")),
        ("left left left", Some("main-0")),
        ("down", Some("one-20")),
        ("end", Some("one-50")),
        ("right", Some("one-50")),
        ("up", Some("main-50")),
        ("right", None),
        ("right", Some("main-60")),
        ("home", Some("main-0")),
        ("enter", None),
        ("enter", Some("main-0")),
        ("escape", None),
    ] {
        page.press_all(keys);
        assert_eq!(page.selected_call().as_deref(), expected, "{keys}");
    }
    assert_eq!(page.read(|timeline| timeline.selection().cloned()), None);
}

#[gpui_kit::test]
async fn the_keyboard_brings_what_it_selects_into_view(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.focus_lanes();
    page.press("home");
    page.press_all("+ + + +");
    let before = page.shown();
    assert!(before.end < second(40), "{before:?}");

    page.press("end");
    let after = page.shown();
    assert!(after.contains(&second(90)));
    assert!((page.shown_length() - (before.end - before.start)).abs() <= 1);
}

#[gpui_kit::test]
async fn the_buttons_lead_to_the_call_before_and_after(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    assert_eq!(page.element("Previous call").disabled(), Some(true));

    page.click_at(page.place(second(12), 30.0));
    page.click("Next call");
    assert_eq!(page.selected_call().as_deref(), Some("main-20"));
    page.click("Previous call");
    page.click("Previous call");
    assert_eq!(page.selected_call().as_deref(), Some("main-0"));
    assert_eq!(page.element("Previous call").disabled(), Some(true));

    page.click_at(page.place(second(52), 30.0));
    page.click("Next compaction");
    assert!(page.status().starts_with("Compaction"));
}

#[gpui_kit::test]
async fn the_wheel_zooms_at_the_pointer(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let whole = page.shown_length();
    let pointer = page.place(second(70), 30.0);
    page.zoom_by_wheel(pointer, px(300.));
    assert!(page.shown_length() < whole / 2);
    let now_there = page.place(second(70), 30.0);
    assert!((now_there.x - pointer.x).abs() < px(1.));

    page.zoom_by_wheel(pointer, px(-3000.));
    assert_eq!(page.shown_length(), whole);
    assert_eq!(page.scrolled(), px(0.), "the page has to stay where it is");
}

#[gpui_kit::test]
async fn the_wheel_and_a_pinch_zoom_at_the_same_moment_over_the_strip(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let strip = page.read(|timeline| timeline.strip_bounds);
    let pointer = strip.origin + point(strip.size.width * 0.7, strip.size.height / 2.);
    page.zoom_by_wheel(pointer, px(200.));
    let by_wheel = page.read(|timeline| timeline.zoom.shares());
    assert!((by_wheel.start + 0.7 * (by_wheel.end - by_wheel.start) - 0.7).abs() < 0.01);

    page.change(Timeline::fit);
    page.cx.update(|window, cx| {
        let event = PinchEvent {
            position: pointer,
            delta: (200.0_f32 * 0.0035).exp() - 1.0,
            ..PinchEvent::default()
        };
        window.dispatch_event(event.to_platform_input(), cx);
    });
    page.draw();
    let by_pinch = page.read(|timeline| timeline.zoom.shares());
    assert!((by_wheel.start - by_pinch.start).abs() < 0.001 && (by_wheel.end - by_pinch.end).abs() < 0.001);
}

#[gpui_kit::test]
async fn the_wheel_alone_scrolls_the_page(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let whole = page.shown();
    let (strip, lanes) = page.read(|timeline| (timeline.strip_bounds, timeline.lanes_bounds));
    let mut scrolled = px(0.);
    for bounds in [strip, lanes] {
        page.scroll(bounds.center(), point(px(0.), px(-10.)));
        scrolled += px(10.);
        assert_eq!(page.scrolled(), scrolled);
    }
    assert_eq!(page.shown(), whole);
}

#[gpui_kit::test]
async fn lanes_that_scroll_hand_over_to_the_page_at_both_ends(cx: &mut TestAppContext) {
    let mut page = Page::open(many_subagents(), cx).await;
    page.click("One lane each");
    let lanes = page.cx.update(|window, _| window.find("timeline-lanes").bounds());
    let on_label = lanes.origin + point(px(20.), px(200.));
    let on_drawing = lanes.center();
    let lanes_scrolled = |page: &Page| page.read(|timeline| -timeline.scroll.offset().y);
    let furthest = page.read(|timeline| px(timeline.lanes.height() - timeline.lanes_height()));

    for at in [on_label, on_drawing] {
        page.scroll(at, point(px(0.), px(-100.)));
        assert_eq!((lanes_scrolled(&page), page.scrolled()), (px(100.), px(0.)));
        page.scroll(at, point(px(0.), px(-9000.)));
        assert_eq!((lanes_scrolled(&page), page.scrolled()), (furthest, px(0.)));
        page.scroll(at, point(px(0.), px(-30.)));
        assert_eq!((lanes_scrolled(&page), page.scrolled()), (furthest, px(30.)));

        page.scroll(at, point(px(0.), px(9000.)));
        assert_eq!((lanes_scrolled(&page), page.scrolled()), (px(0.), px(30.)));
        page.scroll(at, point(px(0.), px(9000.)));
        assert_eq!((lanes_scrolled(&page), page.scrolled()), (px(0.), px(0.)));
    }
}

#[gpui_kit::test]
async fn a_swipe_keeps_the_direction_it_began_with(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.click("Zoom in");
    let pointer = page.place(second(50), 30.0);
    let shown = page.shown();
    page.scroll(pointer, point(px(-20.), px(-5.)));
    page.scroll(pointer, point(px(-10.), px(-15.)));
    assert_eq!(page.scrolled(), px(0.));
    let by = page.shown().start - shown.start;
    let width = page.read(|timeline| timeline.lanes_bounds.size.width.as_f32());
    let expected = 30.0 / width * (shown.end - shown.start) as f32;
    assert!((by as f32 - expected).abs() < 2.0, "{by} instead of {expected}");

    page.rest();
    let shown = page.shown();
    page.scroll(pointer, point(px(-5.), px(-20.)));
    page.scroll(pointer, point(px(-15.), px(-10.)));
    page.scroll(pointer, point(px(-15.), px(0.)));
    assert_eq!(page.shown(), shown);
    assert_eq!(page.scrolled(), px(30.));

    page.scroll_with(Modifiers::shift(), pointer, point(px(0.), px(20.)));
    assert!(page.shown().start < shown.start);
    assert_eq!(page.scrolled(), px(30.));
}

#[gpui_kit::test]
async fn a_swipe_that_arrives_as_separate_events_goes_where_most_of_it_goes(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.click("Zoom in");
    let pointer = page.place(second(50), 30.0);
    let shown = page.shown();
    page.scroll(pointer, point(px(0.), px(-1.)));
    for _ in 0..20 {
        page.scroll(pointer, point(px(-3.), px(0.)));
    }
    assert_eq!(page.scrolled(), px(1.));
    let width = page.read(|timeline| timeline.lanes_bounds.size.width.as_f32());
    let expected = 60.0 / width * (shown.end - shown.start) as f32;
    let by = page.shown().start - shown.start;
    assert!((by as f32 - expected).abs() < 2.0, "{by} instead of {expected}");
}

#[gpui_kit::test]
async fn a_click_never_moves_the_view(cx: &mut TestAppContext) {
    let calls = |minutes: &[i64]| {
        let calls = minutes.iter().map(|minute| {
            let start = AFTERNOON + minute * MINUTE;
            call(minute.to_string(), "Read", start..start + SECOND)
        });
        calls.collect::<Vec<_>>()
    };
    let detail = session(vec![
        main_thread(calls(&[0, 30, 59, 60])),
        subagent("one", "Explore", calls(&[5, 20, 40, 50])),
        subagent("two", "Explore", calls(&[1, 2])),
    ]);
    let mut page = Page::open(detail, cx).await;
    page.zoom_by_wheel(page.place(AFTERNOON + 48 * MINUTE, 76.0), px(300.));
    let shown = page.shown();
    assert!(shown.start > AFTERNOON + 20 * MINUTE);

    page.click_at(page.place(AFTERNOON + 45 * MINUTE, 76.0));
    assert!(page.status().starts_with("Explore."), "{}", page.status());
    assert_eq!(page.shown(), shown);
    let note = page.read(|timeline| timeline.lanes_bounds.origin) + point(px(20.), px(108.));
    page.click_at(note);
    assert!(page.status().starts_with("Explore."));
    assert_eq!(page.shown(), shown);

    page.click("Explore");
    assert!(page.shown().start < shown.start);
}

#[gpui_kit::test]
async fn the_buttons_and_keys_zoom_and_fit(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let whole = page.shown();
    assert_eq!(page.element("Zoom out").disabled(), Some(true));

    page.click("Zoom in");
    let closer = page.shown_length();
    assert!(closer < whole.end - whole.start);
    page.press("+");
    assert!(page.shown_length() < closer);
    page.press("-");
    assert!((page.shown_length() - closer).abs() <= 1);

    page.press(&format!("{MAIN_MODIFIER}-0"));
    assert_eq!(page.shown(), whole);
    page.click("Zoom in");
    page.click("Show the whole session");
    assert_eq!(page.shown(), whole);
}

#[gpui_kit::test]
async fn work_before_the_first_event_can_be_seen_and_reached(cx: &mut TestAppContext) {
    let main = main_thread(vec![call("a", "Read", second(90)..second(200))]);
    let work = second(20)..second(200);
    let main = made_up::working(main, std::slice::from_ref(&work));
    let mut page = Page::open(session(vec![main]), cx).await;
    assert_eq!(page.shown(), second(20)..second(200));
    page.click_at(page.place(second(30), 30.0));
    assert!(page.status().starts_with("Main thread."), "{}", page.status());

    page.zoom_by_wheel(page.place(second(150), 30.0), px(300.));
    page.scroll(page.place(second(150), 30.0), point(px(9000.), px(0.)));
    assert_eq!(page.shown().start, second(20));
    page.press(&format!("{MAIN_MODIFIER}-0"));
    assert_eq!(page.shown(), second(20)..second(200));
}

#[gpui_kit::test]
async fn dragging_moves_along_and_selects_nothing(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.click("Zoom in");
    page.click("Zoom in");
    let shown = page.shown();
    let from = page.place(second(42), 30.0);
    page.drag(from, from + point(px(-60.), px(0.)));
    assert!(page.shown().start > shown.start);
    assert_eq!(page.shown_length(), shown.end - shown.start);
    assert_eq!(page.selected_call(), None);

    page.drag(from, from + point(px(4000.), px(0.)));
    assert_eq!(page.shown().start, second(0));
}

#[gpui_kit::test]
async fn the_strip_zooms_by_its_handles_and_pans_by_its_middle(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let strip = page.read(|timeline| timeline.strip_bounds);
    let at = |share: f32| strip.origin + point(strip.size.width * share, strip.size.height / 2.);

    let beside = point(px(5.), px(0.));
    page.drag(at(0.0) + beside, at(0.5) + beside);
    let shares = |page: &Page| {
        let shares = page.read(|timeline| timeline.zoom.shares());
        [shares.start, shares.end].map(|share| (share * 100.0).round())
    };
    assert_eq!(shares(&page), [50.0, 100.0]);
    page.drag(at(1.0), at(0.75));
    assert_eq!(shares(&page), [50.0, 75.0]);
    page.drag(at(0.6), at(0.4));
    assert_eq!(shares(&page), [30.0, 55.0]);
    page.click_at(at(0.803));
    assert_eq!(shares(&page), [68.0, 93.0]);

    page.change(|timeline, cx| timeline.change_zoom(|zoom| zoom.zoom(1e9, 0.5), cx));
    let narrow = page.shown_length();
    let middle_of_frame = |page: &Page| {
        let shares = page.read(|timeline| timeline.zoom.shares());
        f64::midpoint(shares.start, shares.end) as f32
    };
    let middle = middle_of_frame(&page);
    page.drag(at(middle), at(middle - 0.4));
    assert_eq!(page.shown_length(), narrow);
    assert!((middle_of_frame(&page) - middle + 0.4).abs() < 0.001);
}

#[gpui_kit::test]
async fn a_call_from_outside_is_selected_and_shown_closely(cx: &mut TestAppContext) {
    let mut detail = many_subagents();
    let late = detail.threads[60].tool_calls[3].clone();
    let thread = detail.threads[60].thread.clone();
    detail.threads[60].unlisted_tool_calls = 5;
    let mut page = Page::open(detail, cx).await;
    let involved = Involved {
        thread: thread.clone(),
        id: late.id.clone(),
        occurred_at: late.started_at,
    };

    assert!(page.change(|timeline, cx| timeline.show(Selection::involved(Rule::SlowTool, &involved), cx)));
    assert_eq!(page.selected_call(), Some(late.id));
    assert!(page.shown().contains(&late.started_at));
    assert!(page.shown_length() <= 2 * MINUTE);
    let is_drawn = page.read(|timeline| {
        let lanes = &timeline.lanes;
        let place = timeline.layout.find_thread(&thread).unwrap();
        lanes.rows().any(|row| row.threads.contains(&place))
    });
    assert!(is_drawn, "its group has to be open");

    let gone = Selection::Call {
        thread: thread.clone(),
        id: "gone".to_owned(),
        started_at: late.started_at,
    };
    assert!(page.change(|timeline, cx| timeline.show(gone.clone(), cx)));
    assert!(page.status().starts_with("Tool call that isn't listed."));
    assert_eq!(page.read(|timeline| timeline.selection().cloned()), Some(gone.clone()));

    let nowhere = Selection::Thread(ThreadId::Subagent("nobody".to_owned()));
    assert!(!page.change(|timeline, cx| timeline.show(nowhere, cx)));
    assert_eq!(page.read(|timeline| timeline.selection().cloned()), Some(gone));
}

#[gpui_kit::test]
async fn a_message_from_outside_is_shown_by_its_time(cx: &mut TestAppContext) {
    let detail = afternoon();
    let size = detail.threads[0].context_over_time[40];
    let mut page = Page::open(detail, cx).await;
    let involved = Involved {
        thread: ThreadId::Main,
        id: "a-message".to_owned(),
        occurred_at: size.occurred_at,
    };
    page.change(|timeline, cx| timeline.show(Selection::involved(Rule::LowCacheHit, &involved), cx));
    let expected = format!("Context size: {}", lustrum_format::count(size.tokens));
    assert!(page.status().ends_with(&expected), "{}", page.status());

    page.focus_lanes();
    page.press("right");
    assert!(page.selected_call().is_some());
}

#[gpui_kit::test]
async fn a_newer_state_of_the_session_leaves_everything_where_it_is(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.click_at(page.place(second(33), 30.0));
    page.click("Zoom in");
    let shown = page.shown();
    page.told.borrow_mut().clear();

    let mut newer = small();
    let more = call("main-early", "Read", second(2)..second(3));
    newer.threads[0].tool_calls.insert(1, more);
    newer.ended_at = Some(second(300));
    page.change(|timeline, cx| timeline.set_session(Arc::new(newer), Some(second(300)), cx));
    assert_eq!(page.shown(), shown);
    assert_eq!(page.selected_call().as_deref(), Some("main-30"));
    assert!(page.status().starts_with("Read. Outcome: Failed"));
    assert!(page.told.borrow().is_empty());

    page.change(|timeline, cx| timeline.set_session(Arc::new(session(Vec::new())), None, cx));
    assert_eq!(*page.told.borrow(), [None]);
}

#[gpui_kit::test]
async fn resting_on_something_keeps_its_text_while_the_session_grows(cx: &mut TestAppContext) {
    let running = |seconds: i64| {
        let mut detail = small();
        let open = unfinished(call("open", "Bash", second(95)..second(95)));
        detail.threads[0].tool_calls.push(open);
        (Arc::new(detail), Some(second(seconds)))
    };
    let took = |page: &Page| {
        let (title, values) = page.read(|timeline| timeline.hover_text().unwrap());
        let took = values.iter().find(|(label, _)| label == "Took").unwrap();
        (title.to_string(), took.1.to_string())
    };
    let (detail, now) = running(110);
    let mut page = Page::open_at(Arc::unwrap_or_clone(detail), now, cx).await;
    page.point_at(page.place(second(105), 30.0));

    for seconds in [111, 112] {
        page.cx.executor().advance_clock(Duration::from_millis(200));
        let (detail, now) = running(seconds);
        page.change(|timeline, cx| timeline.set_session(detail, now, cx));
    }
    assert!(page.texts_on_hover());
    assert_eq!(took(&page), ("Bash".to_owned(), "17.0s so far".to_owned()));

    let mut detail = Arc::unwrap_or_clone(running(113).0);
    let early = call("early", "Read", second(1)..second(2));
    detail.threads[0].tool_calls.insert(0, early);
    page.change(|timeline, cx| timeline.set_session(Arc::new(detail), Some(second(113)), cx));
    assert!(page.texts_on_hover());
    assert_eq!(took(&page), ("Bash".to_owned(), "18.0s so far".to_owned()));

    let (detail, _) = running(0);
    page.change(|timeline, cx| timeline.set_session(detail, None, cx));
    page.rest();
    let text = page.read(|timeline| timeline.hover_text().map(|(title, _)| title.to_string()));
    assert_ne!(text.as_deref(), Some("Bash"));
}

#[gpui_kit::test]
async fn an_update_after_a_zoom_does_not_keep_the_text_away(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let on_call = page.place(second(33), 30.0);
    page.point_at(on_call);
    page.rest();
    page.zoom_by_wheel(on_call, px(100.));
    page.change(|timeline, cx| timeline.set_session(Arc::new(small()), None, cx));
    page.point_at(on_call + point(px(1.), px(0.)));
    page.rest();
    assert!(page.texts_on_hover());
}

#[gpui_kit::test]
async fn an_update_during_or_after_a_drag_opens_no_text(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.click("Zoom in");
    let from = page.place(second(53), 30.0);
    let beside = from + point(px(-60.), px(0.));
    let outside = beside + point(px(0.), px(400.));
    let update = |page: &mut Page| {
        page.change(|timeline, cx| timeline.set_session(Arc::new(small()), None, cx));
        page.rest();
    };
    page.point_at(from);
    page.cx.update(|window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(beside, Some(MouseButton::Left), cx);
    });
    update(&mut page);
    assert!(!page.texts_on_hover(), "while the button is held");

    page.cx.update(|window, cx| {
        window.pointer_move(outside, Some(MouseButton::Left), cx);
        window.pointer_up(outside, MouseButton::Left, cx);
        window.pointer_move(outside + point(px(3.), px(0.)), None, cx);
    });
    update(&mut page);
    assert!(!page.texts_on_hover(), "after letting go outside");
}

#[gpui_kit::test]
async fn a_drag_goes_on_while_the_session_grows_or_is_zoomed(cx: &mut TestAppContext) {
    let mut page = Page::open_at(small(), Some(second(100)), cx).await;
    page.click("Zoom in");
    let from = page.place(second(50), 30.0);
    let to = |by: f32| from + point(px(by), px(0.));
    page.cx.update(|window, cx| {
        window.pointer_move(from, None, cx);
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to(-20.), Some(MouseButton::Left), cx);
    });
    page.change(|timeline, cx| timeline.set_session(Arc::new(small()), Some(second(1000)), cx));
    page.change(|timeline, cx| timeline.zoom_by_step(2.0, cx));
    let closer = page.shown_length();
    page.cx
        .update(|window, cx| window.pointer_move(to(-25.), Some(MouseButton::Left), cx));
    page.draw();
    assert!((page.shown_length() - closer).abs() <= 1);
    assert!((page.place(second(50), 30.0).x - to(-25.).x).abs() < px(1.));

    page.cx
        .update(|window, cx| window.pointer_up(to(-25.), MouseButton::Left, cx));
    page.change(Timeline::fit);
    assert_eq!(page.shown().end, second(1000));
}

#[gpui_kit::test]
async fn one_more_subagent_does_not_rearrange_the_lanes(cx: &mut TestAppContext) {
    let with = |count: i64| {
        let subagents = (0..count).map(|number| {
            let start = AFTERNOON + number * MINUTE;
            let made_up = call(format!("call-{number}"), "Read", start..start + 10 * MINUTE);
            subagent(&number.to_string(), "Explore", vec![made_up])
        });
        let main = main_thread(vec![call("main", "Read", AFTERNOON..AFTERNOON + HOUR)]);
        session([main].into_iter().chain(subagents).collect())
    };
    let now = Some(AFTERNOON + HOUR);
    let mut page = Page::open_at(with(12), now, cx).await;
    page.click_at(page.place(AFTERNOON + 8 * MINUTE, 60.0 + 3.5 * 32.0));
    assert_eq!(page.selected_call().as_deref(), Some("call-3"));

    page.change(|timeline, cx| timeline.set_session(Arc::new(with(13)), now, cx));
    assert_eq!(page.selected_call().as_deref(), Some("call-3"));
    assert_eq!(page.read(|timeline| timeline.lanes.rows().count()), 14);
    assert_eq!(page.element("One lane each").checked(), Some(true));

    let page = Page::open_at(with(13), now, cx).await;
    assert_eq!(page.read(|timeline| timeline.lanes.rows().count()), 1);
}

#[gpui_kit::test]
async fn many_subagents_are_grouped_until_each_gets_a_lane(cx: &mut TestAppContext) {
    let mut page = Page::open(many_subagents(), cx).await;
    let group = page.element("general-purpose. Agents: 18.");
    assert_eq!(group.expanded(), Some(false));

    page.click("general-purpose. Agents: 18.");
    assert_eq!(page.element("general-purpose. Agents: 18.").expanded(), Some(true));
    let rows = page.read(|timeline| timeline.lanes.rows().count());
    assert!((2..18).contains(&(rows - 1)), "{rows}");

    page.click("One lane each");
    assert_eq!(page.read(|timeline| timeline.lanes.rows().count()), 61);
    page.click("By type");
    assert_eq!(page.read(|timeline| timeline.lanes.rows().count()), rows);
}

#[gpui_kit::test]
async fn a_group_opens_by_keyboard_and_by_a_click_on_what_is_drawn(cx: &mut TestAppContext) {
    let mut page = Page::open(many_subagents(), cx).await;
    page.focus_lanes();
    page.press("tab");
    page.press("enter");
    assert_eq!(page.element("general-purpose. Agents: 18.").expanded(), Some(true));
    page.press("enter");
    assert_eq!(page.element("general-purpose. Agents: 18.").expanded(), Some(false));

    let axis = page.read(|timeline| timeline.lanes_bounds);
    page.click_at(axis.origin + point(px(300.), px(80.)));
    assert_eq!(page.element("general-purpose. Agents: 18.").expanded(), Some(true));
}

#[gpui_kit::test]
async fn a_lane_far_down_is_scrolled_to(cx: &mut TestAppContext) {
    let mut page = Page::open(many_subagents(), cx).await;
    page.click("One lane each");
    let last = page.read(|timeline| timeline.layout.detail(60).unwrap().thread.clone());
    page.change(|timeline, cx| timeline.show(Selection::Thread(last), cx));
    let lanes = page.cx.update(|window, _| window.find("timeline-lanes").bounds());
    let ring = page.read(|timeline| {
        let heights = timeline.lanes.heights_of(&timeline.layout, 60).unwrap();
        timeline.lanes_bounds.top() + px(heights.start)..timeline.lanes_bounds.top() + px(heights.end)
    });
    assert!(
        ring.start >= lanes.top() && ring.end <= lanes.bottom() + px(0.5),
        "{ring:?} in {lanes:?}"
    );
}

#[gpui_kit::test]
async fn a_click_below_the_lanes_selects_none_that_is_out_of_sight(cx: &mut TestAppContext) {
    let mut page = Page::open(many_subagents(), cx).await;
    page.click("One lane each");
    page.focus_lanes();
    page.press("right");
    let selected = page.selected_call();
    assert!(selected.is_some());

    let lanes = page.cx.update(|window, _| window.find("timeline-lanes").bounds());
    let hidden = page.read(|timeline| {
        let mut rows = timeline.lanes.rows();
        let row = rows.find(|row| timeline.lanes_bounds.top() + px(row.top) > lanes.bottom() + px(8.));
        let thread = row.unwrap().threads[0];
        let start = timeline.layout.threads()[thread].time.as_ref().unwrap().start;
        (start + MINUTE, row.unwrap().middle())
    });
    page.click_at(page.place(hidden.0, hidden.1));
    assert_eq!(page.selected_call(), selected);
}

#[gpui_kit::test]
async fn fewer_lanes_than_before_are_never_scrolled_past(cx: &mut TestAppContext) {
    let mut page = Page::open(many_subagents(), cx).await;
    page.click("One lane each");
    page.change(|timeline, cx| {
        timeline.scroll_to(10_000.0);
        timeline.set_session(Arc::new(small()), None, cx);
    });
    assert_eq!(page.read(|timeline| timeline.scroll.offset().y), px(0.));
    assert_eq!(page.element("Main thread").bounds().size.height, px(lanes::MAIN_HEIGHT));
}

#[gpui_kit::test]
async fn few_subagents_need_no_switch(cx: &mut TestAppContext) {
    let mut page = Page::open(afternoon(), cx).await;
    let names = page.cx.update(|window, _| {
        let elements = window.elements().into_iter();
        elements
            .filter_map(|element| element.label().map(str::to_owned))
            .collect::<Vec<_>>()
    });
    assert!(!names.contains(&"By type".to_owned()));
}

#[gpui_kit::test]
async fn resting_on_a_call_shows_its_numbers(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let on_call = page.place(second(33), 30.0);
    page.point_at(on_call);
    assert!(!page.texts_on_hover());

    page.rest();
    assert!(page.texts_on_hover());
    let text = page.read(|timeline| timeline.hover_text().unwrap());
    assert_eq!(text.0, "Read");
    assert_eq!(text.1[0], ("Outcome".into(), "Failed".into()));

    let nowhere = page.place(second(57), 200.0);
    page.point_at(nowhere);
    assert!(!page.texts_on_hover());
}

#[gpui_kit::test]
async fn hover_text_does_not_outlast_a_time_in_which_the_timeline_was_hidden(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let on_call = page.place(second(33), 30.0);
    page.point_at(on_call);
    page.rest();
    assert!(page.texts_on_hover());

    page.change_page(|holder| holder.is_hidden = true);
    page.point_at(point(px(1.), px(1.)));
    page.change_page(|holder| holder.is_hidden = false);
    page.rest();
    assert!(!page.texts_on_hover());

    page.point_at(on_call);
    page.rest();
    assert!(page.texts_on_hover());
}

#[gpui_kit::test]
async fn tab_scrolls_the_lanes_and_the_labels_of_groups_into_view(cx: &mut TestAppContext) {
    let mut page = Page::open(many_subagents(), cx).await;
    page.change_page(|holder| holder.space = px(1500.));
    let groups = page.read(|timeline| {
        let groups = timeline.layout.groups().iter();
        groups
            .map(|group| Details::of_group(group).sentence())
            .collect::<Vec<_>>()
    });
    let is_in_lanes = |page: &mut Page| {
        let focus = page.read(|timeline| timeline.lanes_focus.clone());
        page.cx.update(|window, cx| focus.contains_focused(window, cx))
    };
    while !is_in_lanes(&mut page) {
        page.press("tab");
    }
    let lanes = "Timeline from".to_owned();
    for name in [lanes].iter().chain(&groups) {
        assert!(is_in_lanes(&mut page));
        let bounds = page.element(name).bounds();
        let height = page.cx.update(|window, _| window.viewport_size().height);
        assert!(
            bounds.top() >= px(0.) && bounds.bottom() <= height,
            "{name}: {bounds:?}"
        );
        page.change_page(|holder| holder.scroll.set_offset(Point::default()));
        page.press("tab");
    }
    assert!(!is_in_lanes(&mut page));
}

#[gpui_kit::test]
async fn a_click_with_an_unsteady_hand_leaves_the_pointer_on_the_call(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let on_call = page.place(second(33), 30.0);
    page.point_at(on_call);
    page.drag(on_call, on_call + point(px(1.), px(1.)));
    assert_eq!(page.selected_call().as_deref(), Some("main-30"));
    page.draw();
    assert!(page.read(|timeline| timeline.hover.target().is_some()));
}

#[gpui_kit::test]
async fn a_closed_group_says_how_many_are_at_work_where_the_pointer_is(cx: &mut TestAppContext) {
    let mut page = Page::open(many_subagents(), cx).await;
    let from = page.read(|timeline| {
        let group = &timeline.layout.groups()[0];
        let first = group.threads[0];
        timeline.layout.threads()[first].time.as_ref().unwrap().start
    });
    let at = |page: &Page, minutes: i64| page.place(from + minutes * MINUTE, 80.0);
    let before = at(&page, -10);
    page.point_at(before);
    page.rest();
    assert!(page.texts_on_hover());
    let at_work = |page: &Page| page.read(|timeline| timeline.hover_text().unwrap().1[0].1.to_string());
    assert!(at_work(&page).starts_with("0 of 18 at "), "{}", at_work(&page));

    let during = at(&page, 1);
    page.point_at(during);
    assert!(page.texts_on_hover());
    assert!(at_work(&page).starts_with("1 of 18 at "), "{}", at_work(&page));
}

#[gpui_kit::test]
async fn letting_go_outside_ends_a_drag(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.click("Zoom in");
    let from = page.place(second(42), 30.0);
    page.cx.update(|window, cx| {
        window.pointer_move(from, None, cx);
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(from + point(px(-20.), px(0.)), Some(MouseButton::Left), cx);
        window.pointer_move(from + point(px(-20.), px(2000.)), None, cx);
    });
    page.draw();
    let shown = page.shown();
    page.cx.update(|window, cx| window.pointer_move(from, None, cx));
    page.draw();
    assert_eq!(page.shown(), shown);
}

#[gpui_kit::test]
async fn every_control_has_a_name_and_the_lanes_say_what_is_selected(cx: &mut TestAppContext) {
    for detail in [small(), many_subagents()] {
        let mut page = Page::open(detail, cx).await;
        page.focus_lanes();
        page.press("right");
        let (buttons, lanes) = page.cx.update(|window, _| {
            (
                window.find_all_by_role(Role::Button),
                window.find("timeline-lanes").label().unwrap_or_default().to_owned(),
            )
        });
        assert!(buttons.len() > 5);
        assert!(
            buttons
                .iter()
                .all(|button| button.label().is_some_and(|name| !name.is_empty()))
        );
        assert!(
            lanes.starts_with("Timeline from ") && lanes.contains(". Selected: "),
            "{lanes}"
        );
    }
}

#[gpui_kit::test]
async fn escape_is_left_to_the_page_when_nothing_is_selected(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.focus_lanes();
    let has_gone_back = Rc::new(RefCell::new(0));
    let going_back = has_gone_back.clone();
    page.cx.update(|_, cx| {
        cx.on_action(move |_: &crate::navigation::GoBack, _| *going_back.borrow_mut() += 1);
    });
    page.press("right");
    assert_eq!(*has_gone_back.borrow(), 0);
    assert!(page.selected_call().is_some());
    page.press("escape");
    assert_eq!(page.selected_call(), None);
    assert_eq!(*has_gone_back.borrow(), 0);
    page.press("escape");
    assert_eq!(*has_gone_back.borrow(), 1);
}

#[gpui_kit::test]
async fn the_keys_work_while_something_else_on_the_page_has_the_focus(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let call = Selection::Call {
        thread: ThreadId::Main,
        id: "main-30".to_owned(),
        started_at: second(30),
    };
    page.click("Zoom in");
    page.change(|timeline, cx| timeline.show(call, cx));
    let elsewhere = page.elsewhere.clone();
    page.cx.update(|window, cx| elsewhere.focus(window, cx));
    page.draw();
    assert!(!page.read(|timeline| timeline.zoom.is_whole()));

    page.press(&format!("{MAIN_MODIFIER}-0"));
    assert!(page.read(|timeline| timeline.zoom.is_whole()));
    assert!(page.selected_call().is_some());
    page.press("escape");
    assert_eq!(page.selected_call(), None);
}

#[gpui_kit::test]
async fn the_label_of_a_group_drops_a_word_before_a_number(cx: &mut TestAppContext) {
    for (active_ms, has_room) in [(0, true), ((99 * HOUR + 59 * MINUTE) as u64, false)] {
        let mut detail = many_subagents();
        for thread in &mut detail.threads[1..] {
            thread.subagent_type = Some("Explore".to_owned());
            thread.active_ms = 0;
        }
        detail.threads[1].active_ms = active_ms;
        let mut page = Page::open(detail, cx).await;
        let label = page.element("Explore. Agents: 60.").bounds();
        let [agents, combined, failed] =
            ["agents", "combined", "failed"].map(|id| page.cx.update(|window, _| window.find((id, 0_usize)).bounds()));
        assert!(agents.right() < label.right());
        assert_eq!(combined.top() == agents.top(), has_room);
        assert!(!has_room || combined.right() <= label.right());
        assert!(failed.top() >= agents.bottom() && failed.bottom() <= label.bottom());
    }
}

#[gpui_kit::test]
async fn the_lanes_show_the_keyboard_focus(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    let shows_ring = |page: &mut Page| {
        page.cx.update(|window, cx| {
            let ring = cx.colours().accent;
            window.painted_quads().iter().any(|quad| quad.border_color == ring)
        })
    };
    page.click_at(page.place(second(17), 30.0));
    page.press("escape");
    assert!(!page.read(|timeline| timeline.selection().is_some()));
    page.focus_lanes();
    assert!(shows_ring(&mut page));
}

#[gpui_kit::test]
async fn light_and_dark_each_draw_with_their_own_colours(cx: &mut TestAppContext) {
    let mut page = Page::open(small(), cx).await;
    page.click_at(page.place(second(33), 30.0));
    for (mode, colours) in [(ThemeMode::Light, &LIGHT), (ThemeMode::Dark, &DARK)] {
        page.cx.update(|_, cx| Theme::change(mode, None, cx));
        page.draw();
        let quads = page.cx.update(|window, _| window.painted_quads());
        for colour in [
            colours.others,
            colours.failure_mark,
            colours.slate,
            colours.text,
            colours.track,
        ] {
            assert!(
                quads.iter().any(|quad| quad.background == colour.into()),
                "{mode:?}: {colour:?}"
            );
        }
        assert!(quads.iter().any(|quad| quad.border_color == colours.accent));
    }
}

#[gpui_kit::test]
async fn the_key_explains_signs_for_denied_and_unfinished_calls_only_if_there_are_any(cx: &mut TestAppContext) {
    let denied = ToolCallDetail {
        outcome: Some(Outcome::Denied),
        ..call("denied", "Bash", AFTERNOON..AFTERNOON)
    };
    let open = unfinished(call("open", "Bash", AFTERNOON..AFTERNOON));
    for (calls, are_there) in [(vec![denied, open], true), (Vec::new(), false)] {
        let mut page = Page::open(session(vec![main_thread(calls)]), cx).await;
        let strip = page.read(|timeline| timeline.strip_bounds);
        let signs = page.cx.update(|window, cx| {
            let slate = cx.colours().slate;
            let scale = window.scale_factor();
            let mut key = window.painted_quads();
            key.retain(|quad| quad.bounds.origin.y < strip.top().scale(scale));
            let denied = key.iter().any(|quad| quad.border_color == slate);
            let unfinished = key
                .iter()
                .any(|quad| quad.background == slate.into() && quad.bounds.size.width == px(2.).scale(scale));
            (denied, unfinished)
        });
        assert_eq!(signs, (are_there, are_there));
    }
}

#[gpui_kit::test]
async fn calls_that_are_not_listed_are_noted_only_if_there_are_any(cx: &mut TestAppContext) {
    for unlisted in [0, 5] {
        let main = ThreadDetail {
            unlisted_tool_calls: unlisted,
            ..main_thread(vec![call("a", "Read", AFTERNOON..AFTERNOON + MINUTE)])
        };
        let mut page = Page::open(session(vec![main]), cx).await;
        let lanes = page.read(|timeline| timeline.lanes_bounds);
        page.point_at(point(lanes.left() - px(180.), lanes.top() - px(20.)));
        page.rest();
        let is_noted = page
            .cx
            .update(|window, _| !window.find_all_by_role(Role::Tooltip).is_empty());
        assert_eq!(is_noted, unlisted > 0);
    }
}

#[gpui_kit::test]
async fn odd_sessions_can_be_looked_at_from_everywhere(cx: &mut TestAppContext) {
    let at_once = |count: i64| (0..count).map(|number| call(number.to_string(), "Read", AFTERNOON..AFTERNOON));
    let days = [0, 1, 40, 41, 100].map(|hours| {
        let start = AFTERNOON + hours * HOUR;
        call(hours.to_string(), "Bash", start..start + MINUTE)
    });
    let denied = ToolCallDetail {
        outcome: Some(Outcome::Denied),
        ..call("denied", "Bash", AFTERNOON..AFTERNOON + HOUR)
    };
    let odd = [
        (session(Vec::new()), None),
        (session(vec![thread(ThreadId::Main)]), None),
        (session(vec![thread(ThreadId::Subagent("one".to_owned()))]), None),
        (session(vec![main_thread(at_once(500).collect())]), None),
        (session(vec![main_thread(days.to_vec())]), None),
        (session(vec![main_thread(vec![denied])]), None),
        (
            session(vec![main_thread(vec![unfinished(call(
                "open",
                "Bash",
                AFTERNOON..AFTERNOON,
            ))])]),
            Some(AFTERNOON + HOUR),
        ),
        (many_subagents(), None),
    ];
    for (detail, now) in odd {
        let mut page = Page::open_at(detail, now, cx).await;
        page.focus_lanes();
        page.press_all("right down up left end home enter enter + + + shift-right shift-left - escape down");
        let lanes = page.read(|timeline| timeline.lanes_bounds);
        for share in [0.0, 0.3, 0.999] {
            page.click_at(lanes.origin + point(lanes.size.width * share, px(30.)));
        }
        page.zoom_by_wheel(lanes.origin + point(px(200.), px(20.)), px(5000.));
        page.press(&format!("{MAIN_MODIFIER}-0"));
        assert!(page.read(|timeline| timeline.zoom.is_whole()));
    }
}
