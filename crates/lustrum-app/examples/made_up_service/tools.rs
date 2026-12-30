//! The made-up numbers of Tools: thirty days up to 29 December 2026, of which a filter by date takes its part.

use std::cmp::Reverse;

use jiff::{ToSpan, civil::Date, tz::TimeZone};
use lustrum_model::{
    BucketSize, CallList, DescriptorChoice, DescriptorOrder, DescriptorRow, Filter, FirstOf, ListedCall, NamedSession,
    NamedSubagent, Outcome, Period, ResultSizes, SessionKey, ThreadId, Timestamp, Tool, ToolBucket, ToolDetail,
    ToolKind, ToolReport, ToolRequest, ToolRow, ToolSeries, ToolTime, ToolTotals,
};

const FIRST: Date = Date::constant(2026, 11, 30);
const LAST: Date = Date::constant(2026, 12, 29);
const HOUR: i64 = 60 * 60 * 1000;

/// How much was done on each of the thirty days.
const DAYS: [u64; 30] = [
    63, 53, 63, 66, 27, 4, 4, 36, 62, 36, 34, 31, 0, 2, 55, 47, 34, 45, 32, 6, 8, 26, 92, 33, 30, 65, 0, 0, 50, 66,
];

/// Name, kind, server, calls, failed, denied, unfinished, p50, p95 and average in milliseconds, bytes of a result, and
/// exactly timed calls of a thousand.
type Made = (
    &'static str,
    ToolKind,
    Option<&'static str>,
    u64,
    u64,
    u64,
    u64,
    [u64; 3],
    Option<u64>,
    u64,
);

#[rustfmt::skip]
const TOOLS: [Made; 27] = [
    ("Bash", ToolKind::Shell, None, 4126, 61, 7, 3, [1120, 42_600, 16_740], Some(5187), 410),
    ("Read", ToolKind::FileRead, None, 2388, 5, 0, 0, [30, 310, 454], Some(40_285), 300),
    ("Edit", ToolKind::FileEdit, None, 1204, 8, 4, 0, [50, 460, 118], Some(257), 280),
    ("Grep", ToolKind::Search, None, 897, 2, 0, 0, [60, 440, 144], Some(3456), 0),
    ("Write", ToolKind::FileEdit, None, 402, 6, 0, 0, [70, 620, 144], Some(224), 310),
    ("WebFetch", ToolKind::Web, None, 164, 3, 9, 0, [3200, 26_600, 5310], Some(11_585), 120),
    ("Agent", ToolKind::Subagent, None, 151, 1, 0, 2, [2860, 35_900, 12_370], Some(1324), 500),
    ("Glob", ToolKind::Search, None, 143, 0, 0, 0, [60, 520, 112], Some(2937), 0),
    ("AskUserQuestion", ToolKind::Question, None, 118, 0, 0, 0, [75_000, 1_526_000, 336_600], Some(1186), 1000),
    ("mcp__playwright__browser_click", ToolKind::Mcp, Some("playwright"), 86, 4, 0, 0, [480, 3100, 1093], Some(6976), 90),
    ("Skill", ToolKind::Other, None, 61, 0, 0, 0, [50, 1460, 150], Some(820), 0),
    ("mcp__context7__query-docs", ToolKind::Mcp, Some("context7"), 57, 0, 0, 0, [2500, 20_600, 4175], Some(47_368), 0),
    ("mcp__plugin_playwright_playwright__browser_snapshot", ToolKind::Mcp, Some("plugin_playwright_playwright"), 52, 0, 0, 0, [310, 1900, 605], Some(92_307), 0),
    ("WebSearch", ToolKind::Web, None, 44, 0, 0, 0, [6820, 18_300, 7727], Some(4772), 0),
    ("TaskStop", ToolKind::Other, None, 38, 1, 0, 0, [20, 300, 37], Some(789), 0),
    ("NotebookEdit", ToolKind::FileEdit, None, 21, 0, 0, 0, [80, 400, 124], Some(952), 0),
    ("mcp__context7__resolve-library-id", ToolKind::Mcp, Some("context7"), 19, 0, 0, 0, [2200, 9600, 2726], Some(15_789), 0),
    ("mcp__plugin_playwright_playwright__browser_network_requests", ToolKind::Mcp, Some("plugin_playwright_playwright"), 17, 2, 0, 0, [1300, 6800, 1788], None, 0),
    ("mcp__claude_ai_Google_Calendar__suggest_time", ToolKind::Mcp, Some("claude_ai_Google_Calendar"), 14, 1, 0, 0, [820, 1400, 900], Some(2400), 0),
    ("PowerShell", ToolKind::Shell, None, 12, 1, 0, 0, [900, 14_000, 3100], Some(4100), 500),
    ("Workflow", ToolKind::Subagent, None, 9, 0, 0, 0, [70, 1380, 367], Some(1111), 0),
    ("ExitPlanMode", ToolKind::Question, None, 7, 0, 0, 0, [41_200, 310_000, 69_000], Some(1428), 1000),
    ("mcp__playwright__browser_console_messages", ToolKind::Mcp, Some("playwright"), 5, 0, 0, 0, [90, 240, 120], Some(900), 0),
    ("Monitor", ToolKind::Other, None, 4, 0, 0, 0, [60, 90, 70], Some(300), 0),
    ("mcp__linear__save_issue", ToolKind::Mcp, Some("linear"), 3, 0, 3, 0, [0, 0, 0], None, 0),
    ("ListMcpResourcesTool", ToolKind::Other, None, 2, 0, 0, 2, [0, 0, 0], None, 0),
    ("KillShell", ToolKind::Other, None, 1, 0, 0, 0, [20, 20, 20], Some(60), 1000),
];

/// What the shell was called with, how often in ten thousand calls, how much of the failures, and its times.
type Called = (&'static str, u64, u64, [u64; 3]);

#[rustfmt::skip]
const COMMANDS: [Called; 43] = [
    ("cargo build", 940, 90, [14_800, 161_000, 58_800]),
    ("cargo test", 826, 310, [11_200, 118_000, 51_400]),
    ("cargo clippy", 519, 40, [9600, 64_000, 27_500]),
    ("Bash", 732, 60, [2500, 140_000, 18_100]),
    ("npm run", 233, 30, [7100, 72_000, 23_900]),
    ("python", 456, 20, [900, 31_000, 5700]),
    ("git push", 148, 10, [3400, 12_000, 4950]),
    ("rg", 1488, 0, [120, 900, 313]),
    ("git status", 870, 0, [60, 300, 90]),
    ("git diff", 640, 0, [80, 420, 130]),
    ("ls", 520, 5, [20, 90, 40]),
    ("git commit", 330, 12, [900, 6200, 1900]),
    ("git log", 310, 0, [70, 350, 110]),
    ("cat", 260, 8, [20, 110, 40]),
    ("sed", 210, 0, [30, 160, 60]),
    ("cargo fmt", 180, 4, [1200, 3900, 1600]),
    ("find", 160, 6, [240, 4100, 900]),
    ("git add", 150, 0, [60, 200, 80]),
    ("cargo nextest", 120, 30, [16_000, 90_000, 33_000]),
    ("just check", 110, 20, [62_000, 210_000, 88_000]),
    ("gh pr", 90, 5, [1100, 4300, 1700]),
    ("gh run", 80, 4, [1500, 60_000, 9000]),
    ("git rebase", 70, 9, [300, 2400, 600]),
    ("git stash", 60, 0, [90, 400, 130]),
    ("head", 50, 0, [20, 80, 30]),
    ("mkdir", 48, 0, [20, 70, 30]),
    ("wc", 44, 0, [20, 90, 30]),
    ("curl", 40, 6, [600, 5200, 1300]),
    ("git worktree", 36, 1, [700, 2900, 1000]),
    ("docker compose", 32, 5, [5200, 48_000, 12_000]),
    ("npm install", 28, 2, [9100, 41_000, 15_000]),
    ("node", 26, 3, [400, 7600, 1500]),
    ("cargo run", 24, 4, [3100, 58_000, 12_000]),
    ("git show", 22, 0, [70, 300, 100]),
    ("rm", 20, 0, [20, 100, 40]),
    ("cp", 18, 0, [20, 90, 30]),
    ("sqlite3", 16, 2, [130, 900, 260]),
    ("jq", 14, 1, [30, 120, 50]),
    ("cargo doc", 12, 0, [21_000, 74_000, 30_000]),
    ("uv run", 10, 1, [800, 9000, 2300]),
    ("terraform plan", 8, 1, [11_000, 39_000, 16_000]),
    ("make", 6, 0, [4000, 12_000, 5100]),
    ("tar", 4, 0, [300, 900, 400]),
];

#[rustfmt::skip]
const OTHERS: [(&str, &[Called]); 5] = [
    ("PowerShell", &[("PowerShell", 60, 1, [1400, 14_000, 4100]), ("Get-ChildItem", 40, 0, [300, 900, 400])]),
    ("Agent", &[("general-purpose", 60, 1, [3100, 37_000, 14_000]), ("Explore", 34, 0, [2200, 9000, 3100]), ("code-reviewer", 6, 0, [2900, 12_000, 4400])]),
    ("Skill", &[("commit", 40, 0, [50, 1460, 160]), ("frontend-design:frontend-design", 12, 0, [40, 90, 50]), ("trim-comments", 9, 0, [50, 80, 60])]),
    ("WebFetch", &[("docs.rs", 70, 1, [2900, 21_000, 4600]), ("github.com", 52, 1, [3300, 26_600, 5900]), ("doc.rust-lang.org", 30, 0, [2800, 9000, 3400]), ("developer.mozilla.org", 12, 1, [3900, 14_000, 5200])]),
    ("NotebookEdit", &[(r"C:\work\fieldnotes\analysis\tides.ipynb", 21, 0, [80, 400, 124])]),
];

const FOLDERS: [&str; 5] = [
    r"C:\work\tidewater\crates\tide-importer\src\stations",
    r"C:\work\tidewater\crates\tide-model\src",
    r"C:\work\lantern-api\services\pairing\src\handlers",
    "/home/you/harbour-docs/docs/handbook/mooring",
    r"C:\work\tidewater\.worktrees\batch-import\crates\tide-importer\src\stations",
];
const FILES: [&str; 20] = [
    "importer.rs",
    "mod.rs",
    "tests.rs",
    "readings.rs",
    "lib.rs",
    "schedule.rs",
    "a_station_that_stopped_reporting.rs",
    "main.rs",
    "errors.rs",
    "paging.rs",
    "retries.rs",
    "Cargo.toml",
    "queue.rs",
    "index.md",
    "tides.rs",
    "buoys.rs",
    "units.rs",
    "clock.rs",
    "client.rs",
    "depths.rs",
];
const FILES_IN_ALL: u64 = 1729;

const TITLES: [Option<&str>; 9] = [
    Some("Rebuild the search index in the background"),
    Some("Move the tide tables to the new importer"),
    Some("Split the pairing service from the gateway"),
    Some("Import buoy readings in batches"),
    Some("Retry failed webhooks with a delay"),
    Some("Replace the date parser"),
    Some("Check every link in the handbook"),
    Some("Find out why the nightly import of station readings sometimes doubles the rows of the last hour"),
    None,
];

/// As if every tool but those of the web were used in every project.
pub fn report(filter: &Filter, is_empty: bool) -> ToolReport {
    let period = period(filter);
    let mut rows: Vec<_> = TOOLS
        .iter()
        .filter(|_| !is_empty)
        .filter(|made| made.1 != ToolKind::Web || filter.projects.is_empty())
        .map(|made| ToolRow {
            tool: Tool {
                name: made.0.to_owned(),
                kind: made.1,
                mcp_server: made.2.map(str::to_owned),
            },
            totals: over_days(made, period).into_iter().fold(ToolTotals::ZERO, add),
        })
        .filter(|row| row.totals.calls > 0)
        .collect();
    rows.sort_by(|one, other| {
        let calls = |row: &ToolRow| Reverse(row.totals.calls);
        (calls(one), &one.tool.name).cmp(&(calls(other), &other.tool.name))
    });
    ToolReport {
        period: Some(period),
        total: rows.iter().map(|row| row.totals).fold(ToolTotals::ZERO, add),
        rows,
    }
}

pub fn tool(request: &ToolRequest) -> ToolDetail {
    let period = period(&request.filter);
    let is_left_out = |made: &&Made| made.1 == ToolKind::Web && !request.filter.projects.is_empty();
    let made = TOOLS.iter().find(|made| made.0 == request.name);
    let whole = made.filter(|made| !is_left_out(made)).copied();
    let (bucket_size, starts) = starts(period);
    let days = whole.map(|whole| over_days(&whole, period)).unwrap_or_default();
    let of_tool = days.iter().copied().fold(ToolTotals::ZERO, add);
    let mut descriptors = descriptors(&request.name, &of_tool);
    let chosen = |row: &&DescriptorRow| match &request.descriptor {
        DescriptorChoice::Any => true,
        DescriptorChoice::Without => row.descriptor.is_none(),
        DescriptorChoice::Only(descriptor) => row.descriptor.as_ref() == Some(descriptor),
    };
    let totals = if request.descriptor == DescriptorChoice::Any {
        of_tool
    } else {
        descriptors
            .iter()
            .find(chosen)
            .map_or(ToolTotals::ZERO, |row| row.totals)
    };
    let weights: Vec<_> = starts
        .iter()
        .enumerate()
        .map(|(place, _)| match bucket_size {
            BucketSize::Hour => u64::from((8..16).contains(&(place % 24))) * (1 + noise(place, 1) % 9),
            _ => days.get(place).map_or(0, |day| day.calls),
        })
        .collect();
    let buckets = divided(&totals, &weights);
    let buckets = starts
        .iter()
        .zip(buckets)
        .map(|(&starts_at, totals)| ToolBucket { starts_at, totals });
    let buckets = buckets.collect();
    let (calls, sessions) = calls(request, &totals, &descriptors, period);
    sort(&mut descriptors, request.descriptors_by);
    let all = if request.name == "Read" && of_tool.calls > 1000 {
        FILES_IN_ALL
    } else {
        descriptors.len() as u64
    };
    descriptors.truncate(FirstOf::<DescriptorRow>::MOST);
    ToolDetail {
        period: Some(period),
        totals,
        over_time: ToolSeries { bucket_size, buckets },
        descriptors: FirstOf {
            total: all,
            first: descriptors,
        },
        calls,
        sessions,
    }
}

fn period(filter: &Filter) -> Period {
    let first = filter.dates.first.map_or(FIRST, |first| first.clamp(FIRST, LAST));
    let last = filter.dates.last.map_or(LAST, |last| last.clamp(FIRST, LAST));
    Period { first, last }
}

fn days(period: Period) -> impl Iterator<Item = Date> {
    period.first.series(1.day()).take_while(move |day| *day <= period.last)
}

fn midnight(day: Date) -> Timestamp {
    let midnight = TimeZone::UTC.to_timestamp(day.at(0, 0, 0, 0));
    midnight.map_or(0, |midnight| midnight.as_millisecond())
}

fn starts(period: Period) -> (BucketSize, Vec<Timestamp>) {
    let midnights: Vec<_> = days(period).map(midnight).collect();
    if midnights.len() > 2 {
        return (BucketSize::Day, midnights);
    }
    let hours = midnights
        .iter()
        .flat_map(|midnight| (0..24).map(move |hour| midnight + hour * HOUR));
    (BucketSize::Hour, hours.collect())
}

fn noise(one: usize, other: usize) -> u64 {
    let mut mixed = (one as u64) << 32 | other as u64;
    for factor in [0xff51_afd7_ed55_8ccd, 0xc4ce_b9fe_1a85_ec53] {
        mixed = (mixed ^ mixed >> 33).wrapping_mul(factor);
    }
    mixed >> 40
}

/// Divides an amount by weights without losing any of it.
fn divide(amount: u64, weights: &[u64]) -> Vec<u64> {
    let all: u64 = weights.iter().sum::<u64>().max(1);
    let mut before = 0;
    let mut given = 0;
    let parts = weights.iter().map(|weight| {
        before += weight;
        let up_to_here = amount * before / all;
        let part = up_to_here - given;
        given = up_to_here;
        part
    });
    parts.collect()
}

fn over_days(made: &Made, period: Period) -> Vec<ToolTotals> {
    let &(_, _, _, calls, failed, denied, unfinished, times, bytes, exactly_timed) = made;
    let finished = calls - denied - unfinished;
    let of_all = totals_of(
        [finished - failed, failed, denied, unfinished],
        times,
        bytes,
        exactly_timed,
    );
    let in_all = divided(&of_all, &DAYS);
    let period: Vec<_> = days(period).collect();
    let on_day = FIRST.series(1.day()).zip(in_all);
    on_day
        .filter(|(day, _)| period.contains(day))
        .map(|(_, totals)| totals)
        .collect()
}

fn totals_of(
    [succeeded, failed, denied, unfinished]: [u64; 4],
    [p50_ms, p95_ms, average_ms]: [u64; 3],
    bytes: Option<u64>,
    exactly_timed: u64,
) -> ToolTotals {
    let finished = succeeded + failed;
    let exactly_timed_calls = finished * exactly_timed / 1000;
    let is_any_exact = exactly_timed_calls > 0;
    ToolTotals {
        calls: finished + denied + unfinished,
        succeeded,
        failed,
        denied,
        time: (finished > 0).then_some(ToolTime {
            total_ms: average_ms * finished,
            p50_ms,
            p95_ms,
            exactly_timed_calls,
            exact_p50_ms: is_any_exact.then_some(p50_ms * 7 / 8),
            exact_p95_ms: is_any_exact.then_some(p95_ms * 3 / 4),
        }),
        results: bytes.filter(|_| finished > 0).map(|bytes| ResultSizes {
            total_bytes: bytes * finished,
            largest_bytes: bytes * 9,
        }),
    }
}

fn divided(all: &ToolTotals, weights: &[u64]) -> Vec<ToolTotals> {
    let [succeeded, failed, denied, unfinished] =
        [all.succeeded, all.failed, all.denied, all.unfinished()].map(|amount| divide(amount, weights));
    let finished = all.succeeded + all.failed;
    let parts = succeeded
        .into_iter()
        .zip(failed)
        .zip(denied.into_iter().zip(unfinished));
    let parts = parts
        .enumerate()
        .map(|(place, ((succeeded, failed), (denied, unfinished)))| {
            let varied = |time: u64| time * (60 + noise(place, 2) % 80) / 100;
            let times = all.time.map_or([0; 3], |time| {
                [
                    varied(time.p50_ms),
                    varied(time.p95_ms),
                    time.total_ms / finished.max(1),
                ]
            });
            let exactly_timed = all
                .time
                .map_or(0, |time| time.exactly_timed_calls * 1000 / finished.max(1));
            let bytes = all.results.map(|results| results.total_bytes / finished.max(1));
            totals_of([succeeded, failed, denied, unfinished], times, bytes, exactly_timed)
        });
    parts.collect()
}

/// The percentiles of two parts can't be added, so the larger ones stand for both.
fn add(one: ToolTotals, other: ToolTotals) -> ToolTotals {
    let time = match (one.time, other.time) {
        (Some(one), Some(other)) => Some(ToolTime {
            total_ms: one.total_ms + other.total_ms,
            p50_ms: one.p50_ms.max(other.p50_ms),
            p95_ms: one.p95_ms.max(other.p95_ms),
            exactly_timed_calls: one.exactly_timed_calls + other.exactly_timed_calls,
            exact_p50_ms: one.exact_p50_ms.max(other.exact_p50_ms),
            exact_p95_ms: one.exact_p95_ms.max(other.exact_p95_ms),
        }),
        (one, other) => one.or(other),
    };
    let results = match (one.results, other.results) {
        (Some(one), Some(other)) => Some(ResultSizes {
            total_bytes: one.total_bytes + other.total_bytes,
            largest_bytes: one.largest_bytes.max(other.largest_bytes),
        }),
        (one, other) => one.or(other),
    };
    ToolTotals {
        calls: one.calls + other.calls,
        succeeded: one.succeeded + other.succeeded,
        failed: one.failed + other.failed,
        denied: one.denied + other.denied,
        time,
        results,
    }
}

/// All of the tool's calls, by what they were made with.
fn descriptors(tool: &str, of_tool: &ToolTotals) -> Vec<DescriptorRow> {
    let files;
    let made: Vec<(Option<&str>, u64, u64, [u64; 3])> = match tool {
        "Bash" => of_made(&COMMANDS),
        "Read" | "Edit" | "Write" => {
            files = (0..FOLDERS.len() * FILES.len()).map(file).collect::<Vec<_>>();
            let rows = files.iter().enumerate().map(|(place, path)| {
                let calls = 400 / (place as u64 + 4) + 1;
                let time = 30 + noise(place, 3) % 200;
                (
                    Some(path.as_str()),
                    calls,
                    noise(place, 4) % 3,
                    [time, time * 6, time * 2],
                )
            });
            rows.collect()
        }
        _ => match OTHERS.iter().find(|(name, _)| *name == tool) {
            Some((_, called)) => of_made(called),
            None => vec![(
                None,
                1,
                1,
                of_tool.time.map_or([0; 3], |time| [time.p50_ms, time.p95_ms, 0]),
            )],
        },
    };
    let calls: Vec<_> = made.iter().map(|(_, calls, ..)| *calls).collect();
    let failures: Vec<_> = made.iter().map(|(_, _, failures, _)| *failures).collect();
    let succeeded = divide(of_tool.succeeded, &calls);
    let failed = divide(of_tool.failed, &failures);
    let [denied, unfinished] = [of_tool.denied, of_tool.unfinished()].map(|amount| divide(amount, &calls));
    let finished = (of_tool.succeeded + of_tool.failed).max(1);
    let exactly_timed = of_tool
        .time
        .map_or(0, |time| time.exactly_timed_calls * 1000 / finished);
    let bytes = of_tool.results.map(|results| results.total_bytes / finished);
    let counts = succeeded
        .into_iter()
        .zip(failed)
        .zip(denied.into_iter().zip(unfinished));
    let rows = made
        .iter()
        .zip(counts)
        .map(
            |((name, _, _, times), ((succeeded, failed), (denied, unfinished)))| DescriptorRow {
                descriptor: name.map(str::to_owned),
                totals: totals_of([succeeded, failed, denied, unfinished], *times, bytes, exactly_timed),
            },
        );
    rows.filter(|row| row.totals.calls > 0).collect()
}

fn of_made<'a>(called: &[(&'a str, u64, u64, [u64; 3])]) -> Vec<(Option<&'a str>, u64, u64, [u64; 3])> {
    let known = called
        .iter()
        .map(|&(name, calls, failures, times)| (Some(name), calls, failures, times));
    known.collect()
}

fn file(place: usize) -> String {
    let folder = FOLDERS.get(place % FOLDERS.len()).copied().unwrap_or_default();
    let name = FILES.get(place / FOLDERS.len()).copied().unwrap_or_default();
    let separator = if folder.starts_with('/') { '/' } else { '\\' };
    format!("{folder}{separator}{name}")
}

fn sort(rows: &mut [DescriptorRow], by: DescriptorOrder) {
    let value = |row: &DescriptorRow| {
        let totals = &row.totals;
        let time = |of: fn(ToolTime) -> u64| totals.time.map(|time| of(time) as f64);
        match by {
            DescriptorOrder::Calls => Some(totals.calls as f64),
            DescriptorOrder::FailureRate => totals.failure_rate(),
            DescriptorOrder::P50 => time(|time| time.p50_ms),
            DescriptorOrder::P95 => time(|time| time.p95_ms),
            DescriptorOrder::TotalTime => time(|time| time.total_ms),
        }
    };
    let or_least = |row: &DescriptorRow| value(row).unwrap_or(-1.);
    rows.sort_by(|one, other| {
        let order = or_least(other).total_cmp(&or_least(one));
        order.then(other.totals.calls.cmp(&one.totals.calls))
    });
}

fn calls(
    request: &ToolRequest,
    totals: &ToolTotals,
    descriptors: &[DescriptorRow],
    period: Period,
) -> (FirstOf<ListedCall>, Vec<NamedSession>) {
    let finished = totals.succeeded + totals.failed;
    let total = match request.calls {
        CallList::Slowest => finished,
        CallList::Failed => totals.failed,
        CallList::Denied => totals.denied,
        CallList::LargestResults if totals.results.is_none() => 0,
        CallList::LargestResults => finished - finished / 150,
    };
    let with_calls: Vec<_> = days(period)
        .filter(|day| {
            let place = FIRST.until(*day).map_or(0, |since| since.get_days());
            DAYS.get(place as usize).is_some_and(|calls| *calls > 0)
        })
        .collect();
    let mut calls: Vec<_> = (0..total.min(FirstOf::<ListedCall>::MOST as u64) as usize)
        .map(|place| call(place, request, totals, descriptors, &with_calls))
        .collect();
    if matches!(request.calls, CallList::Failed | CallList::Denied) {
        calls.sort_by_key(|call| Reverse(call.started_at));
    }
    let mut sessions: Vec<_> = (0..TITLES.len()).map(named_session).collect();
    sessions.retain(|named| calls.iter().any(|call| call.session == named.session));
    sessions.sort_by(|one, other| one.session.cmp(&other.session));
    (FirstOf { total, first: calls }, sessions)
}

fn call(
    place: usize,
    request: &ToolRequest,
    totals: &ToolTotals,
    descriptors: &[DescriptorRow],
    days: &[Date],
) -> ListedCall {
    let day = days
        .get(noise(place, 5) as usize % days.len().max(1))
        .copied()
        .unwrap_or(LAST);
    let descriptor = match &request.descriptor {
        DescriptorChoice::Only(descriptor) => Some(descriptor.clone()),
        DescriptorChoice::Without => None,
        DescriptorChoice::Any => {
            let often = descriptors.len().clamp(1, 6);
            let row = descriptors.get(noise(place, 6) as usize % often);
            row.and_then(|row| row.descriptor.clone())
        }
    };
    let outcome = match request.calls {
        CallList::Denied => Outcome::Denied,
        CallList::Failed => Outcome::Failed,
        _ if totals.failed > 0 && place % 11 == 3 => Outcome::Failed,
        CallList::Slowest | CallList::LargestResults => Outcome::Succeeded,
    };
    let time = totals.time.filter(|_| outcome != Outcome::Denied);
    let slowest = time.map(|time| time.p95_ms * 9 / (place as u64 + 1) + time.p95_ms);
    let elapsed_ms = match request.calls {
        CallList::Slowest => slowest,
        _ => time.map(|time| time.p50_ms + noise(place, 7) % time.p95_ms.max(1)),
    };
    let results = totals.results.filter(|_| outcome != Outcome::Denied);
    ListedCall {
        session: key(noise(place, 8) as usize % TITLES.len()),
        thread: if place % 4 == 2 {
            ThreadId::Subagent("explore".to_owned())
        } else {
            ThreadId::Main
        },
        id: format!("call-{place}"),
        descriptor,
        started_at: midnight(day) + 8 * HOUR + (noise(place, 9) as i64 % (8 * HOUR)),
        outcome,
        elapsed_ms,
        has_exact_start: totals.time.is_some_and(|time| time.exactly_timed_calls > 0) && place % 5 != 2,
        result_bytes: results.map(|results| results.largest_bytes / (place as u64 + 1) + 40),
    }
}

fn key(session: usize) -> SessionKey {
    SessionKey {
        agent_type: "claude-code".to_owned(),
        id: format!("made-up-{session}"),
    }
}

fn named_session(session: usize) -> NamedSession {
    let projects = ["harbour-docs", "tidewater", "lantern-api"];
    NamedSession {
        session: key(session),
        title: TITLES.get(session).copied().flatten().map(str::to_owned),
        project: projects
            .get(session % projects.len())
            .map(|project| super::project(project)),
        subagents: vec![NamedSubagent {
            id: "explore".to_owned(),
            subagent_type: Some("Explore".to_owned()),
        }],
    }
}
