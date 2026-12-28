//! Each phase starts from the same database and the same copy, and prints what it finds as soon as it is done.

use std::{iter, time::Duration};

use lustrum_dataset::Spec;
use lustrum_model::{DateRange, Overview};
use lustrum_query::worker::{Answer, Request};
use lustrum_store::Store;

use crate::{
    error::Error,
    events::EventsByDay,
    home::{Home, Saved, copy_files, size},
    live::{Commits, Writer},
    memory::MEMORY_COLUMNS,
    output::{TIMING_COLUMNS, Timings, mebibytes, print_table},
    queries::{self, ROUNDS_BETWEEN_RESTARTS, Workers},
    requests::{self, CATCH_UP, NO_RANGE, Question},
};

/// What gathers in the 5 minutes that a worker waits before it stops, at 20 batches a second.
const BACKLOG_BATCHES: usize = 6_000;
const TIME_WITHOUT_A_PAUSE: Duration = Duration::from_secs(30);
/// Above what it has reached in any run, whatever its length, and below what it reaches if it only grows.
const LARGEST_LOG_WITHOUT_A_PAUSE_MIB: u32 = 25;

/// Builds and saves the copy that every phase starts with.
pub fn prepare(home: &Home, workers: &Workers, spec: Spec) -> Result<Overview, Error> {
    home.start_without_copy()?;
    let store = Store::open(home.data().database())?;
    let answer = workers.answer(&requests::overview(DateRange::default(), spec.end))?;
    drop(store);
    home.save_copy(Saved::Dataset)?;
    match answer {
        Answer::Overview(everything) => Ok(*everything),
        _ => Err(Error::Unexpected("an overview was answered with something else")),
    }
}

pub fn running(
    home: &Home,
    workers: &Workers,
    spec: Spec,
    samples: usize,
    questions: &[Question],
) -> Result<Vec<Timings>, Error> {
    eprintln!("Worker running");
    home.start()?;
    let sizes_before = sizes(home)?;
    let running = workers.while_running(home, spec, samples, questions)?;

    println!("## Queries with the worker running\n");
    println!(
        "Times in ms, from the request to its answer, while 20 batches a second are committed. There is always at \
         least one to catch up on. Everything was asked once before. With fewer than 20 samples, p95 is the longest. \
         An answer that takes over 10 s would have failed for a real client, but is waited for here.\n\n\
         \"Now\" is the end of the dataset, at 18:00 on a Thursday. Except for all time, an overview also reads the \
         previous period. Events are those of the dataset in whole days. They are counted without the filter on a \
         project or model, so such a request uses fewer.\n\n\
         For requests for a few days, the worker, the files and the live batches start again every \
         {ROUNDS_BETWEEN_RESTARTS} rounds, which adds {} events at most to the last 7 days. How a worker does after \
         hours of use isn't measured.\n",
        running.most_added
    );
    print_times(questions, &running.times);
    print_commits(&running.commits);
    println!("Memory of the worker in MiB. The highest is what was seen by looking every 20 ms.\n");
    let rows = [
        ("After requests for a few days", running.memory.afterwards),
        ("Highest during requests for a few days", running.memory.highest),
        ("Highest during requests for all time", running.peak_memory_for_all_time),
    ];
    let rows = rows.map(|(name, memory)| [&[name.to_owned()][..], &memory.cells()].concat());
    print_table(1, &[&["Worker"][..], &MEMORY_COLUMNS].concat(), rows);
    println!("Files in MiB, at the start and after the requests for all time.\n");
    let rows = ["SQLite database", "DuckDB copy"]
        .into_iter()
        .zip(sizes_before.into_iter().zip(sizes(home)?));
    let rows = rows.map(|(name, (before, after))| vec![name.to_owned(), mebibytes(before), mebibytes(after)]);
    print_table(1, &["File", "Before", "After"], rows);
    Ok(running.times)
}

/// SQLite can only start its log again at a moment when nobody reads it.
pub fn without_a_pause(home: &Home, workers: &Workers, spec: Spec, questions: &[Question]) -> Result<(), Error> {
    eprintln!("Worker without a pause");
    println!("## Requests without a pause\n");
    println!(
        "The same request for {} s, again as soon as it is answered, while 20 batches a second are committed. The log \
         is the largest that SQLite's write-ahead log became, in MiB. It grows until there is a moment without a \
         reader, and then starts again. Up to {LARGEST_LOG_WITHOUT_A_PAUSE_MIB} MiB is good. More means that requests \
         hold on to an older state of the database for too long, and that the log grows with the time.\n",
        TIME_WITHOUT_A_PAUSE.as_secs()
    );
    let mut rows = Vec::new();
    let is_asked =
        |question: &&Question| question.range == "7 days" && ["overview", "efficiency"].contains(&question.name);
    for question in questions.iter().filter(is_asked) {
        let (answers, commits) = workers.without_a_pause(home, spec, TIME_WITHOUT_A_PAUSE, question)?;
        rows.push(vec![
            question.range.to_owned(),
            question.name.to_owned(),
            answers.to_string(),
            commits.times.count().to_string(),
            mebibytes(commits.largest_log),
        ]);
    }
    print_table(2, &["Range", "Request", "Answers", "Commits", "Log, MiB"], rows);
    Ok(())
}

pub fn stopped(
    home: &Home,
    workers: &Workers,
    spec: Spec,
    samples: usize,
    questions: &[Question],
) -> Result<(), Error> {
    eprintln!("Worker stopped");
    home.start()?;
    let mut store = Store::open(home.data().database())?;
    let backlog: Vec<_> = lustrum_dataset::live(spec).take(BACKLOG_BATCHES).collect();
    store.apply_all(&backlog)?;
    home.remove_copy()?;
    workers.answer(&Request::CatchUp)?;
    home.save_copy(Saved::DatasetAndBacklog)?;
    let events = EventsByDay::count(&home.data().database())?.within(requests::last_days(7, spec.end)?);

    let without_backlog = Question {
        name: "catch up only, without a backlog",
        ..CATCH_UP
    };
    let with_backlog = questions.iter().map(|question| (Saved::Dataset, question.clone()));
    let asked: Vec<_> = iter::once((Saved::DatasetAndBacklog, without_backlog))
        .chain(with_backlog)
        .collect();
    let times = workers.once_stopped(home, queries::fewer(samples), &asked)?;
    let questions: Vec<_> = asked.into_iter().map(|(_, question)| question).collect();

    println!("## Queries with the worker stopped\n");
    println!(
        "Each request also starts a worker, which opens the copy and applies a backlog of {BACKLOG_BATCHES} batches: \
         what 20 commits a second leave in the 5 minutes that a worker waits before it stops. Every sample starts from \
         the same files, so nothing is committed meanwhile. With the backlog, the last 7 days hold {events} events.\n"
    );
    print_times(&questions, &times);
    Ok(())
}

pub fn rebuilding(home: &Home, workers: &Workers, spec: Spec, samples: usize) -> Result<(), Error> {
    eprintln!("Copy being rebuilt");
    home.start_without_copy()?;
    let last_30_days = requests::overview(requests::last_days(30, spec.end)?, spec.end);
    let mut writer = Writer::start(&home.data(), spec)?;
    let (rebuilds, commits) = workers.while_rebuilding(home, &mut writer, queries::fewer(samples), &last_30_days)?;

    println!("## Rebuilding the copy\n");
    println!("Times in ms from a request that finds no copy and no worker, while 20 batches a second are committed.\n");
    let rows = [
        ("Copy ready", &rebuilds.until_ready),
        ("Client has its overview of 30 days", &rebuilds.until_answered),
        (
            "Client told each time that the copy is still being prepared",
            &rebuilds.until_told_to_wait,
        ),
    ];
    let rows = rows.map(|(name, times)| [&[name.to_owned()][..], &times.cells()].concat());
    print_table(1, &[&["Until"][..], &TIMING_COLUMNS].concat(), rows);
    print_commits(&commits);
    println!("Highest memory of the worker in MiB, when asked for nothing but the copy.\n");
    print_table(0, &MEMORY_COLUMNS, [rebuilds.peak_memory.cells().to_vec()]);
    Ok(())
}

pub fn slowest_of_each_range<'a>(questions: &'a [Question], times: &[Timings]) -> Vec<&'a Question> {
    let mut slowest: Vec<(&Question, &Timings)> = Vec::new();
    let asked = questions.iter().zip(times);
    for (question, times) in asked.filter(|(question, _)| question.range != NO_RANGE) {
        match slowest.last_mut().filter(|(other, _)| other.range == question.range) {
            Some(last) if last.1.median() < times.median() => *last = (question, times),
            Some(_) => {}
            None => slowest.push((question, times)),
        }
    }
    slowest.into_iter().map(|(question, _)| question).collect()
}

fn print_times(questions: &[Question], times: &[Timings]) {
    let rows = questions.iter().zip(times).map(|(question, times)| {
        let names = [question.range, question.name].map(str::to_owned);
        let events_before = question.events_before.map(|events| events.to_string());
        let events = [question.events.to_string(), events_before.unwrap_or_default()];
        [&names[..], &events, &times.cells()].concat()
    });
    let header = [
        &["Range", "Request", "Events, unfiltered", "In previous period"][..],
        &TIMING_COLUMNS,
    ]
    .concat();
    print_table(2, &header, rows);
}

fn print_commits(commits: &Commits) {
    println!("Commits meanwhile, in ms, and the largest that SQLite's write-ahead log became.\n");
    let rate = commits.times.count() as f64 / commits.elapsed.as_secs_f64();
    let row = [
        &[format!("{rate:.1}")][..],
        &commits.times.cells(),
        &[mebibytes(commits.largest_log)],
    ]
    .concat();
    print_table(0, &[&["Commits/s"][..], &TIMING_COLUMNS, &["Log, MiB"]].concat(), [row]);
}

fn sizes(home: &Home) -> Result<[u64; 2], Error> {
    Ok([size(&[home.data().database()])?, size(&copy_files(&home.data()))?])
}
