use lustrum_model::{
    ActivityHeatmap, BucketSize, ConcurrentSessions, CostSeries, DateRange, Filter, Overview, OverviewRequest, StackBy,
    Timestamp, Totals,
};

pub fn request(now: Timestamp) -> OverviewRequest {
    OverviewRequest {
        filter: Filter::new("UTC", DateRange::default()),
        stack_by: StackBy::Model,
        now,
    }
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
