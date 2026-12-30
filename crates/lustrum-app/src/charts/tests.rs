use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui_kit::{
    AppContext, Context, Entity, InputEvent, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render,
    Role, ScrollDelta, ScrollEvent, ScrollHandle, Styled, Subscription, TestAppContext, VisualTestContext, Window,
    WindowOptions,
    component::{Theme, ThemeMode},
    div, point, px,
    test::{TestEventExt, TestQueryExt, TestWindowExt},
};
use jiff::{civil::Date, tz::TimeZone};
use lustrum_model::{
    ActivityHeatmap, BucketSize, ConcurrentSessions, Cost, CostBucket, CostSeries, CostStack, Filter, Group, Overview,
    OverviewRequest, Period, SessionPeak, StackBy, Timestamp, Weekday,
};

use super::{
    picture::{Picture, testing::canvas},
    testing::{overview, request},
    view::Figure,
    *,
};
use crate::{
    data::Slice,
    data_colours::ColourPlaces,
    ui::{
        ActiveColours,
        drawing::{LINE_HEIGHT, Shape},
        scroll_area,
    },
};

const DAY: Timestamp = 86_400_000;
/// Monday 28 December 2026.
const MONDAY: Timestamp = 1_798_416_000_000;
const NOW: Timestamp = MONDAY + 3 * DAY / 2;

fn dollars(dollars: u64) -> Cost {
    Cost {
        nanodollars: Some(dollars * 1_000_000_000),
        unpriced_tokens: 0,
    }
}

fn period(first: Timestamp, days: usize) -> Period {
    let date = |at| {
        let moment = jiff::Timestamp::from_millisecond(at).unwrap();
        TimeZone::UTC.to_datetime(moment).date()
    };
    Period {
        first: date(first),
        last: date(first + (days as Timestamp - 1) * DAY),
    }
}

fn cost_from(first: Timestamp, opus: &[u64], haiku: &[u64]) -> CostOverTime {
    let starts = (0..opus.len()).map(|day| first + day as Timestamp * DAY);
    let buckets = starts.zip(opus.iter().zip(haiku));
    let stack = |name: &str, costs: &[u64]| CostStack {
        group: Group::Model(Some(name.to_owned())),
        costs: costs.iter().copied().map(dollars).collect(),
    };
    let series = CostSeries {
        bucket_size: BucketSize::Day,
        buckets: buckets
            .map(|(starts_at, (opus, haiku))| CostBucket {
                starts_at,
                cost: dollars(opus + haiku),
            })
            .collect(),
        stacks: vec![stack("opus", opus), stack("haiku", haiku)],
    };
    let overview = Overview {
        period: Some(period(first, opus.len())),
        cost_over_time: series,
        ..overview()
    };
    let models = ["opus", "haiku"].map(|name| (Group::Model(Some(name.to_owned())), Cost::ZERO));
    let mut places = ColourPlaces::default();
    places.renew(models);
    CostOverTime::new(&request(NOW), &overview, &places).unwrap()
}

fn cost() -> CostOverTime {
    cost_from(MONDAY - DAY, &[40, 0, 20], &[40, 30, 0])
}

fn activity(filter: Filter) -> ActivityByHour {
    let mut activity = ActivityHeatmap::default();
    activity.active_ms[1][14] = 3_600_000;
    let request = OverviewRequest { filter, ..request(NOW) };
    let overview = Overview { activity, ..overview() };
    ActivityByHour::new(&request, &overview)
}

fn sessions() -> SessionsAtOnce {
    sessions_from(MONDAY - DAY, &[2, 0, 1])
}

fn sessions_from(first: Timestamp, peaks: &[u64]) -> SessionsAtOnce {
    let days = period(first, peaks.len());
    let peaks = peaks.iter().zip(0..).map(|(sessions, day)| SessionPeak {
        starts_at: first + day * DAY,
        sessions: *sessions,
    });
    let sessions = ConcurrentSessions {
        bucket_size: BucketSize::Day,
        peaks: peaks.collect(),
    };
    let overview = Overview {
        period: Some(days),
        concurrent_sessions: sessions,
        ..overview()
    };
    SessionsAtOnce::new(&request(NOW), &overview).unwrap()
}

struct Holder {
    cost: Entity<Chart<CostOverTime>>,
    activity: Entity<Chart<ActivityByHour>>,
    sessions: Entity<Chart<SessionsAtOnce>>,
    width: Pixels,
    is_hidden: bool,
    space: Pixels,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 3],
}

impl Render for Holder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_hidden {
            return div().into_any_element();
        }
        let page = div()
            .id("page")
            .child(div().h(self.space))
            .child(cost_legend(&self.cost))
            .child(div().w(self.width).child(self.cost.clone()))
            .child(div().w(self.width).child(self.activity.clone()))
            .child(div().w(self.width).child(self.sessions.clone()))
            .child(heatmap_legend(&self.activity, cx))
            .child(div().h(px(2000.)));
        scroll_area(&self.scroll, page).into_any_element()
    }
}

struct Page {
    holder: Entity<Holder>,
    told: Rc<RefCell<Vec<Slice>>>,
    cx: VisualTestContext,
}

impl Page {
    async fn open(cx: &mut TestAppContext) -> Self {
        Self::open_with(cost(), cx).await
    }

    async fn open_with(cost: CostOverTime, cx: &mut TestAppContext) -> Self {
        cx.update(crate::init);
        let told = Rc::new(RefCell::new(Vec::new()));
        let telling = told.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| {
                let cost = cx.new(|cx| Chart::new(cost, cx));
                let activity = cx.new(|cx| Chart::new(activity(request(NOW).filter), cx));
                let sessions = cx.new(|cx| Chart::new(sessions(), cx));
                let tell = move |Clicked(slice): &Clicked| telling.borrow_mut().push(slice.clone());
                let subscriptions = [
                    cx.subscribe(&cost, {
                        let tell = tell.clone();
                        move |_, clicked, _| tell(clicked)
                    }),
                    cx.subscribe(&activity, {
                        let tell = tell.clone();
                        move |_, clicked, _| tell(clicked)
                    }),
                    cx.subscribe(&sessions, move |_, clicked, _| tell(clicked)),
                ];
                cx.new(|_| Holder {
                    cost,
                    activity,
                    sessions,
                    width: px(640.),
                    is_hidden: false,
                    space: px(0.),
                    scroll: ScrollHandle::new(),
                    _subscriptions: subscriptions,
                })
            })
        });
        let (window, holder) = opening.await.expect("the window opens");
        let mut page = Self {
            holder,
            told,
            cx: VisualTestContext::from_window(window, cx),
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

    fn cost(&self) -> Entity<Chart<CostOverTime>> {
        self.holder.read_with(&self.cx, |holder, _| holder.cost.clone())
    }

    fn place<F: Figure>(&self, chart: &Entity<Chart<F>>, name: &str) -> Point<Pixels> {
        chart
            .read_with(&self.cx, |chart, _| chart.place_of(name))
            .unwrap_or_else(|| panic!("nothing is called {name}"))
    }

    fn cost_at(&self, name: &str) -> Point<Pixels> {
        self.place(&self.cost(), name)
    }

    fn click_at(&mut self, at: Point<Pixels>) {
        self.cx.update(|window, cx| window.drag(at, at, cx));
        self.draw();
    }

    fn point_at(&mut self, at: Point<Pixels>) {
        self.cx.update(|window, cx| window.pointer_move(at, None, cx));
        self.draw();
    }

    fn scroll(&mut self, at: Point<Pixels>, by: f32) {
        self.cx.update(|window, cx| {
            let event = ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.), px(by))),
                ..ScrollEvent::default()
            };
            window.dispatch_event(event.to_platform_input(), cx);
        });
        self.draw();
        self.draw();
    }

    fn scrolled(&self) -> Pixels {
        -self.holder.read_with(&self.cx, |holder, _| holder.scroll.offset().y)
    }

    fn change(&mut self, change: impl FnOnce(&mut Holder)) {
        self.holder.update(&mut self.cx, |holder, cx| {
            change(holder);
            cx.notify();
        });
        self.draw();
    }

    fn rest(&mut self) {
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.draw();
    }

    fn explained(&self) -> Option<String> {
        self.cost().read_with(&self.cx, |chart, _| chart.explained_name())
    }

    fn focused_mark(&mut self) -> Option<String> {
        self.cx.update(|window, _| {
            let charts = ["cost-over-time", "activity-by-hour", "sessions-at-once"];
            let marks = charts
                .into_iter()
                .flat_map(|chart| window.within(chart).find_all_by_role(Role::Button));
            let names: Vec<_> = marks.map(|mark| mark.label().unwrap_or_default().to_owned()).collect();
            assert!(names.len() < 2, "{names:?}");
            names.into_iter().next()
        })
    }

    fn set_cost(&mut self, figure: CostOverTime) {
        self.cost()
            .update(&mut self.cx, |chart, cx| chart.set_figure(figure, cx));
        self.draw();
    }

    fn told(&self) -> Vec<Slice> {
        self.told.take()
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
}

fn day(day: i8) -> Option<Period> {
    let date = Date::constant(2026, 12, day);
    Some(Period {
        first: date,
        last: date,
    })
}

fn below(at: Point<Pixels>, by: f32) -> Point<Pixels> {
    at + point(px(2.), px(by))
}

#[gpui_kit::test]
async fn a_click_tells_what_slice_it_was_on(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.click_at(below(page.cost_at("Sunday 27 December, opus, $40.00"), 3.0));
    let of_part = Slice {
        dates: day(27),
        models: vec![Some("opus".to_owned())],
        ..Slice::default()
    };
    assert_eq!(page.told(), [of_part]);

    page.click_at(below(page.cost_at("Monday 28 December, $30.00"), -30.0));
    let of_bar = Slice {
        dates: day(28),
        ..Slice::default()
    };
    assert_eq!(page.told(), std::slice::from_ref(&of_bar));

    let (activity, sessions) = page
        .holder
        .read_with(&page.cx, |holder, _| (holder.activity.clone(), holder.sessions.clone()));
    page.click_at(below(
        page.place(&activity, "Tuesdays, 14:00 to 15:00, 1h 0m of active time"),
        2.0,
    ));
    let of_cell = Slice {
        weekdays: vec![Weekday::Tuesday],
        hours: vec![14.try_into().unwrap()],
        ..Slice::default()
    };
    assert_eq!(page.told(), [of_cell]);

    page.click_at(below(page.place(&sessions, "Monday 28 December, no sessions"), -5.0));
    assert_eq!(page.told(), [of_bar]);
}

#[gpui_kit::test]
async fn an_entry_of_the_legend_is_everything_of_a_model(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let of_haiku = Slice {
        models: vec![Some("haiku".to_owned())],
        ..Slice::default()
    };
    let centre = page
        .cx
        .update(|window, _| window.find_by_label("haiku, $70.00").bounds().center());
    page.click_at(centre);
    page.press("left right enter");
    assert_eq!(page.told(), [of_haiku.clone(), of_haiku]);
}

#[gpui_kit::test]
async fn each_chart_is_one_stop_and_the_legend_is_another(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let mut marks = Vec::new();
    for _ in 0..4 {
        page.press("tab");
        marks.push(page.focused_mark());
    }
    let expected = [
        None,
        Some("Tuesday 29 December so far, $20.00"),
        Some("Tuesdays, 14:00 to 15:00, 1h 0m of active time"),
        Some("Tuesday 29 December so far, 1 session"),
    ];
    assert_eq!(marks, expected.map(|name| name.map(str::to_owned)));
}

#[gpui_kit::test]
async fn the_arrows_go_from_mark_to_mark_and_enter_clicks(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.press("tab tab");
    assert!(page.shows_ring());
    for (key, name) in [
        ("up", "Tuesday 29 December so far, opus, $20.00"),
        ("up", "Tuesday 29 December so far, opus, $20.00"),
        ("left", "Sunday 27 December, opus, $40.00"),
        ("up", "Sunday 27 December, haiku, $40.00"),
        ("right", "Monday 28 December, haiku, $30.00"),
        ("down", "Monday 28 December, $30.00"),
        ("end", "Tuesday 29 December so far, $20.00"),
        ("home", "Sunday 27 December, $80.00"),
        ("left", "Sunday 27 December, $80.00"),
    ] {
        page.press(key);
        assert_eq!(page.focused_mark().as_deref(), Some(name), "{key}");
        assert_eq!(page.explained().as_deref(), Some(name), "{key}");
    }
    page.press("up enter space");
    let slices = page.told();
    assert_eq!(slices.len(), 2);
    assert_eq!((slices[0].dates, slices[0].models.len()), (day(27), 1));
    assert_eq!(slices[0], slices[1]);
}

#[gpui_kit::test]
async fn the_arrows_go_from_bar_to_bar_of_the_sessions(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.press("tab tab tab tab");
    let (sunday, monday, tuesday) = (
        "Sunday 27 December, 2 sessions at once",
        "Monday 28 December, no sessions",
        "Tuesday 29 December so far, 1 session",
    );
    for (key, name) in [
        ("left", monday),
        ("left", sunday),
        ("left", sunday),
        ("right", monday),
        ("end", tuesday),
        ("right", tuesday),
        ("home", sunday),
    ] {
        page.press(key);
        assert_eq!(page.focused_mark().as_deref(), Some(name), "{key}");
    }
}

#[gpui_kit::test]
async fn new_data_leaves_the_focus_on_the_same_cell_and_bar_of_sessions(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let (activity_chart, sessions_chart) = page
        .holder
        .read_with(&page.cx, |holder, _| (holder.activity.clone(), holder.sessions.clone()));
    page.press("tab tab tab right");
    activity_chart.update(&mut page.cx, |chart, cx| {
        chart.set_figure(activity(request(NOW).filter), cx)
    });
    page.draw();
    assert_eq!(
        page.focused_mark().as_deref(),
        Some("Tuesdays, 15:00 to 16:00, no active time")
    );

    page.press("tab left");
    sessions_chart.update(&mut page.cx, |chart, cx| {
        chart.set_figure(sessions_from(MONDAY - 2 * DAY, &[3, 2, 0, 1]), cx)
    });
    page.draw();
    assert_eq!(page.focused_mark().as_deref(), Some("Monday 28 December, no sessions"));
}

#[gpui_kit::test]
async fn a_chart_with_too_little_room_keeps_its_cells_apart(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.change(|holder| holder.width = px(10.));
    let chart = page.holder.read_with(&page.cx, |holder, _| holder.activity.clone());
    let at = |name| page.place(&chart, name).x;
    let first = at("Mondays, 00:00 to 01:00, no active time");
    let second = at("Mondays, 01:00 to 02:00, no active time");
    assert!(second - first >= px(5.), "{first:?} {second:?}");
}

#[test]
fn texts_stay_with_their_bars_and_cells_at_every_scale_of_the_screen() {
    let mut costs = [10; 14];
    costs[5] = 100;
    let cost = cost_from(MONDAY - 12 * DAY, &costs, &[0; 14]);
    let sessions = sessions_from(MONDAY - 12 * DAY, &[1; 14]);
    let activity = activity(request(NOW).filter);
    let mut dates_and_amounts = None;
    for scale_factor in [1.0, 1.5, 2.0] {
        let canvas = canvas(460.0, scale_factor);
        let pixel = 1.0 / scale_factor;
        let is_near = |one: f32, other: f32| (one - other).abs() <= pixel;

        let picture = cost.picture(&canvas);
        let bars: Vec<_> = picture
            .places
            .iter()
            .filter(|place| place.reach.y.start == 0.0)
            .collect();
        let written = placed_texts(&picture);
        let foot = bars.iter().map(|bar| bar.area.y.end).fold(0.0, f32::max);
        for (date, bar) in [("21 Dec", 5), ("28 Dec", 12)] {
            let (x, top) = written
                .iter()
                .find(|(text, ..)| *text == date)
                .map(|(_, x, top)| (*x, *top))
                .unwrap();
            let middle = f32::midpoint(bars[bar].area.x.start, bars[bar].area.x.end);
            assert!(
                is_near(x + (canvas.measure)(date) / 2.0, middle),
                "{date} at {scale_factor}"
            );
            assert!(
                top >= foot && top + LINE_HEIGHT <= canvas.height,
                "{date} at {scale_factor}"
            );
        }
        let labels: Vec<_> = written.iter().filter(|(_, x, top)| *x >= 40.0 && *top < foot).collect();
        assert_eq!(labels.len(), 2, "{labels:?} at {scale_factor}");
        for ((text, x, top), bar) in labels.into_iter().zip([5, 13]) {
            let width = (canvas.measure)(text);
            let area = &bars[bar].area;
            let middle = f32::midpoint(area.x.start, area.x.end).min(canvas.width - width / 2.0);
            assert!(is_near(x + width / 2.0, middle), "{text} at {scale_factor}");
            let gap = area.y.start - (top + LINE_HEIGHT);
            assert!(
                (0.0..=4.0).contains(&gap),
                "{text} is {gap} above its bar at {scale_factor}"
            );
        }

        let texts_of_cost: Vec<_> = written.iter().map(|(text, ..)| (*text).to_owned()).collect();

        let picture = sessions.picture(&canvas);
        let written = placed_texts(&picture);
        for (date, bar) in [("21 Dec", 5), ("28 Dec", 12)] {
            let (x, top) = written
                .iter()
                .find(|(text, ..)| *text == date)
                .map(|(_, x, top)| (*x, *top))
                .unwrap();
            let area = &picture.places[bar].area;
            let middle = f32::midpoint(area.x.start, area.x.end);
            assert!(
                is_near(x + (canvas.measure)(date) / 2.0, middle),
                "{date} at {scale_factor}"
            );
            assert!(top >= area.y.end, "{date} at {scale_factor}");
        }
        let texts: Vec<_> = written.iter().map(|(text, ..)| (*text).to_owned()).collect();
        let texts = (texts_of_cost, texts);
        assert_eq!(
            *dates_and_amounts.get_or_insert_with(|| texts.clone()),
            texts,
            "{scale_factor}"
        );

        let picture = activity.picture(&canvas);
        let written = placed_texts(&picture);
        let cell = |weekday: usize, hour: usize| &picture.places[weekday * 24 + hour].area;
        for (weekday, name) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
            .into_iter()
            .enumerate()
        {
            let (_, _, top) = written.iter().find(|(text, ..)| *text == name).unwrap();
            let row = &cell(weekday, 0).y;
            let off = top + LINE_HEIGHT / 2.0 - f32::midpoint(row.start, row.end);
            assert!(off.abs() <= 2.0, "{name} is {off} beside its row at {scale_factor}");
        }
        for (hour, name) in [(0, "00:00"), (6, "06:00"), (12, "12:00"), (18, "18:00")] {
            let (_, x, top) = written.iter().find(|(text, ..)| *text == name).unwrap();
            assert!(is_near(*x, cell(0, hour).x.start), "{name} at {scale_factor}");
            assert!(*top >= cell(6, hour).y.end, "{name} at {scale_factor}");
        }
    }
}

/// Each text of a picture, with where it starts and its top.
fn placed_texts<K>(picture: &Picture<K>) -> Vec<(&str, f32, f32)> {
    let texts = picture.shapes.iter().filter_map(|shape| match shape {
        Shape::Text { text, x, top, .. } => Some((text.as_ref(), *x, *top)),
        _ => None,
    });
    texts.collect()
}

#[gpui_kit::test]
async fn hover_text_waits_until_the_pointer_rests(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.point_at(below(page.cost_at("Sunday 27 December, opus, $40.00"), 3.0));
    assert_eq!(page.explained(), None);
    page.rest();
    assert_eq!(page.explained().as_deref(), Some("Sunday 27 December, opus, $40.00"));

    page.point_at(below(page.cost_at("Sunday 27 December, haiku, $40.00"), 3.0));
    assert_eq!(page.explained().as_deref(), Some("Sunday 27 December, haiku, $40.00"));
    page.point_at(point(px(700.), px(300.)));
    assert_eq!(page.explained(), None);
}

#[gpui_kit::test]
async fn the_mouse_and_the_keyboard_take_turns(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.click_at(below(page.cost_at("Sunday 27 December, opus, $40.00"), 3.0));
    page.rest();
    assert!(!page.shows_ring());

    page.press("up");
    assert_eq!(page.explained().as_deref(), Some("Sunday 27 December, haiku, $40.00"));
    assert!(page.shows_ring());
    page.point_at(below(page.cost_at("Tuesday 29 December so far, opus, $20.00"), 3.0));
    page.rest();
    assert_eq!(
        page.explained().as_deref(),
        Some("Tuesday 29 December so far, opus, $20.00")
    );
    assert!(!page.shows_ring());
}

#[gpui_kit::test]
async fn new_data_leaves_the_focus_and_the_hover_text_where_they_are(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.press("tab tab left up");
    assert_eq!(
        page.focused_mark().as_deref(),
        Some("Monday 28 December, haiku, $30.00")
    );
    page.set_cost(cost_from(MONDAY, &[0, 25], &[35, 0]));
    assert_eq!(
        page.focused_mark().as_deref(),
        Some("Monday 28 December, haiku, $35.00")
    );
    assert_eq!(page.explained(), page.focused_mark());
    page.set_cost(cost_from(MONDAY, &[36, 25], &[0, 0]));
    assert_eq!(page.focused_mark().as_deref(), Some("Monday 28 December, $36.00"));

    page.set_cost(cost());
    page.point_at(below(page.cost_at("Tuesday 29 December so far, opus, $20.00"), 20.0));
    page.rest();
    page.set_cost(cost_from(MONDAY - DAY, &[40, 0, 22], &[40, 30, 0]));
    assert_eq!(
        page.explained().as_deref(),
        Some("Tuesday 29 December so far, opus, $22.00")
    );
    page.set_cost(cost_from(MONDAY - DAY, &[40, 0, 0], &[40, 30, 22]));
    assert_eq!(
        page.explained().as_deref(),
        Some("Tuesday 29 December so far, haiku, $22.00")
    );
}

#[gpui_kit::test]
async fn a_new_day_does_not_take_the_focus(cx: &mut TestAppContext) {
    let mut page = Page::open_with(cost_from(MONDAY - DAY, &[40, 30], &[0, 0]), cx).await;
    page.press("tab tab");
    assert_eq!(page.focused_mark().as_deref(), Some("Monday 28 December, $30.00"));
    page.set_cost(cost_from(MONDAY - DAY, &[40, 30, 5], &[0, 0, 0]));
    assert_eq!(page.focused_mark().as_deref(), Some("Monday 28 December, $30.00"));
}

#[gpui_kit::test]
async fn a_press_that_ends_elsewhere_is_no_click(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let from = below(page.cost_at("Sunday 27 December, opus, $40.00"), 3.0);
    let to = below(page.cost_at("Tuesday 29 December so far, opus, $20.00"), 3.0);
    page.cx.update(|window, cx| window.drag(from, to, cx));
    page.draw();
    assert_eq!(page.told(), []);
}

#[gpui_kit::test]
async fn new_data_during_a_click_does_not_lead_astray(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let at = below(page.cost_at("Monday 28 December, haiku, $30.00"), 3.0);
    let press = |page: &mut Page, is_down: bool| {
        page.cx.update(|window, cx| {
            let button = gpui_kit::MouseButton::Left;
            if is_down {
                window.pointer_down(at, button, cx);
            } else {
                window.pointer_up(at, button, cx);
            }
        });
        page.draw();
    };
    press(&mut page, true);
    page.set_cost(cost_from(MONDAY - DAY, &[40, 0, 21], &[40, 30, 0]));
    press(&mut page, false);
    assert_eq!(page.told().len(), 1);

    press(&mut page, true);
    page.set_cost(cost_from(MONDAY, &[1, 0, 21], &[40, 30, 0]));
    press(&mut page, false);
    assert_eq!(page.told(), []);
}

#[gpui_kit::test]
async fn the_wheel_scrolls_the_page(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let at = below(page.cost_at("Sunday 27 December, opus, $40.00"), 3.0);
    page.point_at(at);
    page.rest();
    page.scroll(at, -150.);
    assert_eq!(page.scrolled(), px(150.));
    assert_ne!(page.explained().as_deref(), Some("Sunday 27 December, opus, $40.00"));
}

#[gpui_kit::test]
async fn a_chart_follows_its_width_and_the_theme(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let wide = page.cost_at("Tuesday 29 December so far, $20.00");
    page.change(|holder| holder.width = px(320.));
    let narrow = page.cost_at("Tuesday 29 December so far, $20.00");
    assert!(narrow.x < px(320.) && wide.x > px(500.), "{narrow:?} {wide:?}");

    let mut colours = Vec::new();
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        page.cx.update(|_, cx| Theme::change(mode, None, cx));
        page.draw();
        page.cx.update(|window, cx| {
            let [opus, ..] = cx.colours().data;
            let quads = window.painted_quads();
            assert!(quads.iter().any(|quad| quad.background == opus.into()));
            colours.push(opus);
        });
    }
    assert_ne!(colours[0], colours[1]);
}

#[gpui_kit::test]
async fn a_chart_without_marks_is_no_stop(cx: &mut TestAppContext) {
    let mut page = Page::open_with(cost_from(MONDAY, &[], &[]), cx).await;
    page.press("tab");
    assert_eq!(
        page.focused_mark().as_deref(),
        Some("Tuesdays, 14:00 to 15:00, 1h 0m of active time")
    );
    let label = page
        .cx
        .update(|window, _| window.find("cost-over-time").label().unwrap().to_owned());
    assert_eq!(label, "Cost per day. Nothing was recorded");
}

#[gpui_kit::test]
async fn what_the_filter_leaves_out_cannot_be_clicked(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let activity_chart = page.holder.read_with(&page.cx, |holder, _| holder.activity.clone());
    let filter = Filter {
        weekdays: vec![Weekday::Tuesday],
        hours: vec![14.try_into().unwrap()],
        ..request(NOW).filter
    };
    activity_chart.update(&mut page.cx, |chart, cx| chart.set_figure(activity(filter), cx));
    page.draw();
    page.click_at(below(
        page.place(&activity_chart, "Mondays, 03:00 to 04:00, no active time"),
        2.0,
    ));
    page.press("enter");
    assert_eq!(page.told(), []);
    page.click_at(below(
        page.place(&activity_chart, "Tuesdays, 14:00 to 15:00, 1h 0m of active time"),
        2.0,
    ));
    assert_eq!(page.told().len(), 1);
}

#[gpui_kit::test]
async fn hover_text_does_not_outlast_a_time_in_which_the_chart_was_hidden(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    let on_bar = below(page.cost_at("Sunday 27 December, opus, $40.00"), 3.0);
    page.point_at(on_bar);
    page.rest();
    assert!(page.explained().is_some());

    page.change(|holder| holder.is_hidden = true);
    page.point_at(point(px(5.), px(5.)));
    page.change(|holder| holder.is_hidden = false);
    page.rest();
    assert_eq!(page.explained(), None);

    page.point_at(on_bar);
    page.rest();
    assert!(page.explained().is_some());
}

#[gpui_kit::test]
async fn tab_scrolls_a_chart_into_view(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.change(|holder| holder.space = px(1500.));
    page.press("tab tab");
    page.draw();
    let bounds = page.cx.update(|window, _| window.find("cost-over-time").bounds());
    let height = page.cx.update(|window, _| window.viewport_size().height);
    assert!(bounds.top() >= px(0.) && bounds.bottom() <= height, "{bounds:?}");
}

#[gpui_kit::test]
async fn the_text_of_the_keyboard_goes_when_its_mark_is_scrolled_away(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.press("tab tab");
    let at = page.cost_at("Tuesday 29 December so far, $20.00");
    assert!(page.explained().is_some());
    page.scroll(at, -600.);
    assert_eq!(page.scrolled(), px(600.));
    assert_eq!(page.explained(), None);
    page.scroll(at, 600.);
    assert!(page.explained().is_some());
}

#[gpui_kit::test]
async fn an_entry_of_the_legend_is_a_plain_button(cx: &mut TestAppContext) {
    let mut page = Page::open(cx).await;
    page.cx.update(|window, _| {
        assert_eq!(window.find("cost-legend").label(), Some("Models"));
        let entry = window.find_by_label("opus, $60.00");
        assert_eq!((entry.role(), entry.checked()), (Some(Role::Button), None));
    });
    let request = OverviewRequest {
        stack_by: StackBy::Project,
        ..request(NOW)
    };
    page.set_cost(CostOverTime::new(&request, &overview(), &ColourPlaces::default()).unwrap());
    page.cx.update(|window, _| {
        assert_eq!(window.find("cost-legend").label(), Some("Projects"));
    });
}
