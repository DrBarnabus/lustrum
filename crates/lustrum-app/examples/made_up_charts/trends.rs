use gpui_kit::{
    AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, component::ActiveTheme, div, prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use lustrum_app::charts::{
    Calls, CallsOverTime, Chart, Compaction, CompactionsOverTime, LineOverTime, Share, TimeFrame, TimedCalls,
    compactions_legend, failed_legend,
};
use lustrum_model::{BucketSize, DateRange, Filter, SessionKey, ThreadId, Timestamp};

use super::{TODAY, ZONE, at, last_days, starts};

const NAVIGATION_WIDTH: f32 = 168.;
const PADDING: f32 = 24.;
const LEAST_WIDTH_FOR_LEGEND: f32 = 1100.;
const TITLES: [&str; 28] = [
    "Rebuild the search index in the background",
    "Split the pairing service from the gateway",
    "Move the tide tables to the new importer",
    "Draw the harbour map from vector tiles",
    "Find why the nightly import doubles rows",
    "Check every link in the handbook",
    "Import buoy readings in batches",
    "Replace the date parser",
    "Retry failed webhooks with a delay",
    "Preview the tide chart",
    "Read the old station files",
    "Fix pairing on slow networks",
    "Sort the stations by name",
    "Warn about stale readings",
    "Cache the map tiles",
    "Name the units in every table",
    "Remove the old login page",
    "Store the harbour depths",
    "Test the importer on Linux",
    "Show tides for a whole week",
    "Speed up the first import",
    "Translate the error messages",
    "Tidy the release notes",
    "Log slow requests",
    "Merge two station lists",
    "Round the depths to a decimetre",
    "Print the tide table",
    "Update the certificates before they run out",
];

/// What happened in one bucket.
#[derive(Debug, Clone, Copy, Default)]
struct Bucket {
    tokens: Share,
    calls: Calls,
    p95_ms: Option<u64>,
}

pub struct Trends {
    frame: TimeFrame,
    buckets: Vec<(Timestamp, Bucket)>,
    compactions: Vec<Compaction>,
}

impl Trends {
    fn new(days: i64, bucket_size: BucketSize, compactions: usize, bucket: impl Fn(usize) -> Bucket) -> Self {
        let zone = TimeZone::get(ZONE).expect("the zone is known");
        let period = last_days(days);
        let now = at(TODAY, 16, &zone);
        let starts = starts(period, bucket_size, &zone);
        let first = starts.first().copied().unwrap_or(now);
        let compactions = (0..compactions).map(|number| compaction(number, first, now));
        Self {
            compactions: compactions.collect(),
            buckets: starts.into_iter().zip((0..).map(bucket)).collect(),
            frame: TimeFrame {
                filter: Filter::new(
                    ZONE,
                    DateRange {
                        first: Some(period.first),
                        last: Some(period.last),
                    },
                ),
                period: Some(period),
                bucket_size,
                now,
            },
        }
    }

    fn of_each<T>(&self, value: impl Fn(Bucket) -> T) -> impl Iterator<Item = (Timestamp, T)> {
        self.buckets.iter().map(move |(start, bucket)| (*start, value(*bucket)))
    }
}

/// Without a pattern that could be seen, unlike that of the stacks.
fn noise(one: usize, other: usize) -> f64 {
    let mut mixed = (one as u64) << 32 | other as u64;
    for factor in [0xff51_afd7_ed55_8ccd, 0xc4ce_b9fe_1a85_ec53] {
        mixed = (mixed ^ mixed >> 33).wrapping_mul(factor);
    }
    (mixed >> 40) as f64 / (1 << 24) as f64
}

fn compaction(number: usize, first: Timestamp, now: Timestamp) -> Compaction {
    let is_main = noise(number, 3) < 0.6;
    let size = if is_main { 300_000.0 } else { 165_000.0 };
    Compaction {
        session: SessionKey {
            agent_type: "claude-code".to_owned(),
            id: format!("session-{number}"),
        },
        session_title: TITLES.get(number % TITLES.len()).map(|title| (*title).to_owned()),
        thread: if is_main {
            ThreadId::Main
        } else {
            ThreadId::Subagent(format!("a{number}"))
        },
        subagent_type: (!is_main).then(|| "general-purpose".to_owned()),
        id: format!("compaction-{number}"),
        occurred_at: first + ((now - first) as f64 * noise(number, 5)) as i64,
        tokens_before: Some((size * (0.97 + 0.06 * noise(number, 7))) as u64),
        tokens_after: Some(27_000),
        triggered_by: Some("auto".to_owned()),
    }
}

fn bucket(number: usize, scale: f64) -> Bucket {
    let is_quiet = noise(number, 40) < 0.12;
    if is_quiet {
        return Bucket::default();
    }
    let calls = (scale * (0.1 + noise(number, 41))) as u64;
    let failed = (calls as f64 * 0.025 * noise(number, 42)) as u64;
    let hit_rate = if number == 17 {
        0.846
    } else {
        0.94 + 0.05 * noise(number, 43)
    };
    Bucket {
        tokens: Share {
            part: (hit_rate * 41_200_000.0) as u64,
            whole: 41_200_000,
        },
        calls: Calls {
            all: calls,
            failed: if number == 22 { failed + calls / 28 } else { failed },
        },
        p95_ms: Some((20_000.0 + 35_000.0 * noise(number, 44)) as u64),
    }
}

pub fn thirty_days() -> Trends {
    Trends::new(30, BucketSize::Day, 24, |day| bucket(day, 300.0))
}

/// As many buckets and compactions as there can be.
pub fn most() -> Trends {
    Trends::new(105, BucketSize::Day, 1000, |day| bucket(day, 9000.0))
}

pub fn of_two_days() -> Trends {
    Trends::new(2, BucketSize::Hour, 9, |hour| {
        if (8..19).contains(&(hour % 24)) && hour < 41 {
            bucket(hour, 60.0)
        } else {
            Bucket::default()
        }
    })
}

/// Rates from none to all, between gaps.
pub fn extremes() -> Trends {
    Trends::new(12, BucketSize::Day, 3, |day| {
        let share = |part| Share { part, whole: 40 };
        let calls = |failed| Calls { all: 40, failed };
        let (tokens, calls) = match day % 6 {
            0 => (share(40), calls(40)),
            2 => (share(0), calls(0)),
            3 => (share(20), calls(12)),
            4 => (share(38), calls(1)),
            _ => return Bucket::default(),
        };
        Bucket {
            tokens,
            calls,
            p95_ms: Some(1000 * calls.failed),
        }
    })
}

pub fn single_day() -> Trends {
    Trends::new(1, BucketSize::Day, 1, |_| bucket(17, 300.0))
}

pub fn nothing() -> Trends {
    Trends::new(30, BucketSize::Day, 0, |_| Bucket::default())
}

pub struct TrendsPage {
    hit_rate: Entity<Chart<LineOverTime>>,
    compactions: Entity<Chart<CompactionsOverTime>>,
    failure_rate: Entity<Chart<LineOverTime>>,
    calls: Entity<Chart<CallsOverTime>>,
    p95: Entity<Chart<LineOverTime>>,
}

impl TrendsPage {
    pub fn new(trends: &Trends, cx: &mut Context<Self>) -> Self {
        let frame = &trends.frame;
        let failed = |Bucket { calls, .. }| Share {
            part: calls.failed,
            whole: calls.all,
        };
        let timed = |Bucket { calls, p95_ms, .. }| TimedCalls {
            calls: calls.all,
            exactly_timed: calls.all / 3,
            p95_ms,
        };
        let known = "the zone is known";
        let hit_rate = LineOverTime::cache_hit_rate(frame, trends.of_each(|bucket| bucket.tokens)).expect(known);
        let failure_rate = LineOverTime::failure_rate(frame, trends.of_each(failed)).expect(known);
        let compactions = CompactionsOverTime::new(
            frame,
            trends.buckets.iter().map(|(start, _)| *start),
            trends.compactions.len() as u64,
            trends.compactions.clone(),
        );
        let calls = CallsOverTime::new("Bash", frame, trends.of_each(|bucket| bucket.calls)).expect(known);
        let p95 = LineOverTime::p95("Bash", frame, trends.of_each(timed)).expect(known);
        Self {
            hit_rate: cx.new(|cx| Chart::new(hit_rate, cx)),
            compactions: cx.new(|cx| Chart::new(compactions.expect(known), cx)),
            failure_rate: cx.new(|cx| Chart::new(failure_rate, cx)),
            calls: cx.new(|cx| Chart::new(calls, cx)),
            p95: cx.new(|cx| Chart::new(p95, cx)),
        }
    }
}

impl Render for TrendsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let quiet = cx.theme().muted_foreground;
        let width = window.viewport_size().width - px(NAVIGATION_WIDTH + 2. * PADDING);
        let is_wide = width + px(NAVIGATION_WIDTH) >= px(LEAST_WIDTH_FOR_LEGEND);
        let trend = |title: &str, number: &str, beside: Option<String>, chart: Div| {
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(quiet)
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .h(px(34.))
                        .child(
                            div()
                                .text_size(px(22.))
                                .line_height(px(34.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(number.to_owned()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .text_size(px(12.))
                                .text_color(quiet)
                                .children(beside)
                                .when(title.starts_with("Compactions") && is_wide, |beside| {
                                    beside.child(compactions_legend(cx))
                                }),
                        ),
                )
                .child(chart)
        };
        let room = |height: f32| div().flex().flex_col().h(px(height));
        let height = if is_wide { 150. } else { 140. };
        let hit_rate = self.hit_rate.read(cx).figure();
        let of_tools = |title: String, has_failures: bool, chart: Div| {
            div()
                .w(if is_wide { px(547.) } else { width })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(28.))
                        .mb(px(4.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                        .when(has_failures, |head| head.child(failed_legend(cx))),
                )
                .child(chart)
        };
        div()
            .id("page")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(px(13.))
            .p(px(PADDING))
            .pl(px(PADDING + NAVIGATION_WIDTH))
            .flex()
            .flex_col()
            .gap(px(28.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(36.))
                    .child(trend(
                        hit_rate.title(),
                        "95.3%",
                        hit_rate.date_of_named(),
                        room(height).child(self.hit_rate.clone()),
                    ))
                    .child(trend(
                        "Compactions, by context size",
                        "24",
                        Some("median 292K".to_owned()),
                        room(height).child(self.compactions.clone()),
                    ))
                    .child(trend(
                        self.failure_rate.read(cx).figure().title(),
                        "1.3%",
                        Some("94 of 7,204".to_owned()),
                        room(height).child(self.failure_rate.clone()),
                    )),
            )
            .child(of_tools(
                format!("Per {}, calls", self.calls.read(cx).figure().unit()),
                true,
                room(132.).child(self.calls.clone()),
            ))
            .child(of_tools(
                format!("Per {}, p95 time", self.p95.read(cx).figure().unit()),
                false,
                room(132.).child(self.p95.clone()),
            ))
    }
}
