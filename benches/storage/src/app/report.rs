use std::time::Duration;

use super::{
    Launches,
    measured::{Change, Kind, Launch},
    times_of,
};
use crate::output::{TIMING_COLUMNS, Timings, milliseconds, print_table};

/// The longest wait for a screen that is refreshed 60 times a second.
pub const REFRESH: Duration = Duration::from_micros(16_667);

const LAUNCH_LIMIT: Duration = Duration::from_millis(500);

/// What the menu calls the dates, what they stand for, and how long a change may take.
const RANGES: [(&str, &str, Duration); 3] = [
    ("Last 7 days", "7 days", Duration::from_millis(100)),
    ("Last 30 days", "30 days", Duration::from_millis(150)),
    ("All time", "all time", Duration::from_secs(3)),
];

const PAGES: [&str; 4] = ["Overview", "Sessions", "Tools", "Efficiency"];

const KINDS: [(Kind, &str); 2] = [(Kind::OtherDates, "other dates on"), (Kind::Opening, "opening")];

type Step = (&'static str, fn(&Launch) -> Duration);

const STEPS: [Step; 8] = [
    ("`main` begins", |launch| launch.main),
    ("Connected to the service", |launch| launch.connected),
    ("GPUI has started", |launch| launch.begun),
    ("Window open", |launch| launch.window),
    ("Overview asked for", |launch| launch.asked),
    ("First frame, without numbers", |launch| launch.first_frame),
    ("Overview answered", |launch| launch.answered),
    ("Frame with the numbers", |launch| launch.drawn),
];

pub fn hidden(launches: &Launches, changes: &[Change]) {
    print_targets(target_rows(launches, changes, REFRESH));
    println!(
        "In this table, every number but the measured median has {} ms on top. That is the longest wait for the next \
         refresh of a screen with 60 Hz, which a hidden window doesn't have. The average wait is half of it. Showing \
         the window and the work of the graphics card are in no number.\n\n\
         This isn't `lustrum-app` itself, but a program with the same window and data. It also records elements for \
         tests at every frame, its clock stands still, and it has no log and no terminal. Only `just bench-app visible` \
         settles whether the target for the launch is met. It also times the changes on the screen.\n",
        milliseconds(REFRESH)
    );
    print_conditions();
    print_steps(launches, "without a refresh, ");
    print_changes(changes, "without a refresh, ");
}

fn print_changes(changes: &[Change], left_out: &str) {
    println!("## Changes of page and filter\n");
    println!(
        "Times in ms from the click, {left_out}with the worker running. A page is opened when it has only \
         seen other dates. Tools is there once both its table and the chosen tool are. Everything was asked once \
         before. No other part of the filter is changed, and no session is opened.\n"
    );
    let mut rows = Vec::new();
    for (dates, range, _) in RANGES {
        for (name, changes) in kinds_of(changes, dates) {
            let answered: Timings = changes.iter().map(|change| change.answered).collect();
            let answered = [milliseconds(answered.median())];
            rows.push([&[range.to_owned(), name][..], &answered, &drawn(&changes).cells()].concat());
        }
    }
    let header = [&["Range", "Change", "Median until the answer"][..], &TIMING_COLUMNS].concat();
    print_table(2, &header, rows);
}

pub fn visible(launches: &Launches, changes: &[Change], first_frame_of_program: Timings) {
    print_targets(target_rows(launches, changes, Duration::ZERO));
    println!("The windows showed, so nothing is added: a frame counts once it was handed to the system.\n");
    print_conditions();
    print_steps(launches, "");
    print_changes(changes, "");

    println!("## First frame of the program itself\n");
    println!(
        "Times in ms from the start of the process. The numbers above come from a program with the same window and \
         data as `lustrum-app`, which also has what tests need. If both are alike here, its launches hold for \
         `lustrum-app`. Its changes also include recording the elements of a page with numbers, which isn't compared.\n"
    );
    let rows = [
        ("`lustrum-app`", first_frame_of_program),
        ("Program above", times_of(&launches.warm, |launch| launch.first_frame)),
    ];
    let rows = rows.map(|(name, times)| [&[name.to_owned()][..], &times.cells()].concat());
    print_table(1, &[&["First frame"][..], &TIMING_COLUMNS].concat(), rows);
}

/// Every kind of change to these dates, with its name.
fn kinds_of<'a>(changes: &'a [Change], dates: &'a str) -> impl Iterator<Item = (String, Vec<&'a Change>)> {
    let kinds = PAGES
        .iter()
        .flat_map(|page| KINDS.map(|(kind, name)| (page, kind, name)));
    kinds.map(move |(page, kind, name)| {
        let is_wanted = |change: &&Change| change.page == *page && change.kind == kind && change.dates == dates;
        (format!("{name} {page}"), changes.iter().filter(is_wanted).collect())
    })
}

fn drawn(changes: &[&Change]) -> Timings {
    changes.iter().map(|change| change.drawn).collect()
}

/// Of the changes to each range, only the slowest kind.
fn target_rows(launches: &Launches, changes: &[Change], added: Duration) -> Vec<Vec<String>> {
    let mut rows = launch_rows(launches, added);
    rows.extend(RANGES.iter().filter_map(|&(dates, range, limit)| {
        let (name, times) = kinds_of(changes, dates).max_by_key(|(_, changes)| drawn(changes).median())?;
        let name = format!("Page or filter change, {range}. The slowest is {name}");
        Some(target_row(name, limit, &drawn(&times), added))
    }));
    rows
}

fn launch_rows(launches: &Launches, added: Duration) -> Vec<Vec<String>> {
    let rows = [("running", &launches.warm), ("stopped", &launches.cold)];
    let rows = rows.map(|(worker, launches)| {
        let times = times_of(launches, |launch| launch.drawn);
        target_row(format!("Launch, worker {worker}"), LAUNCH_LIMIT, &times, added)
    });
    rows.into()
}

/// The median decides.
fn target_row(name: String, limit: Duration, times: &Timings, added: Duration) -> Vec<String> {
    let median = times.median() + added;
    let marked = |time: Duration| {
        let mark = if time > limit { " (over)" } else { "" };
        format!("{}{mark}", milliseconds(time))
    };
    vec![
        name,
        limit.as_millis().to_string(),
        times.count().to_string(),
        milliseconds(times.median()),
        marked(median),
        marked(times.percentile(95) + added),
        marked(times.percentile(100) + added),
        if median <= limit { "yes" } else { "no" }.to_owned(),
    ]
}

fn print_targets(rows: Vec<Vec<String>>) {
    println!("## Targets\n");
    println!(
        "Times in ms until the frame with the numbers. A target is met if the compared median is within the limit. \
         With fewer than 20 samples, p95 is the longest.\n"
    );
    let header = [
        "Target",
        "Limit",
        "Samples",
        "Measured median",
        "Compared median",
        "p95",
        "Longest",
        "Met",
    ];
    print_table(1, &header, rows);
}

fn print_conditions() {
    println!(
        "\"Now\" is the end of the dataset, at 18:00 on a Thursday. Nothing is collected meanwhile, and the files are \
         in the system's cache, so a launch after a restart of the computer isn't measured. While a session runs, the \
         worker also has commits to catch up on, which adds about 20 ms to each answer. `just bench-storage` measures \
         that.\n"
    );
}

fn print_steps(launches: &Launches, left_out: &str) {
    println!("## Where the time of a launch goes\n");
    println!(
        "Medians in ms from the start of the process until each step, {left_out}for an Overview of 30 days. The \
         app connects while GPUI starts, so the steps don't add up.\n"
    );
    let rows = STEPS.map(|(name, step)| {
        let median = |launches: &[Launch]| milliseconds(times_of(launches, step).median());
        vec![name.to_owned(), median(&launches.warm), median(&launches.cold)]
    });
    print_table(1, &["Step", "Worker running", "Worker stopped"], rows);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_median_with_what_is_added_decides() {
        let ms = Duration::from_millis;
        let times: Timings = [90, 80, 120].map(ms).into_iter().collect();
        let row = |added| target_row("Launch".to_owned(), ms(100), &times, added);
        assert_eq!(
            row(ms(10)),
            [
                "Launch",
                "100",
                "3",
                "90.0",
                "100.0",
                "130.0 (over)",
                "130.0 (over)",
                "yes"
            ]
        );
        let over = row(ms(11));
        assert_eq!((over[4].as_str(), over[7].as_str()), ("101.0 (over)", "no"));
    }
}
