#[cfg(test)]
mod tests;

use std::{cmp::Reverse, ops::Range};

use lustrum_format::{count, counted, duration, exact_count, one_line, percentage, sentence};
use lustrum_model::{Filter, Timestamp};

use super::{
    UnknownTimeZone,
    bands::Bands,
    calendar::{Calendar, Phase},
    details::Details,
    picture::{Canvas, Grid, Picture, Place},
    scale::{PERCENT, Scale, round_share, round_time},
    trend::{self, LeadsTo, Margins, TimeFrame},
    view::{Direction, Figure},
};
use crate::{
    data::Slice,
    ui::drawing::{ASCENT, Align, LINE_HEIGHT, Shape},
};

const CAN_INCLUDE_WAITING: &str = "Can include waiting for permission or for earlier calls";
const WIDTH_OF_LINE: f32 = 2.0;
const LONE_POINT: f32 = 5.0;
const NAMED_POINT: f32 = 6.0;
const AROUND_NAMED_POINT: f32 = 2.0;
const FOCUSED_POINT: f32 = 8.0;
const BASELINE_ABOVE_POINT: f32 = 9.0;
const TEXT_BELOW_POINT: f32 = 6.0;
/// How far the letters of a line of text are from its top.
const ABOVE_LETTERS: f32 = 3.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Share {
    pub part: u64,
    pub whole: u64,
}

impl Share {
    fn billionths(self) -> Option<u64> {
        let billionths = u128::from(self.part) * u128::from(100 * PERCENT) / u128::from(self.whole.max(1));
        (self.whole > 0).then(|| u64::try_from(billionths).unwrap_or(u64::MAX))
    }

    fn written(self) -> String {
        percentage(Some(self.part as f64 / self.whole.max(1) as f64))
    }
}

/// The calls that ran and finished in a bucket.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimedCalls {
    pub calls: u64,
    /// The time of any other can include waiting.
    pub exactly_timed: u64,
    pub p95_ms: Option<u64>,
}

/// One value for each bucket, as a line with gaps where there is none.
#[derive(Debug, Clone)]
pub struct LineOverTime {
    subject: Subject,
    filter: Filter,
    calendar: Calendar,
    /// One for each bar of the calendar.
    points: Vec<Point>,
    scale: Scale,
    named: Option<usize>,
}

#[derive(Debug, Clone)]
struct Subject {
    id: &'static str,
    title: String,
    names: Names,
    leads_to: LeadsTo,
    margins: Margins,
    write: fn(u64) -> String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    Lowest,
    Highest,
}

#[derive(Debug, Clone)]
struct Point {
    value: Option<Value>,
    words: String,
    can_include_waiting: bool,
}

#[derive(Debug, Clone)]
struct Value {
    /// In what the scale counts.
    amount: u64,
    written: String,
}

impl LineOverTime {
    /// The part of all context tokens that came from the cache.
    pub fn cache_hit_rate(
        frame: &TimeFrame,
        tokens: impl IntoIterator<Item = (Timestamp, Share)>,
    ) -> Result<Self, UnknownTimeZone> {
        let subject = Subject {
            id: "cache-hit-rate",
            title: "Cache hit rate".to_owned(),
            names: Names::Lowest,
            leads_to: LeadsTo::Sessions,
            margins: Margins::OF_EFFICIENCY,
            write: round_share,
        };
        let point = |tokens: &[Share]| {
            Point::of_share(sum(tokens), |share| match share.whole {
                0 => "no context tokens".to_owned(),
                whole => format!(
                    "{} of {} context tokens came from the cache",
                    share.written(),
                    count(whole)
                ),
            })
        };
        Self::new(subject, frame, tokens, point, |amounts| {
            Scale::of_high_shares(amounts.min().copied())
        })
    }

    /// The part of the calls that ran and finished which failed.
    pub fn failure_rate(
        frame: &TimeFrame,
        calls: impl IntoIterator<Item = (Timestamp, Share)>,
    ) -> Result<Self, UnknownTimeZone> {
        let subject = Subject {
            id: "failure-rate",
            title: "Tool calls that failed".to_owned(),
            names: Names::Highest,
            leads_to: LeadsTo::Tools,
            margins: Margins::OF_EFFICIENCY,
            write: round_share,
        };
        let point = |calls: &[Share]| {
            Point::of_share(sum(calls), |share| match share.whole {
                0 => "no finished tool calls".to_owned(),
                whole => format!(
                    "{} of {} failed, {}",
                    exact_count(share.part),
                    counted(whole, "tool call"),
                    share.written()
                ),
            })
        };
        Self::new(subject, frame, calls, point, |amounts| {
            Scale::of_shares(amounts.max().copied().unwrap_or(0))
        })
    }

    /// `name` is that of the tool, or of what it was called with.
    pub fn p95(
        name: &str,
        frame: &TimeFrame,
        calls: impl IntoIterator<Item = (Timestamp, TimedCalls)>,
    ) -> Result<Self, UnknownTimeZone> {
        let subject = Subject {
            id: "p95-over-time",
            title: format!("p95 time of {}", one_line(name)),
            names: Names::Highest,
            leads_to: LeadsTo::ItsTime,
            margins: Margins::OF_TOOLS,
            write: round_time,
        };
        let point = |calls: &[TimedCalls]| {
            let all = calls.iter().map(|calls| calls.calls).fold(0, u64::saturating_add);
            // Nobody can work out one percentile from several.
            let (p95_ms, can_include_waiting) = match calls {
                [calls] => (calls.p95_ms.filter(|_| all > 0), calls.exactly_timed < all),
                _ => (None, false),
            };
            Point {
                words: match (p95_ms, all) {
                    (_, 0) => "no timed calls".to_owned(),
                    (None, all) => format!("time of {} not known", counted(all, "call")),
                    (Some(p95_ms), 1) => format!("1 call took {}", duration(p95_ms)),
                    (Some(p95_ms), all) => {
                        format!("95% of {} took at most {}", counted(all, "call"), duration(p95_ms))
                    }
                },
                value: p95_ms.map(|p95_ms| Value {
                    amount: p95_ms,
                    written: duration(p95_ms),
                }),
                can_include_waiting: can_include_waiting && p95_ms.is_some(),
            }
        };
        Self::new(subject, frame, calls, point, |amounts| {
            Scale::of_times(amounts.max().copied().unwrap_or(0))
        })
    }

    fn new<T>(
        subject: Subject,
        frame: &TimeFrame,
        buckets: impl IntoIterator<Item = (Timestamp, T)>,
        point: impl Fn(&[T]) -> Point,
        scale: impl Fn(std::slice::Iter<'_, u64>) -> Scale,
    ) -> Result<Self, UnknownTimeZone> {
        let (starts, buckets): (Vec<_>, Vec<_>) = buckets.into_iter().unzip();
        let calendar = frame.calendar(&starts)?;
        let in_bar = calendar
            .spans
            .iter()
            .map(|span| point(buckets.get(span.buckets.clone()).unwrap_or_default()));
        let points: Vec<_> = in_bar.collect();
        let amounts: Vec<_> = points.iter().filter_map(Point::amount).collect();
        Ok(Self {
            named: named(subject.names, &points),
            scale: scale(amounts.iter()),
            subject,
            filter: frame.filter.clone(),
            calendar,
            points,
        })
    }

    pub fn title(&self) -> &str {
        &self.subject.title
    }

    /// What one value is of, such as a day.
    pub fn unit(&self) -> &'static str {
        self.calendar.step.unit()
    }

    /// Of the value that is named in the chart, such as "lowest on 17 Dec".
    pub fn date_of_named(&self) -> Option<String> {
        let span = self.calendar.spans.get(self.named?)?;
        Some(format!(
            "{} {}",
            self.subject.names.word(),
            self.calendar.short_words(span)
        ))
    }

    fn value(&self, bar: usize) -> Option<&Value> {
        self.points.get(bar)?.value.as_ref()
    }

    /// The top and the foot, which are closer together if there would be no room for the name of a value otherwise.
    fn heights(&self, canvas: &Canvas) -> Range<f32> {
        let margins = self.subject.margins;
        let (top, foot) = (margins.top, margins.foot(canvas));
        let Some(value) = self.named.and_then(|bar| self.value(bar)) else {
            return top..foot;
        };
        let share = self.scale.share(value.amount) as f32;
        let height = foot - (foot - top) * share;
        match self.subject.names {
            Names::Highest => {
                let highest = BASELINE_ABOVE_POINT + ASCENT - ABOVE_LETTERS;
                let needed = foot - (foot - highest) / share;
                if height < highest { needed..foot } else { top..foot }
            }
            Names::Lowest => {
                let lowest = canvas.height - trend::DATES_ABOVE_END - LINE_HEIGHT - TEXT_BELOW_POINT + ABOVE_LETTERS;
                let needed = (lowest - top * share) / (1.0 - share);
                if height > lowest { top..needed } else { top..foot }
            }
        }
    }

    fn draw_named(&self, (x, y): (f32, f32), text: &str, left: f32, canvas: &Canvas) -> [Shape; 2] {
        let around = canvas.around((x, y), NAMED_POINT + 2.0 * AROUND_NAMED_POINT);
        let radius = (around.x.end - around.x.start) / 2.0;
        let point = Shape::Ring {
            x: around.x,
            y: around.y,
            colour: canvas.colours.page,
            width: AROUND_NAMED_POINT,
            radius,
            inside: Some(canvas.colours.slate),
        };
        let start = canvas.beside_middle(x, (canvas.measure)(text)).max(left);
        let name = Shape::Text {
            text: text.to_owned().into(),
            x: start,
            top: match self.subject.names {
                Names::Highest => y - BASELINE_ABOVE_POINT - ASCENT,
                Names::Lowest => y + TEXT_BELOW_POINT,
            },
            align: Align::Left,
            colour: canvas.colours.text,
            drop_if_wider_than: f32::INFINITY,
            // Or a line of the grid would strike it through.
            background: Some(canvas.colours.page),
        };
        [point, name]
    }
}

impl Names {
    fn word(self) -> &'static str {
        match self {
            Self::Lowest => "lowest",
            Self::Highest => "highest",
        }
    }
}

impl Point {
    fn of_share(share: Share, words: impl Fn(Share) -> String) -> Self {
        Self {
            value: share.billionths().map(|amount| Value {
                amount,
                written: share.written(),
            }),
            words: words(share),
            can_include_waiting: false,
        }
    }

    fn amount(&self) -> Option<u64> {
        self.value.as_ref().map(|value| value.amount)
    }
}

fn sum(shares: &[Share]) -> Share {
    shares.iter().fold(Share::default(), |sum, share| Share {
        part: sum.part.saturating_add(share.part),
        whole: sum.whole.saturating_add(share.whole),
    })
}

/// The first of the highest or lowest, unless all are equal or it is as good as can be.
fn named(names: Names, points: &[Point]) -> Option<usize> {
    let known = || {
        let points = points.iter().enumerate();
        points.filter_map(|(bar, point)| Some((bar, point.amount()?)))
    };
    let (lowest, highest) = (
        known().min_by_key(|(_, amount)| *amount)?,
        known().max_by_key(|(bar, amount)| (*amount, Reverse(*bar)))?,
    );
    if lowest.1 == highest.1 && known().count() > 1 {
        return None;
    }
    let (bar, is_notable) = match names {
        Names::Lowest => (lowest.0, lowest.1 < 100 * PERCENT),
        Names::Highest => (highest.0, highest.1 > 0),
    };
    is_notable.then_some(bar)
}

impl Figure for LineOverTime {
    type Mark = usize;
    type Click = Slice;

    const HEIGHT: f32 = trend::HEIGHT;
    const LEAST_WIDTH: f32 = trend::LEAST_WIDTH;

    fn chart_id(&self) -> &'static str {
        self.subject.id
    }

    fn summary(&self) -> String {
        let title = format!("{} per {}", self.title(), self.unit());
        let Some(period) = self.calendar.period() else {
            return format!("{title}. Nothing was recorded");
        };
        let named = self
            .named
            .and_then(|bar| Some((self.value(bar)?, self.calendar.spans.get(bar)?)));
        let first_known = self.points.iter().find_map(|point| point.value.as_ref());
        let values = match (named, first_known) {
            (Some((value, span)), _) => {
                let so_far = if span.phase == Phase::Running { " so far" } else { "" };
                format!(
                    "The {} is {}, {}{so_far}",
                    self.subject.names.word(),
                    value.written,
                    self.calendar.words(span)
                )
            }
            (None, Some(value)) => format!("It is always {}", value.written),
            (None, None) => "Nothing is known".to_owned(),
        };
        let waiting = if self.points.iter().any(|point| point.can_include_waiting) {
            format!(". {CAN_INCLUDE_WAITING}")
        } else {
            String::new()
        };
        format!("{title}, {period}. {values}{waiting}")
    }

    fn picture(&self, canvas: &Canvas) -> Picture<usize> {
        let heights = self.heights(canvas);
        let amounts = self.scale.amounts();
        let amounts: Vec<_> = amounts
            .map(|amount| (self.scale.share(amount), (self.subject.write)(amount)))
            .collect();
        let grid = Grid::new(canvas, self.subject.margins.left, heights.clone(), &amounts);
        let room = canvas.physical(grid.left)..canvas.physical_width();
        let bands = Bands::new(room, self.points.len(), 1.0, i32::MAX);
        let x = |bar: usize| bands.position(bar as f32 + 0.5) / canvas.scale_factor;
        let place = |bar: usize| {
            let share = self.scale.share(self.value(bar)?.amount) as f32;
            Some((x(bar), heights.end - (heights.end - heights.start) * share))
        };

        let mut picture = Picture {
            shapes: grid.shapes,
            ..Picture::default()
        };
        let placed: Vec<_> = (0..self.points.len()).map(place).collect();
        let colour = canvas.colours.slate;
        for stretch in placed.split(Option::is_none) {
            let points: Vec<_> = stretch.iter().flatten().copied().collect();
            picture.shapes.extend(match points.as_slice() {
                [] => None,
                [point] => Some(canvas.around(*point, LONE_POINT).circle(colour)),
                _ => Some(Shape::Line {
                    points,
                    width: WIDTH_OF_LINE,
                    colour,
                    has_round_ends: true,
                }),
            });
        }
        if let Some((at, value)) = self
            .named
            .and_then(|bar| Some(((*placed.get(bar)?)?, self.value(bar)?)))
        {
            let shapes = self.draw_named(at, &value.written, grid.left, canvas);
            picture.shapes.extend(shapes);
        }
        picture.shapes.extend(trend::dates(&self.calendar, &bands, canvas));

        let places = placed.iter().enumerate().map(|(bar, at)| {
            let mut area = canvas.around(at.unwrap_or((x(bar), heights.end)), FOCUSED_POINT);
            if at.is_none() {
                area.y = heights.end..heights.end;
            }
            Place {
                mark: bar,
                reach: canvas.area(bands.slot(bar), 0..canvas.physical(canvas.height)),
                area,
            }
        });
        picture.places.extend(places);
        picture
    }

    fn first_stop(&self) -> Option<usize> {
        self.calendar.latest()
    }

    fn next(&self, bar: usize, direction: Direction) -> Option<usize> {
        self.calendar.next(bar, direction)
    }

    fn same(&self, earlier: &Self, bar: usize) -> Option<usize> {
        self.calendar.same(&earlier.calendar, bar)
    }

    fn stop_after(&self, earlier: &Self, bar: usize) -> Option<usize> {
        trend::stop_after(&self.calendar, &earlier.calendar, bar, |bar| self.value(bar).is_some())
    }

    fn name(&self, bar: usize) -> String {
        let words = self.points.get(bar).map_or("", |point| &point.words);
        trend::name(&self.calendar, bar, words)
    }

    fn details(&self, bar: usize) -> Details {
        let Some(point) = self.points.get(bar) else {
            return Details::default();
        };
        let waiting = point.can_include_waiting.then(|| CAN_INCLUDE_WAITING.to_owned());
        let lines = [sentence(&point.words)].into_iter().chain(waiting);
        let leads_to = self.click(bar).map(|_| self.subject.leads_to);
        trend::details(&self.calendar, bar, lines.collect(), leads_to)
    }

    fn id(&self, bar: usize) -> String {
        self.calendar.id(bar)
    }

    fn click(&self, bar: usize) -> Option<Slice> {
        self.value(bar)?;
        self.subject.leads_to.click(self.calendar.slice(bar), &self.filter)
    }
}
