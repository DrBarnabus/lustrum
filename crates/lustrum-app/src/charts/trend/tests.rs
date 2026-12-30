//! The charts in a window, with a mouse and a keyboard.

use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui_kit::{
    AppContext, Context, Entity, IntoElement, MouseButton, ParentElement, Pixels, Point, Render, Role, Styled,
    Subscription, TestAppContext, VisualTestContext, Window, WindowOptions, div, point, px,
    test::{TestEventExt, TestWindowExt},
};
use lustrum_model::{BucketSize, Timestamp};

use super::super::{
    Calls, CallsOverTime, Chart, Clicked, Compaction, CompactionsOverTime, InSession, LineOverTime, Share, TimeFrame,
    testing::{compaction, days},
    view::Figure,
};
use crate::{data::Slice, ui::ActiveColours};

const HOUR: Timestamp = 3_600_000;
/// Tuesday 29 December 2026.
const TODAY: Timestamp = 1_798_502_400_000;

struct Holder<F: Figure> {
    chart: Entity<Chart<F>>,
    _subscription: Subscription,
}

impl<F: Figure> Render for Holder<F> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Less high than the chart would be, which then gives way.
        div().p(px(24.)).child(
            div()
                .flex()
                .flex_col()
                .w(px(357.))
                .h(px(140.))
                .child(self.chart.clone()),
        )
    }
}

struct Page<F: Figure> {
    chart: Entity<Chart<F>>,
    told: Rc<RefCell<Vec<F::Click>>>,
    cx: VisualTestContext,
}

impl<F: Figure<Click: Clone>> Page<F> {
    async fn open(figure: F, scale_factor: f32, cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        let told = Rc::new(RefCell::new(Vec::new()));
        let telling = told.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| {
                let chart = cx.new(|cx| Chart::new(figure, cx));
                let subscription = cx.subscribe(&chart, move |_, Clicked(click): &Clicked<F::Click>, _| {
                    telling.borrow_mut().push(click.clone());
                });
                cx.new(|_| Holder {
                    chart,
                    _subscription: subscription,
                })
            })
        });
        let (window, holder) = opening.await.expect("the window opens");
        let cx = VisualTestContext::from_window(window, cx);
        cx.simulate_scale_factor_change(scale_factor);
        let mut page = Self {
            chart: holder.read_with(&cx, |holder, _| holder.chart.clone()),
            told,
            cx,
        };
        page.draw();
        page
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.render_frame(cx));
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.cx.update(|window, cx| window.press(key, cx));
            self.draw();
        }
    }

    fn set(&mut self, figure: F) {
        self.chart
            .update(&mut self.cx, |chart, cx| chart.set_figure(figure, cx));
        self.draw();
    }

    /// The left top corner of a mark.
    fn at(&self, name: &str) -> Point<Pixels> {
        self.chart
            .read_with(&self.cx, |chart, _| chart.place_of(name))
            .unwrap_or_else(|| panic!("nothing is called {name}"))
    }

    fn point_at(&mut self, at: Point<Pixels>) {
        self.cx.update(|window, cx| window.pointer_move(at, None, cx));
        self.draw();
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.draw();
    }

    fn button(&mut self, at: Point<Pixels>, is_down: bool) {
        self.cx.update(|window, cx| {
            if is_down {
                window.pointer_down(at, MouseButton::Left, cx);
            } else {
                window.pointer_up(at, MouseButton::Left, cx);
            }
        });
        self.draw();
    }

    fn click_at(&mut self, at: Point<Pixels>) {
        self.button(at, true);
        self.button(at, false);
    }

    fn explained(&self) -> Option<String> {
        self.chart.read_with(&self.cx, |chart, _| chart.explained_name())
    }

    /// The name of what has the focus, and whether it can be clicked.
    fn focused(&mut self) -> Option<(String, bool)> {
        let id = self.chart.read_with(&self.cx, |chart, _| chart.figure().chart_id());
        self.cx.update(|window, _| {
            let chart = window.within(id);
            let of_role = |role| {
                let marks = chart.find_all_by_role(role);
                marks.into_iter().next().and_then(|mark| Some(mark.label()?.to_owned()))
            };
            let button = of_role(Role::Button).map(|name| (name, true));
            button.or_else(|| of_role(Role::Label).map(|name| (name, false)))
        })
    }

    fn shows_ring(&mut self) -> bool {
        self.cx.update(|window, cx| {
            let ring = cx.colours().accent;
            let quads = window.painted_quads();
            quads
                .iter()
                .any(|quad| quad.border_color == ring && quad.border_widths.top.0 > 0.0)
        })
    }

    fn told(&self) -> Vec<F::Click> {
        self.told.take()
    }
}

fn failures(failed: &[Option<u64>]) -> LineOverTime {
    let (frame, starts) = days(failed.len() as i64);
    let calls = failed.iter().map(|failed| Share {
        part: failed.unwrap_or(0),
        whole: if failed.is_some() { 100 } else { 0 },
    });
    LineOverTime::failure_rate(&frame, starts.zip(calls)).unwrap()
}

/// Each by its ID, its hour of today and its size.
fn compactions(each: &[(&str, i64, u64)]) -> CompactionsOverTime {
    let (frame, starts) = days(1);
    let each: Vec<_> = each
        .iter()
        .map(|(id, hour, tokens)| Compaction {
            session_title: Some((*id).to_owned()),
            ..compaction(id, TODAY + hour * HOUR, *tokens)
        })
        .collect();
    CompactionsOverTime::new(&frame, starts, each.len() as u64, each).unwrap()
}

fn name_of(id: &str, hour: i64, size: &str) -> String {
    format!("29 Dec, {hour:02}:00, {size} to 27K, automatic, {id}, Main thread")
}

#[gpui_kit::test]
async fn a_dot_is_explained_and_clicked_at_every_scale_of_the_screen(cx: &mut TestAppContext) {
    for scale_factor in [1.0, 1.25, 1.5, 2.0] {
        let figure = compactions(&[("one", 2, 300_000), ("two", 3, 300_000), ("three", 20, 100_000)]);
        let mut page = Page::open(figure, scale_factor, cx).await;
        for (id, hour, size) in [("one", 2, "300K"), ("two", 3, "300K"), ("three", 20, "100K")] {
            let name = name_of(id, hour, size);
            let middle = page.at(&name) + point(px(4.), px(4.));
            page.point_at(middle);
            assert_eq!(page.explained().as_ref(), Some(&name), "at {scale_factor}");
            page.click_at(middle);
            let told = page.told();
            let [InSession { at, .. }] = told.as_slice() else {
                panic!("one click at {scale_factor}: {told:?}");
            };
            assert!(
                format!("{at:?}").contains(&format!("{id:?}")),
                "{at:?} at {scale_factor}"
            );
        }
        let far_from_all = page.at(&name_of("three", 20, "100K")) - point(px(60.), px(0.));
        page.point_at(far_from_all);
        page.click_at(far_from_all);
        assert_eq!((page.explained(), page.told()), (None, Vec::new()));
    }
}

#[gpui_kit::test]
async fn the_arrows_reach_each_dot_even_if_others_cover_it(cx: &mut TestAppContext) {
    let same_place = [("a", 5, 200_000), ("b", 5, 200_000), ("c", 5, 200_000)];
    let mut page = Page::open(compactions(&same_place), 1.0, cx).await;
    page.press("tab");
    assert!(page.shows_ring());
    for (key, id) in [
        ("end", "c"),
        ("left", "b"),
        ("left", "a"),
        ("left", "a"),
        ("right", "b"),
    ] {
        page.press(key);
        assert_eq!(page.focused(), Some((name_of(id, 5, "200K"), true)), "{key}");
        assert_eq!(page.explained(), Some(name_of(id, 5, "200K")), "{key}");
    }
    page.press("enter");
    assert_eq!(page.told().len(), 1);
}

#[gpui_kit::test]
async fn what_is_pointed_at_pressed_or_focused_stays_when_others_come_and_go(cx: &mut TestAppContext) {
    let mut page = Page::open(compactions(&[("a", 2, 200_000), ("b", 10, 200_000)]), 1.0, cx).await;
    page.press("tab");
    let focused = Some((name_of("b", 10, "200K"), true));
    assert_eq!(page.focused(), focused);

    let on_b = page.at(&name_of("b", 10, "200K")) + point(px(4.), px(4.));
    page.point_at(on_b);
    page.button(on_b, true);
    page.set(compactions(&[
        ("new", 1, 100_000),
        ("b", 10, 200_000),
        ("c", 11, 200_000),
    ]));
    assert_eq!(page.explained(), Some(name_of("b", 10, "200K")));
    page.button(on_b, false);
    let told = page.told();
    assert!(
        told.len() == 1 && format!("{:?}", told[0].at).contains("\"b\""),
        "{told:?}"
    );
    assert_eq!(page.focused(), focused);

    page.set(compactions(&[("new", 1, 100_000), ("c", 11, 200_000)]));
    assert_eq!(page.focused(), Some((name_of("c", 11, "200K"), true)));
    assert_ne!(page.explained(), Some(name_of("b", 10, "200K")));
}

#[gpui_kit::test]
async fn a_gap_in_a_line_can_be_reached_but_not_clicked(cx: &mut TestAppContext) {
    for scale_factor in [1.0, 1.25, 1.5] {
        let mut page = Page::open(failures(&[Some(1), None, Some(3)]), scale_factor, cx).await;
        page.press("tab");
        for (key, name, is_button) in [
            ("home", "Sunday 27 December, 1 of 100 tool calls failed, 1.0%", true),
            ("right", "Monday 28 December, no finished tool calls", false),
            ("enter", "Monday 28 December, no finished tool calls", false),
        ] {
            page.press(key);
            assert_eq!(page.focused(), Some((name.to_owned(), is_button)), "{key}");
            assert!(page.shows_ring());
        }
        page.click_at(page.at("Monday 28 December, no finished tool calls") - point(px(0.), px(30.)));
        assert_eq!(page.told(), []);

        page.click_at(page.at("Sunday 27 December, 1 of 100 tool calls failed, 1.0%") + point(px(20.), px(-20.)));
        let told = page.told();
        let [Slice { dates: Some(dates), .. }] = told.as_slice() else {
            panic!("one click: {told:?}");
        };
        assert_eq!((dates.first.day(), dates.last.day()), (27, 27));
    }
}

#[gpui_kit::test]
async fn new_values_leave_the_focus_on_the_same_day(cx: &mut TestAppContext) {
    let mut page = Page::open(failures(&[Some(1), Some(2), Some(3)]), 1.0, cx).await;
    page.press("tab left");
    page.set(failures(&[Some(7), Some(1), Some(5), Some(3)]));
    assert_eq!(
        page.focused(),
        Some(("Monday 28 December, 5 of 100 tool calls failed, 5.0%".to_owned(), true))
    );
    page.press("home");
    page.set(failures(&[Some(5), Some(3)]));
    assert_eq!(
        page.focused(),
        Some(("Monday 28 December, 5 of 100 tool calls failed, 5.0%".to_owned(), true))
    );
}

#[gpui_kit::test]
async fn a_click_on_a_day_leaves_the_focus_on_an_hour_that_can_be_clicked(cx: &mut TestAppContext) {
    let calls = |all| Calls { all, failed: 0 };
    let (frame, starts) = days(2);
    let of_days = CallsOverTime::new("Bash", &frame, starts.zip([calls(4), calls(5)])).unwrap();
    let mut page = Page::open(of_days, 1.0, cx).await;
    page.press("tab enter");
    let told = page.told();
    let [today] = told.as_slice() else {
        panic!("one click: {told:?}");
    };

    let narrowed = TimeFrame {
        filter: today.within(&frame.filter).unwrap(),
        period: today.dates,
        bucket_size: BucketSize::Hour,
        ..frame
    };
    let hours = (0..24).map(|hour| (TODAY + hour * HOUR, calls(if hour == 9 { 5 } else { 0 })));
    page.set(CallsOverTime::new("Bash", &narrowed, hours).unwrap());
    let nine = "Tuesday 29 December, 09:00 to 10:00, 5 calls";
    assert_eq!(page.focused(), Some((nine.to_owned(), true)));
    page.press("enter");
    let told = page.told();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].hours, [9.try_into().unwrap()]);
}
