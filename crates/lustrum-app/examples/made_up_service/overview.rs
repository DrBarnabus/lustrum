//! The made-up numbers of the Overview.

use lustrum_model::{
    BreakdownRow, Cost, DateRange, Group, Overview, OverviewRequest, Period, PreviousPeriod, StackBy, Tokens, Totals,
    Usage,
};

use super::project;
use crate::made_up_charts;

const MILLION: u64 = 1_000_000;
const MINUTE: u64 = 60_000;
const NANODOLLARS_PER_CENT: u64 = 10_000_000;
/// Those of calls whose model isn't known.
const UNPRICED: u64 = 3_100_000;

/// Cents, and millions of tokens.
type Amount = (u64, f64);

const PROJECTS: [(&str, Amount); 9] = [
    ("tidewater", (47_067, 1070.)),
    ("lantern-api", (29_713, 673.)),
    ("harbour-docs", (26_787, 621.)),
    ("copperline", (10_066, 224.)),
    ("fieldnotes", (6906, 155.)),
    ("orrery", (5164, 116.)),
    ("papermill", (3990, 90.)),
    ("gazetteer", (1996, 44.)),
    ("windrose", (1404, 32.)),
];
const BRANCHES: [(Option<&str>, Amount); 5] = [
    (Some("feat/tide-importer"), (18_230, 412.)),
    (Some("main"), (15_102, 351.)),
    (Some("fix/double-rows"), (9641, 219.)),
    (Some("perf/station-query"), (3410, 74.)),
    (None, (684, 14.)),
];
const MODELS: [(&str, Amount); 6] = [
    ("claude-opus-5-5", (61_133, 1020.)),
    ("claude-sonnet-5-5", (29_314, 879.)),
    ("claude-opus-5-6", (24_173, 392.)),
    ("claude-sonnet-5-6", (12_070, 354.)),
    ("claude-fable-5-2", (5478, 52.5)),
    ("claude-haiku-5-5", (925, 329.)),
];
const SUBAGENTS: [(&str, Amount); 5] = [
    ("general-purpose", (18_766, 551.)),
    ("code-reviewer", (9583, 139.)),
    ("Plan", (5590, 51.5)),
    ("Explore", (3061, 285.)),
    ("test-runner", (1863, 78.8)),
];

pub fn overview(request: &OverviewRequest, is_empty: bool) -> Overview {
    if is_empty {
        let DateRange { first, last } = request.filter.dates;
        return Overview {
            period: first.zip(last).map(|(first, last)| Period { first, last }),
            ..made_up_charts::nothing().overview
        };
    }
    let answer = match request.stack_by {
        StackBy::Model => made_up_charts::by_model(),
        StackBy::Project => made_up_charts::by_project(),
    };
    let by_project = if request.filter.projects.len() == 1 {
        let branch = |(name, amount): (Option<&str>, Amount)| {
            let branch = Group::Branch {
                project: Some(project(PROJECTS[0].0)),
                branch: name.map(str::to_owned),
            };
            row(branch, amount, 0)
        };
        BRANCHES.map(branch).to_vec()
    } else {
        let of_project = |(name, amount): (&str, Amount)| {
            let unpriced = if name == "harbour-docs" { UNPRICED } else { 0 };
            row(Group::Project(Some(project(name))), amount, unpriced)
        };
        PROJECTS.map(of_project).to_vec()
    };
    let of_model = |(name, amount): (&str, Amount)| row(Group::Model(Some(name.to_owned())), amount, 0);
    let mut by_model = MODELS.map(of_model).to_vec();
    let mut unknown = row(Group::Model(None), (0, 3.1), UNPRICED);
    unknown.usage.cost.nanodollars = None;
    by_model.push(unknown);
    let of_type = |(name, amount): (&str, Amount)| row(Group::SubagentType(Some(name.to_owned())), amount, 0);
    let mut by_subagent = vec![row(Group::MainThread, (93_698, 1910.), 0)];
    by_subagent.extend(SUBAGENTS.map(of_type));
    by_subagent.push(row(Group::SubagentType(None), (532, 12.1), UNPRICED));
    Overview {
        totals: totals((133_093, 3_029_799_624, UNPRICED), 953, 7001, 318),
        previous: Some(PreviousPeriod {
            period: Period {
                first: jiff::civil::date(2026, 10, 31),
                last: jiff::civil::date(2026, 11, 29),
            },
            stops_at: Some(request.now - 30 * 24 * 60 * MINUTE as i64),
            totals: totals((107_586, 2_412_337_109, 0), 948, 6301, 287),
        }),
        by_project,
        by_model,
        by_subagent,
        ..answer.overview
    }
}

fn totals(
    (cents, tokens, unpriced_tokens): (u64, u64, u64),
    permille_read: u64,
    minutes: u64,
    sessions: u64,
) -> Totals {
    let cache_read = tokens / 1000 * permille_read;
    Totals {
        usage: Usage {
            cost: Cost {
                nanodollars: Some(cents * NANODOLLARS_PER_CENT),
                unpriced_tokens,
            },
            tokens: Tokens {
                input: tokens - cache_read,
                cache_read,
                ..Tokens::default()
            },
        },
        sessions,
        active_ms: minutes * MINUTE,
    }
}

fn row(group: Group, (cents, millions): Amount, unpriced_tokens: u64) -> BreakdownRow {
    let tokens = (millions * MILLION as f64) as u64;
    let sessions = cents / 400 + 1;
    BreakdownRow {
        group,
        usage: totals((cents, tokens, unpriced_tokens), 950, 0, 0).usage,
        sessions,
    }
}
