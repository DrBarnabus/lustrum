use jiff::{ToSpan, civil::Date};
use lustrum_model::{
    ActivityHeatmap, BucketSize, ConcurrentSessions, CostSeries, DateRange, Filter, Overview, OverviewRequest, Period,
    StackBy, Timestamp, Totals,
};

use super::TimeFrame;

pub fn request(now: Timestamp) -> OverviewRequest {
    OverviewRequest {
        filter: Filter::new("UTC", DateRange::default()),
        stack_by: StackBy::Model,
        now,
    }
}

/// Until 29 December 2026, of which half is over.
pub fn days(count: i64) -> (TimeFrame, impl Iterator<Item = Timestamp>) {
    const LAST: Date = Date::constant(2026, 12, 29);
    const DAY: Timestamp = 86_400_000;
    const LAST_START: Timestamp = 1_798_502_400_000;
    let period = Period {
        first: LAST.saturating_sub((count - 1).days()),
        last: LAST,
    };
    let frame = TimeFrame {
        filter: Filter::new("UTC", DateRange::default()),
        period: (count > 0).then_some(period),
        bucket_size: BucketSize::Day,
        now: LAST_START + DAY / 2,
    };
    (frame, (0..count).map(move |day| LAST_START - (count - 1 - day) * DAY))
}

pub fn overview() -> Overview {
    Overview {
        period: None,
        totals: Totals::ZERO,
        previous: None,
        cost_over_time: CostSeries {
            bucket_size: BucketSize::Day,
            buckets: Vec::new(),
            stacks: Vec::new(),
        },
        by_project: Vec::new(),
        by_model: Vec::new(),
        by_subagent: Vec::new(),
        activity: ActivityHeatmap::default(),
        concurrent_sessions: ConcurrentSessions {
            bucket_size: BucketSize::Day,
            peaks: Vec::new(),
        },
    }
}
