#![allow(dead_code, unused_imports, reason = "no example needs all of them")]
#![allow(clippy::expect_used, reason = "it only ever runs with the same made-up numbers")]

mod page;
pub mod trends;

use std::cmp::Reverse;

use jiff::{Timestamp as Moment, ToSpan, civil::Date, tz::TimeZone};
use lustrum_app::{
    charts::{ActivityByHour, CostOverTime, SessionsAtOnce},
    data_colours::ColourPlaces,
};
use lustrum_model::{
    ActivityHeatmap, BreakdownRow, BucketSize, ConcurrentSessions, Cost, CostBucket, CostSeries, CostStack, DateRange,
    Filter, Group, Overview, OverviewRequest, Period, Project, SessionPeak, StackBy, Timestamp, Totals, Usage,
};

pub use page::ChartsPage;

pub type Figures = (CostOverTime, ActivityByHour, SessionsAtOnce);

const TODAY: Date = Date::constant(2026, 12, 29);
const ZONE: &str = "Europe/London";
const MINUTE: u64 = 60_000;
const NANODOLLARS_PER_CENT: u64 = 10_000_000;

const MODELS: [(&str, [f64; 30]); 6] = [
    (
        "claude-opus-5-5",
        [
            35.7, 43.2, 25.5, 46.1, 26.4, 4.4, 7.5, 39.5, 50.9, 36.6, 27.5, 26.2, 0., 10.1, 42.7, 39.9, 44.5, 48.4,
            24.6, 6.3, 2.9, 22.3, 0., 0., 0., 0., 0., 0., 0., 0.,
        ],
    ),
    (
        "claude-sonnet-5-5",
        [
            16.4, 17.6, 14.1, 23.8, 12., 1.8, 3.5, 18.9, 23.1, 18.8, 14.4, 15., 0., 4.1, 20., 17.5, 25.1, 22.3, 11.6,
            2.6, 1.3, 9.3, 0., 0., 0., 0., 0., 0., 0., 0.,
        ],
    ),
    (
        "claude-haiku-5-5",
        [
            0.3, 0.4, 0., 0.4, 0., 0., 0., 0.4, 0.5, 0.2, 0., 0., 0., 0., 0.4, 0.3, 0.2, 0.4, 0., 0., 0., 0.2, 0.4,
            1.9, 0., 0., 0., 0., 0.2, 0.,
        ],
    ),
    (
        "claude-fable-5-2",
        [
            0., 0., 7.2, 0., 0., 0., 0., 0., 0., 10.3, 7.1, 0., 0., 0., 0., 0., 12.2, 0., 0., 0., 0., 0., 0., 18., 0.,
            0., 0., 0., 0., 0.,
        ],
    ),
    (
        "claude-opus-5-6",
        [
            0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 25.1, 63.3, 49.9, 15.6,
            0., 5.4, 12.3, 39.9, 30.2,
        ],
    ),
    (
        "claude-sonnet-5-6",
        [
            0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 0., 11.3, 27.8, 34.32, 6.6,
            0., 2.8, 5.1, 19.1, 13.8,
        ],
    ),
];
const PROJECTS: [(&str, f64); 9] = [
    ("tidewater", 0.36),
    ("lantern-api", 0.22),
    ("harbour-docs", 0.2),
    ("copperline", 0.08),
    ("fieldnotes", 0.05),
    ("orrery", 0.04),
    ("papermill", 0.03),
    ("gazetteer", 0.012),
    ("windrose", 0.008),
];
const ACTIVITY: [&str; 7] = [
    "100000011243233332112111",
    "100000012343235432111211",
    "100000011333223332111111",
    "100000011233223332111111",
    "000000011222122221111111",
    "000000000011111111111110",
    "000000000011111111111110",
];
const PEAKS: [u64; 30] = [
    4, 5, 3, 5, 3, 1, 2, 4, 6, 5, 4, 3, 0, 2, 5, 5, 6, 5, 3, 1, 1, 5, 6, 7, 3, 0, 1, 2, 5, 5,
];

/// Stays the same over midnight, unlike the dates.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    last_days: i64,
}

#[derive(Clone)]
pub struct Answer {
    choice: Choice,
    request: OverviewRequest,
    pub overview: Overview,
}

#[derive(Default)]
pub struct KeptColours {
    choice: Option<Choice>,
    places: ColourPlaces,
}

impl KeptColours {
    /// To be called when the answer arrives. Until then the earlier figures are shown, and keep their colours.
    pub fn figures(&mut self, answer: &Answer) -> Figures {
        let Answer {
            choice,
            request,
            overview,
        } = answer;
        if self.choice.as_ref() != Some(choice) {
            *self = Self {
                choice: Some(choice.clone()),
                places: ColourPlaces::default(),
            };
        }
        let rows = overview.by_model.iter().chain(&overview.by_project);
        self.places.renew(rows.map(|row| (row.group.clone(), row.usage.cost)));
        (
            CostOverTime::new(request, overview, &self.places).expect("the zone is known"),
            ActivityByHour::new(request, overview),
            SessionsAtOnce::new(request, overview).expect("the zone is known"),
        )
    }
}

impl Answer {
    fn new(days: i64, size: BucketSize, stacks: Vec<(Group, Vec<Cost>)>) -> Self {
        let period = last_days(days);
        let zone = TimeZone::get(ZONE).expect("the zone is known");
        let starts = starts(period, size, &zone);
        let buckets = starts.iter().enumerate().map(|(bucket, starts_at)| {
            let costs = stacks.iter().filter_map(|(_, costs)| costs.get(bucket));
            CostBucket {
                starts_at: *starts_at,
                cost: total(costs),
            }
        });
        let buckets = buckets.collect();
        let peak_size = if size == BucketSize::Hour {
            size
        } else {
            BucketSize::Day
        };
        let peaks = self::starts(period, peak_size, &zone).into_iter().enumerate();
        let peaks = peaks.map(|(bucket, starts_at)| SessionPeak {
            starts_at,
            sessions: PEAKS.get(bucket % PEAKS.len()).copied().unwrap_or(0),
        });
        let mut activity = ActivityHeatmap::default();
        for (row, shades) in activity.active_ms.iter_mut().zip(ACTIVITY) {
            for (active_ms, shade) in row.iter_mut().zip(shades.bytes()) {
                *active_ms = match shade - b'0' {
                    0 => 0,
                    5 => 274 * MINUTE,
                    shade => u64::from(shade) * 50 * MINUTE,
                };
            }
        }
        let rows = stacks.iter().map(|(group, costs)| BreakdownRow {
            group: group.clone(),
            usage: Usage {
                cost: total(costs),
                ..Usage::ZERO
            },
            sessions: 1,
        });
        let mut rows: Vec<_> = rows.collect();
        rows.sort_by_key(|row| Reverse(row.usage.cost.nanodollars));
        let is_by_model = stacks.iter().any(|(group, _)| matches!(group, Group::Model(_)));
        let request = OverviewRequest {
            filter: Filter::new(
                ZONE,
                DateRange {
                    first: Some(period.first),
                    last: Some(period.last),
                },
            ),
            stack_by: if is_by_model { StackBy::Model } else { StackBy::Project },
            now: at(TODAY, 16, &zone),
        };
        let (by_model, by_project) = rows.into_iter().partition(|row| matches!(row.group, Group::Model(_)));
        let stacks = stacks.into_iter().map(|(group, costs)| CostStack { group, costs });
        let overview = Overview {
            period: Some(period),
            totals: Totals::ZERO,
            previous: None,
            cost_over_time: CostSeries {
                bucket_size: size,
                buckets,
                stacks: stacks.collect(),
            },
            by_project,
            by_model,
            by_subagent: Vec::new(),
            activity,
            concurrent_sessions: ConcurrentSessions {
                bucket_size: peak_size,
                peaks: peaks.collect(),
            },
        };
        Self {
            choice: Choice { last_days: days },
            request,
            overview,
        }
    }
}

fn total<'a>(costs: impl IntoIterator<Item = &'a Cost>) -> Cost {
    let costs = costs.into_iter();
    costs.fold(Cost::ZERO, |total, cost| match (total, *cost) {
        (Cost::ZERO, cost) | (cost, Cost::ZERO) => cost,
        (total, cost) => {
            let nanodollars = [total.nanodollars, cost.nanodollars].into_iter().flatten();
            Cost {
                nanodollars: nanodollars.reduce(|one, other| one + other),
                unpriced_tokens: total.unpriced_tokens + cost.unpriced_tokens,
            }
        }
    })
}

fn path(project: &str) -> String {
    format!(r"C:\work\{project}")
}

fn model(name: &str) -> Group {
    Group::Model(Some(name.to_owned()))
}

fn project(name: &str) -> Group {
    Group::Project(Some(Project {
        root_path: path(name),
        host: None,
        display_name: name.to_owned(),
    }))
}

fn dollars(amount: f64) -> Cost {
    Cost {
        nanodollars: Some((amount * 100.0).round() as u64 * NANODOLLARS_PER_CENT),
        unpriced_tokens: 0,
    }
}

fn unpriced(tokens: u64) -> Cost {
    Cost {
        nanodollars: None,
        unpriced_tokens: tokens,
    }
}

fn at(date: Date, hour: i8, zone: &TimeZone) -> Timestamp {
    zone.to_timestamp(date.at(hour, 0, 0, 0))
        .map_or(0, Moment::as_millisecond)
}

fn last_days(days: i64) -> Period {
    Period {
        first: TODAY.saturating_sub((days - 1).days()),
        last: TODAY,
    }
}

/// None of the periods in here has a change of the clocks in it that would matter.
fn starts(period: Period, size: BucketSize, zone: &TimeZone) -> Vec<Timestamp> {
    let mut starts = Vec::new();
    let mut day = period.first;
    while day <= period.last {
        let hours = if size == BucketSize::Hour { 24 } else { 1 };
        starts.extend((0..hours).map(|hour| at(day, hour, zone)));
        let days = match size {
            BucketSize::Hour | BucketSize::Day => 1,
            BucketSize::Week => 7 - i64::from(day.weekday().to_monday_zero_offset()),
            BucketSize::Month => i64::from(day.days_in_month() - day.day()) + 1,
        };
        day = day.saturating_add(days.days());
    }
    starts
}

fn noise(one: usize, other: usize) -> f64 {
    let mixed = (one as u64 * 7919 + other as u64 * 104_729 + 13).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (mixed >> 40) as f64 / (1 << 24) as f64
}

pub fn by_model() -> Answer {
    let stacks = MODELS
        .iter()
        .map(|(name, costs)| (model(name), costs.map(dollars).to_vec()));
    let unknown = (0..30).map(|day| {
        if day == 4 || day == 16 {
            unpriced(1_550_000)
        } else {
            Cost::ZERO
        }
    });
    let stacks = stacks.chain([(Group::Model(None), unknown.collect())]).collect();
    Answer::new(30, BucketSize::Day, stacks)
}

pub fn by_project() -> Answer {
    let stacks = PROJECTS.iter().enumerate().map(|(place, (name, share))| {
        let costs = (0..30).map(|day| {
            let total: f64 = MODELS.iter().filter_map(|(_, costs)| costs.get(day)).sum();
            dollars(total * share * (0.4 + 1.2 * noise(place, day)))
        });
        (project(name), costs.collect())
    });
    Answer::new(30, BucketSize::Day, stacks.collect())
}

pub fn many_projects(projects: usize, days: i64, size: BucketSize) -> Answer {
    let period = last_days(days);
    let count = starts(period, size, &TimeZone::UTC).len();
    let stacks = (0..projects).map(|place| {
        let name = PROJECTS
            .get(place)
            .map_or_else(|| format!("project-{place}"), |(name, _)| (*name).to_owned());
        let costs = (0..count).map(|bucket| {
            if noise(place + 100, bucket) < 0.2 {
                Cost::ZERO
            } else {
                dollars(40.0 / (place + 1) as f64 * noise(place, bucket))
            }
        });
        (project(&name), costs.collect())
    });
    Answer::new(days, size, stacks.collect())
}

pub fn hours() -> Answer {
    let shares = [0.6, 0.35, 0.05];
    let stacks = MODELS.iter().skip(3).zip(shares).enumerate();
    let stacks = stacks.map(|(place, ((name, _), share))| {
        let costs = (0..48).map(|hour| {
            let is_work = (8..19).contains(&(hour % 24)) && hour < 41;
            if is_work {
                dollars(9.0 * share * noise(place, hour))
            } else {
                Cost::ZERO
            }
        });
        (model(name), costs.collect())
    });
    Answer::new(2, BucketSize::Hour, stacks.collect())
}

pub fn without_prices() -> Answer {
    let costs = (0..14).map(|day| {
        if day % 5 == 3 {
            Cost::ZERO
        } else {
            unpriced(40_000 * (day + 1))
        }
    });
    let stacks = vec![(model("somebody-elses-model"), costs.collect())];
    Answer::new(14, BucketSize::Day, stacks)
}

pub fn single_day() -> Answer {
    let long = "a-very-long-name-".repeat(12);
    let stacks = vec![
        (project("tidewater"), vec![dollars(1843.5)]),
        (project("lantern-api"), vec![dollars(0.01)]),
        (project(&long), vec![dollars(0.02)]),
    ];
    Answer::new(1, BucketSize::Day, stacks)
}

pub fn nothing() -> Answer {
    let mut answer = Answer::new(1, BucketSize::Day, Vec::new());
    let overview = &mut answer.overview;
    overview.period = None;
    overview.cost_over_time.buckets.clear();
    overview.concurrent_sessions.peaks.clear();
    overview.activity = ActivityHeatmap::default();
    answer
}
