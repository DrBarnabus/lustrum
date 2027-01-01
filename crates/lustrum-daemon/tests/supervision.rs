#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

#[allow(dead_code)]
#[path = "../../lustrum-query/src/tests/facts.rs"]
mod facts;
mod support;

use std::{
    env, fs, io,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};

use clap::Parser;
use libtest_mimic::{Arguments, Trial};
use lustrum_daemon::{
    Claim, Config, Daemon, DataFolder, Environment, Inbox, Limits, RequestError, Supervisor, WorkerMode, log_to_files,
    set_up_process,
};
use lustrum_model::{
    DateRange, Dimension, Filter, Location, Message, Overview, OverviewRequest, Report, ReportRequest, SessionRequest,
    StackBy, ToolReport, ToolTotals, Totals,
};
use lustrum_protocol::{
    self as protocol, Client, ClientError, Pending,
    frame::{self, Frame},
};
use lustrum_query::{
    Replica,
    worker::{Answer, CopyPosition, Failure, Refusal, Reply, Request},
};
use lustrum_store::ReadOnlyStore;
use support::{Home, WORKER_PROGRAM, claim, commit, eventually, is_running, isolated, kill, logged_by};

/// This program is also the worker that its tests start, the owner of a worker that one of them kills, and the
/// `lustrumd` that panics.
fn main() {
    let arguments: Vec<_> = env::args_os().skip(1).take(2).collect();
    match &arguments[..] {
        [mode, ..] if mode == PANICKING => collect_and_panic(),
        // A test filter can't be followed by an absolute path, so no filter is taken for a mode.
        [mode, folder] if Path::new(folder).is_absolute() && mode == "worker" => be_worker(),
        [mode, folder] if Path::new(folder).is_absolute() && mode == HOST => be_host(),
        [mode, folder] if Path::new(folder).is_absolute() && mode == ASKER => ask_lustrumd(folder.into()),
        _ => libtest_mimic::run(&Arguments::from_args(), tests()).exit(),
    }
}

macro_rules! tests {
    ($($name:ident),* $(,)?) => {
        fn tests() -> Vec<Trial> {
            vec![$(Trial::test(stringify!($name), || {
                $name();
                Ok(())
            })),*]
        }
    };
}

tests![
    requests_are_answered_by_one_worker_with_the_latest_commits,
    no_worker_runs_until_something_is_asked,
    requests_made_at_the_same_time_are_all_answered,
    a_worker_that_crashes_is_replaced_without_an_error,
    a_request_that_crashes_two_workers_is_reported,
    a_worker_that_crashes_while_opening_is_replaced,
    a_worker_that_was_killed_while_idle_is_replaced_without_an_error,
    a_worker_that_hangs_is_replaced_after_the_time_limit,
    a_worker_that_hangs_while_opening_is_replaced,
    a_worker_that_does_not_make_sense_is_replaced,
    a_request_that_waited_too_long_does_not_cost_a_healthy_worker,
    a_refused_request_does_not_cost_the_worker,
    a_superseded_request_that_waits_never_reaches_the_worker,
    a_superseded_request_that_runs_soon_gives_way,
    a_superseded_request_that_ends_soon_does_not_cost_the_worker,
    a_superseded_request_may_take_its_time_while_nothing_else_is_asked,
    an_overview_and_a_report_include_the_latest_commits,
    a_request_that_makes_no_sense_is_refused_and_does_not_cost_the_worker,
    an_answer_can_be_as_large_as_a_frame_and_no_larger,
    a_long_rebuild_is_left_to_finish,
    a_rebuild_longer_than_every_limit_still_finishes,
    the_opening_limit_starts_over_after_a_success,
    an_idle_worker_exits,
    requests_never_fail_because_the_worker_is_about_to_exit,
    a_worker_that_is_still_opening_is_stopped_with_its_supervisor,
    a_new_worker_waits_for_an_orphan_to_let_go_of_the_copy,
    an_orphan_that_never_lets_go_of_the_copy_is_reported,
    a_worker_exits_when_its_owner_is_killed,
    a_copy_cut_short_is_rebuilt_without_help,
    why_a_worker_failed_is_logged_before_it_is_stopped,
    a_sqlite_database_in_place_of_the_copy_is_not_worth_retrying,
    a_database_that_cannot_be_read_is_reported,
    a_program_that_cannot_be_started_is_reported,
    a_panic_in_any_thread_ends_the_process_without_being_quoted,
];

/// A limit that a test waits for.
const SOON: Duration = Duration::from_millis(200);
/// A limit that a test waits for, but which a healthy worker must stay within.
const BRIEF: Duration = Duration::from_secs(2);
const LONG: Duration = Duration::from_hours(1);
/// Several times longer than the time a slow opening is given at first.
const SLOW_OPENING: Duration = Duration::from_secs(1);

const HOST: &str = "host";
const ASKER: &str = "asker";
const PANICKING: &str = "--collect-and-panic";
const SECRET: &str = "Zebra";

/// What the next workers do instead of their work, one line for each.
fn misbehaviour(folder: &DataFolder) -> PathBuf {
    folder.path().join("misbehaviour")
}

/// Exists once a worker that waits to be told may take the given step.
fn go_ahead(folder: &DataFolder, step: usize) -> PathBuf {
    folder.path().join(format!("go-ahead-{step}"))
}

fn wait_for_go_ahead(folder: &DataFolder, step: usize) {
    eventually("the test gives the go-ahead", || go_ahead(folder, step).exists());
}

fn give_go_ahead(home: &Home, step: usize) {
    fs::write(go_ahead(&home.data(), step), []).unwrap();
}

#[derive(Parser)]
struct WorkerArguments {
    #[command(subcommand)]
    mode: WorkerMode,
}

fn be_worker() {
    let WorkerMode::Worker { data_folder, .. } = WorkerArguments::parse().mode;
    let folder = DataFolder::new(data_folder);
    let plan = fs::read_to_string(misbehaviour(&folder)).unwrap_or_default();
    let (now, later) = plan.split_once('\n').unwrap_or_default();
    if !now.is_empty() {
        fs::write(misbehaviour(&folder), later).unwrap();
    }
    match now {
        "crash while opening" => return,
        "hang while opening" => return wait_for_end_of_input(),
        "answer while opening" => return say(&answer()),
        "open slowly" => thread::sleep(SLOW_OPENING),
        "open when told" => wait_for_go_ahead(&folder, 0),
        "" => {}
        now => {
            say(&Reply::Ready);
            let mut step = 0;
            while let Some(request) = frame::read::<Request>(&mut io::stdin()).unwrap() {
                note(&folder, &request);
                match now {
                    "crash" => return,
                    "hang" => return wait_for_end_of_input(),
                    "print" => print_bytes(b"something that isn't a frame"),
                    "send a malformed frame" => say(&"something else"),
                    "send an oversized frame" => print_bytes(&[0xFF; 100]),
                    "send part of a frame" => return print_bytes(&[100, 0, 0, 0, b'"']),
                    "be ready again" => say(&Reply::Ready),
                    "refuse once" => {
                        say(&if step == 0 {
                            Reply::Refused(Refusal::AnswerTooLarge)
                        } else {
                            answer()
                        });
                        step += 1;
                    }
                    "answer when told" => {
                        wait_for_go_ahead(&folder, step);
                        say(&answer_to(&request));
                        step += 1;
                    }
                    other => panic!("{other}"),
                }
            }
            return;
        }
    }
    WorkerArguments::parse().mode.run().unwrap();
}

fn print_bytes(bytes: &[u8]) {
    let mut output = io::stdout();
    output.write_all(bytes).unwrap();
    output.flush().unwrap();
}

fn say(message: &impl serde::Serialize) {
    Frame::new(message).unwrap().write(&mut io::stdout()).unwrap();
}

fn answer() -> Reply {
    answered(Answer::CaughtUp(CopyPosition {
        write_run: None,
        change_number: 0,
    }))
}

fn answered(answer: Answer) -> Reply {
    Reply::Answered {
        answer,
        changed_at: None,
    }
}

fn answer_to(request: &Request) -> Reply {
    match request {
        Request::Report(_) => answered(Answer::Report(Report::Tools(ToolReport {
            period: None,
            total: ToolTotals::ZERO,
            rows: Vec::new(),
        }))),
        _ => answer(),
    }
}

/// Keeps the time zone of a report, by which a test can tell it from others.
fn note(folder: &DataFolder, request: &Request) {
    if let Request::Report(report) = request {
        let notes = fs::OpenOptions::new().create(true).append(true).open(notes(folder));
        writeln!(notes.unwrap(), "{}", report.filter.time_zone).unwrap();
    }
}

fn notes(folder: &DataFolder) -> PathBuf {
    folder.path().join("notes")
}

fn wait_for_end_of_input() {
    io::copy(&mut io::stdin(), &mut io::sink()).unwrap();
}

fn this_program() -> PathBuf {
    env::current_exe().unwrap()
}

/// Limits that no test should reach by accident.
fn patient() -> Limits {
    Limits {
        answer: Duration::from_mins(1),
        opening: LONG,
        unwanted: LONG,
        idle: LONG,
        copy_wait: Duration::from_mins(1),
    }
}

fn misbehaves(home: &Home) -> bool {
    !fs::read_to_string(misbehaviour(&home.data())).unwrap().is_empty()
}

fn supervise(home: &Home, limits: Limits) -> Supervisor {
    Supervisor::start(this_program(), home.data(), limits).unwrap()
}

fn home_where_workers(misbehave: &[&str]) -> Home {
    let home = Home::new();
    commit(&mut home.store(), "first");
    let plan: String = misbehave.iter().map(|line| format!("{line}\n")).collect();
    fs::write(misbehaviour(&home.data()), plan).unwrap();
    home
}

fn ask(supervisor: &Supervisor) -> Result<CopyPosition, RequestError> {
    match supervisor.request(&Request::CatchUp)? {
        Answer::CaughtUp(position) => Ok(position),
        other => panic!("{other:?}"),
    }
}

/// Asks until the copy is ready, and returns the first result after that.
#[track_caller]
fn ask_until_ready(supervisor: &Supervisor) -> Result<CopyPosition, RequestError> {
    let mut result = Err(RequestError::Preparing);
    eventually("the copy is ready", || {
        result = ask(supervisor);
        result != Err(RequestError::Preparing)
    });
    result
}

#[track_caller]
fn assert_replaced(home: &Home, limits: Limits, error: &RequestError) {
    let supervisor = supervise(home, limits);

    assert_eq!(ask(&supervisor).unwrap_err(), *error);

    assert!(error.is_retryable());
    assert!(ask(&supervisor).unwrap().change_number > 0);
}

fn requests_are_answered_by_one_worker_with_the_latest_commits() {
    let home = Home::new();
    let mut store = home.store();
    let supervisor = supervise(&home, patient());
    let empty = ask(&supervisor).unwrap();
    let worker = supervisor.worker_id().unwrap();

    commit(&mut store, "first");
    let first = ask(&supervisor).unwrap();
    commit(&mut store, "second");
    let second = ask(&supervisor).unwrap();

    assert_eq!(empty.change_number, 0);
    assert!(0 < first.change_number && first.change_number < second.change_number);
    assert_eq!(supervisor.worker_id(), Some(worker));
}

fn no_worker_runs_until_something_is_asked() {
    let home = Home::new();
    let daemon = Daemon::start(claim(&home.path()), this_program(), patient()).unwrap();

    assert_eq!(daemon.analytics.worker_id(), None);

    ask(&daemon.analytics).unwrap();
    let worker = daemon.analytics.worker_id().unwrap();
    assert!(is_running(worker));
    drop(daemon);
    assert!(!is_running(worker));
}

fn requests_made_at_the_same_time_are_all_answered() {
    let home = home_where_workers(&[]);
    let supervisor = supervise(&home, patient());
    let together = Barrier::new(8);

    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                together.wait();
                for _ in 0..20 {
                    ask(&supervisor).unwrap();
                }
            });
        }
    });
}

fn a_worker_that_crashes_is_replaced_without_an_error() {
    for crash in ["crash", "send part of a frame"] {
        let home = home_where_workers(&[crash]);
        let supervisor = supervise(&home, patient());

        assert!(ask(&supervisor).unwrap().change_number > 0);

        assert!(!misbehaves(&home));
    }
}

fn a_request_that_crashes_two_workers_is_reported() {
    let home = home_where_workers(&["crash"; 3]);
    let supervisor = supervise(&home, patient());

    let error = ask(&supervisor).unwrap_err();

    assert_eq!(error, RequestError::Crashed);
    assert!(error.is_retryable());
    assert_eq!(fs::read_to_string(misbehaviour(&home.data())).unwrap(), "crash\n");
    ask(&supervisor).unwrap();
}

fn a_worker_that_crashes_while_opening_is_replaced() {
    let home = home_where_workers(&["crash while opening"]);
    assert_replaced(&home, patient(), &RequestError::Crashed);
}

fn a_worker_that_was_killed_while_idle_is_replaced_without_an_error() {
    let home = home_where_workers(&[]);
    let supervisor = supervise(&home, patient());
    ask(&supervisor).unwrap();
    let first = supervisor.worker_id().unwrap();

    kill(first);
    eventually("the worker is gone", || !is_running(first));

    ask(&supervisor).unwrap();
    assert_ne!(supervisor.worker_id(), Some(first));
}

fn a_worker_that_hangs_is_replaced_after_the_time_limit() {
    let home = home_where_workers(&["hang"]);
    let limits = Limits {
        answer: BRIEF,
        ..patient()
    };
    let supervisor = supervise(&home, limits);
    let asked = Instant::now();

    assert_eq!(ask_until_ready(&supervisor), Err(RequestError::TimedOut));

    assert!(asked.elapsed() >= limits.answer);
    eventually("the next worker answers", || ask(&supervisor).is_ok());
    assert!(!misbehaves(&home));
}

fn a_worker_that_hangs_while_opening_is_replaced() {
    let home = home_where_workers(&["hang while opening"]);
    let limits = Limits {
        opening: SOON,
        ..patient()
    };
    let supervisor = supervise(&home, limits);

    assert_eq!(ask(&supervisor), Err(RequestError::TimedOut));

    eventually("a later worker has enough time", || ask(&supervisor).is_ok());
}

fn a_worker_that_does_not_make_sense_is_replaced() {
    for nonsense in [
        "print",
        "send a malformed frame",
        "send an oversized frame",
        "be ready again",
        "answer while opening",
    ] {
        assert_replaced(&home_where_workers(&[nonsense]), patient(), &RequestError::InvalidReply);
    }
}

fn a_request_that_waited_too_long_does_not_cost_a_healthy_worker() {
    // A machine may stall for up to half of a limit, so a longer one is only tried if that wasn't enough.
    let limits = [3, 10, 30].map(|times| times * BRIEF);
    assert!(limits.into_iter().any(keeps_its_worker_after_a_late_request));
}

fn keeps_its_worker_after_a_late_request(answer: Duration) -> bool {
    let home = home_where_workers(&["answer when told"]);
    let supervisor = supervise(&home, Limits { answer, ..patient() });
    give_go_ahead(&home, 0);
    if ask_until_ready(&supervisor).is_err() {
        return false;
    }
    let worker = supervisor.worker_id();

    let mut results = thread::scope(|scope| {
        let requests = [(); 2].map(|()| scope.spawn(|| ask(&supervisor).map(drop)));
        thread::sleep(answer / 2);
        give_go_ahead(&home, 1);
        requests.map(|request| request.join().unwrap())
    });
    give_go_ahead(&home, 2);
    give_go_ahead(&home, 3);

    results.sort_by_key(Result::is_err);
    results == [Ok(()), Err(RequestError::TimedOut)] && ask(&supervisor).is_ok() && supervisor.worker_id() == worker
}

fn a_refused_request_does_not_cost_the_worker() {
    let home = home_where_workers(&["refuse once"]);
    let supervisor = supervise(&home, patient());

    let error = ask(&supervisor).unwrap_err();
    let worker = supervisor.worker_id();

    assert_eq!(error, RequestError::Refused(Refusal::AnswerTooLarge));
    assert!(!error.is_retryable());
    assert!(worker.is_some());
    ask(&supervisor).unwrap();
    assert_eq!(supervisor.worker_id(), worker);
}

/// A daemon that clients can connect to, and whose only worker answers reports when told.
fn listening_daemon(home: &Home, unwanted: Duration) -> (Daemon, Client) {
    let limits = Limits { unwanted, ..patient() };
    let mut daemon = Daemon::start(claim(&home.path()), this_program(), limits).unwrap();
    let config = Config::read(&home.path().join("config.toml"), Path::new("nowhere")).unwrap();
    daemon.listen(&config, &Inbox::default()).unwrap();
    let client = Client::connect(&home.path().join("state")).unwrap();
    (daemon, client)
}

fn report_in(time_zone: &str) -> ReportRequest {
    ReportRequest {
        filter: Filter::new(time_zone, DateRange::default()),
        by: Dimension::Tool,
    }
}

fn wait_until_asked(home: &Home, expected: &str) {
    eventually("the worker is asked", || {
        fs::read_to_string(notes(&home.data())).is_ok_and(|notes| notes == expected)
    });
}

#[track_caller]
fn assert_superseded(pending: Pending<Report>) {
    assert!(matches!(
        pending.wait(),
        Err(ClientError::Refused(protocol::RequestError::Superseded))
    ));
}

fn a_superseded_request_that_waits_never_reaches_the_worker() {
    let home = home_where_workers(&["answer when told"]);
    let (_daemon, client) = listening_daemon(&home, LONG);
    let running = client.report(report_in("Europe/Paris"), None).unwrap();
    let waiting = client.report(report_in("Europe/Rome"), Some("page")).unwrap();
    // Requests arrive in order, so that one has as well once this is answered.
    client.status().unwrap().wait().unwrap();

    let last = client.report(report_in("Europe/Oslo"), Some("page")).unwrap();

    assert_superseded(waiting);
    give_go_ahead(&home, 0);
    give_go_ahead(&home, 1);
    running.wait().unwrap();
    last.wait().unwrap();
    wait_until_asked(&home, "Europe/Paris\nEurope/Oslo\n");
}

fn a_superseded_request_that_runs_soon_gives_way() {
    let home = home_where_workers(&["answer when told"]);
    let (daemon, client) = listening_daemon(&home, SOON);
    let running = client.report(report_in("Europe/Paris"), Some("page")).unwrap();
    wait_until_asked(&home, "Europe/Paris\n");
    let worker = daemon.analytics.worker_id();

    let last = client.report(report_in("Europe/Oslo"), Some("page")).unwrap();

    assert_superseded(running);
    last.wait().unwrap();
    assert_ne!(daemon.analytics.worker_id(), worker);
}

fn a_superseded_request_that_ends_soon_does_not_cost_the_worker() {
    let home = home_where_workers(&["answer when told"]);
    let (daemon, client) = listening_daemon(&home, LONG);
    let running = client.report(report_in("Europe/Paris"), Some("page")).unwrap();
    wait_until_asked(&home, "Europe/Paris\n");
    let worker = daemon.analytics.worker_id();

    let last = client.report(report_in("Europe/Oslo"), Some("page")).unwrap();
    assert_superseded(running);
    give_go_ahead(&home, 0);
    give_go_ahead(&home, 1);

    last.wait().unwrap();
    assert_eq!(daemon.analytics.worker_id(), worker);
}

fn a_superseded_request_may_take_its_time_while_nothing_else_is_asked() {
    let home = home_where_workers(&["answer when told"]);
    let (daemon, client) = listening_daemon(&home, SOON);
    let running = client.report(report_in("Europe/Paris"), Some("page")).unwrap();
    wait_until_asked(&home, "Europe/Paris\n");
    let worker = daemon.analytics.worker_id();

    // It isn't the worker that answers this one.
    let session = SessionRequest {
        id: "unknown".to_owned(),
        agent_type: None,
        sync: false,
    };
    let session = client.session(session, Some("page")).unwrap();
    assert_superseded(running);
    session.wait().unwrap_err();
    thread::sleep(SOON * 3);

    assert_eq!(daemon.analytics.worker_id(), worker);
}

fn every_day_from(first: &str, last: &str) -> Filter {
    let date = |date: &str| Some(date.parse().unwrap());
    let dates = DateRange {
        first: date(first),
        last: date(last),
    };
    Filter::new("UTC", dates)
}

fn overview(supervisor: &Supervisor, filter: Filter) -> Result<Overview, RequestError> {
    let request = OverviewRequest {
        filter,
        stack_by: StackBy::Model,
        now: 0,
    };
    match supervisor.request(&Request::Overview(request))? {
        Answer::Overview(overview) => Ok(*overview),
        other => panic!("{other:?}"),
    }
}

fn report_by_day(supervisor: &Supervisor, filter: Filter) -> Result<Report, RequestError> {
    let by = Dimension::Day;
    match supervisor.request(&Request::Report(ReportRequest { filter, by }))? {
        Answer::Report(report) => Ok(report),
        other => panic!("{other:?}"),
    }
}

fn an_overview_and_a_report_include_the_latest_commits() {
    let home = Home::new();
    let mut store = home.store();
    commit(&mut store, facts::SOURCES[0]);
    let supervisor = supervise(&home, patient());
    let filter = || Filter::new("UTC", DateRange::default());
    let empty = overview(&supervisor, filter()).unwrap();
    let worker = supervisor.worker_id();

    store.apply(&facts::busy_batch()).unwrap();
    let busy = overview(&supervisor, filter()).unwrap();
    let mut batch = facts::batch("item-2");
    batch.messages = vec![Message {
        thread: facts::main_thread("session-2"),
        ..facts::message("message-3", 0)
    }];
    store.apply(&batch).unwrap();
    let report = report_by_day(&supervisor, filter()).unwrap();

    assert_eq!((empty.period, empty.totals), (None, Totals::ZERO));
    // Three calls, with 10, 20 and 30 tokens of input, and a client request with 40.
    assert_eq!((busy.totals.sessions, busy.totals.usage.tokens.input), (1, 100));
    let Report::Usage(report) = report else {
        panic!("{report:?}");
    };
    assert_eq!((report.total.sessions, report.total.usage.tokens.input), (2, 100));
    assert_eq!(supervisor.worker_id(), worker);
}

fn a_request_that_makes_no_sense_is_refused_and_does_not_cost_the_worker() {
    let home = home_where_workers(&[]);
    let supervisor = supervise(&home, patient());
    ask(&supervisor).unwrap();
    let worker = supervisor.worker_id();

    for (filter, refusal) in [
        (
            Filter::new("Europe/Londinium", DateRange::default()),
            Refusal::UnknownTimeZone,
        ),
        (every_day_from("2026-10-26", "2026-10-25"), Refusal::DatesOutOfOrder),
        (every_day_from("0026-10-25", "2026-10-25"), Refusal::PeriodTooLong),
        (every_day_from("9999-12-31", "9999-12-31"), Refusal::DateOutOfRange),
    ] {
        let refused = RequestError::Refused(refusal);
        assert!(!refused.is_retryable());
        assert_eq!(overview(&supervisor, filter.clone()), Err(refused.clone()));
        assert_eq!(report_by_day(&supervisor, filter), Err(refused));
    }

    ask(&supervisor).unwrap();
    assert_eq!(supervisor.worker_id(), worker);
}

fn an_answer_can_be_as_large_as_a_frame_and_no_larger() {
    const ROW: usize = 1024 * 1024;
    let limit = frame::MAX_FRAME_BYTES as usize;
    let home = Home::new();
    let mut store = home.store();
    commit(&mut store, facts::SOURCES[0]);
    let mut use_branch = |number: usize, length: usize| {
        let mut batch = facts::batch("item-1");
        batch.messages = vec![Message {
            ended_at: 100,
            location: Some(Location {
                host: None,
                directory: "/home/sam/shop".to_owned(),
                branch: Some(format!("{number:02}{}", "x".repeat(length - 2))),
                worktree: None,
                guessed_worktree: None,
            }),
            ..facts::message(&format!("message-{number}"), 0)
        }];
        store.apply(&batch).unwrap();
    };
    let supervisor = supervise(&home, patient());
    let answer = || {
        let filter = Filter::new("UTC", DateRange::default());
        let by = Dimension::Branch;
        supervisor.request(&Request::Report(ReportRequest { filter, by }))
    };
    let size = |answer| {
        let mut sent = Vec::new();
        let changed_at = Some(1_766_700_000_000);
        let frame = Frame::new(&Reply::Answered { answer, changed_at }).unwrap();
        frame.write(&mut sent).unwrap();
        sent.len() - size_of::<u32>()
    };
    for number in 0..limit / ROW - 1 {
        use_branch(number, ROW);
    }
    let before = size(answer().unwrap());
    let worker = supervisor.worker_id();
    use_branch(97, 2);
    let with_short_name = size(answer().unwrap());
    let longest_name = limit - with_short_name - (with_short_name - before - 2);

    use_branch(98, longest_name);
    let largest = size(answer().unwrap());
    use_branch(99, 2);
    let error = answer().unwrap_err();

    assert_eq!(largest, limit);
    assert_eq!(error, RequestError::Refused(Refusal::AnswerTooLarge));
    assert!(!error.is_retryable());
    ask(&supervisor).unwrap();
    assert_eq!(supervisor.worker_id(), worker);
}

fn a_long_rebuild_is_left_to_finish() {
    let home = home_where_workers(&["open when told"]);
    let limits = Limits {
        answer: BRIEF,
        ..patient()
    };
    let supervisor = supervise(&home, limits);

    assert_eq!(ask(&supervisor), Err(RequestError::Preparing));
    let worker = supervisor.worker_id().unwrap();
    assert_eq!(ask(&supervisor), Err(RequestError::Preparing));
    assert_eq!(supervisor.worker_id(), Some(worker));

    give_go_ahead(&home, 0);
    ask_until_ready(&supervisor).unwrap();
    assert_eq!(supervisor.worker_id(), Some(worker));
}

fn a_rebuild_longer_than_every_limit_still_finishes() {
    let home = home_where_workers(&["open slowly"; 1_000]);
    let limits = Limits {
        opening: SOON,
        ..patient()
    };
    let supervisor = supervise(&home, limits);

    assert_eq!(ask(&supervisor), Err(RequestError::TimedOut));

    eventually("a later worker has enough time", || ask(&supervisor).is_ok());
}

fn the_opening_limit_starts_over_after_a_success() {
    let home = home_where_workers(&["open slowly"; 1_000]);
    let limits = Limits {
        opening: SOON,
        ..patient()
    };
    let supervisor = supervise(&home, limits);
    eventually("a later worker has enough time", || ask(&supervisor).is_ok());
    let worker = supervisor.worker_id().unwrap();

    kill(worker);
    eventually("the worker is gone", || !is_running(worker));

    assert_eq!(ask(&supervisor), Err(RequestError::TimedOut));
}

fn an_idle_worker_exits() {
    let home = home_where_workers(&[]);
    let limits = Limits {
        idle: SOON,
        ..patient()
    };
    let supervisor = supervise(&home, limits);
    ask(&supervisor).unwrap();

    eventually("the worker exits", || supervisor.worker_id().is_none());

    ask(&supervisor).unwrap();
}

fn requests_never_fail_because_the_worker_is_about_to_exit() {
    let home = home_where_workers(&[]);
    let idle = Duration::from_millis(20);
    let supervisor = supervise(&home, Limits { idle, ..patient() });
    let mut workers = Vec::new();

    for attempt in 0..30 {
        ask(&supervisor).unwrap();
        workers.extend(supervisor.worker_id());
        thread::sleep(idle - Duration::from_millis(3) + Duration::from_micros(200) * attempt);
    }

    workers.dedup();
    assert!(workers.len() > 1);
}

fn a_worker_that_is_still_opening_is_stopped_with_its_supervisor() {
    let home = home_where_workers(&["hang while opening"]);
    let limits = Limits {
        answer: BRIEF,
        ..patient()
    };
    let supervisor = supervise(&home, limits);
    assert_eq!(ask(&supervisor), Err(RequestError::Preparing));
    let worker = supervisor.worker_id().unwrap();

    drop(supervisor);

    assert!(!is_running(worker));
}

/// A worker whose owner is gone, but whose input is still open.
struct Orphan(Child);

impl Orphan {
    fn holding_the_copy_of(home: &Home) -> Self {
        let mut process = Command::new(this_program())
            .arg("worker")
            .arg(home.data().path())
            .arg("0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let ready = frame::read(process.stdout.as_mut().unwrap()).unwrap();
        assert_eq!(ready, Some(Reply::Ready));
        Self(process)
    }
}

impl Drop for Orphan {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn a_new_worker_waits_for_an_orphan_to_let_go_of_the_copy() {
    let home = home_where_workers(&[]);
    let mut orphan = Orphan::holding_the_copy_of(&home);
    let limits = Limits {
        answer: BRIEF,
        ..patient()
    };
    let supervisor = supervise(&home, limits);
    assert_eq!(ask(&supervisor), Err(RequestError::Preparing));
    let worker = supervisor.worker_id();

    drop(orphan.0.stdin.take());

    ask_until_ready(&supervisor).unwrap();
    assert_eq!(supervisor.worker_id(), worker);
}

fn an_orphan_that_never_lets_go_of_the_copy_is_reported() {
    let home = home_where_workers(&[]);
    let orphan = Orphan::holding_the_copy_of(&home);
    let limits = Limits {
        copy_wait: SOON,
        ..patient()
    };
    let supervisor = supervise(&home, limits);

    let error = ask(&supervisor).unwrap_err();

    assert_eq!(error, RequestError::Failed(Failure::CopyInUse));
    assert!(error.is_retryable());
    drop(orphan);
    ask(&supervisor).unwrap();
}

fn be_host() {
    let home = PathBuf::from(env::args_os().nth(2).unwrap());
    let daemon = Daemon::start(claim(&home), this_program(), patient()).unwrap();
    ask(&daemon.analytics).unwrap();
    println!("{}", daemon.analytics.worker_id().unwrap());
    wait_for_end_of_input();
}

fn a_worker_exits_when_its_owner_is_killed() {
    let home = home_where_workers(&[]);
    let mut host = Command::new(this_program())
        .arg(HOST)
        .arg(home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(host.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    let worker = line.trim().parse().unwrap();
    assert!(is_running(worker));

    host.kill().unwrap();
    host.wait().unwrap();

    let daemon = Daemon::start(claim(&home.path()), this_program(), patient()).unwrap();
    ask(&daemon.analytics).unwrap();
    eventually("the orphan exits", || !is_running(worker));
}

fn a_copy_cut_short_is_rebuilt_without_help() {
    let home = Home::new();
    let mut store = home.store();
    commit(&mut store, facts::SOURCES[0]);
    let mut batch = facts::busy_batch();
    store.apply(&batch).unwrap();
    let copy = home.data().copy();
    let mut reader = ReadOnlyStore::open(home.data().database()).unwrap();
    // Closed cleanly, unlike a worker's, so everything is in the file itself.
    drop(Replica::open(&copy, &mut reader).unwrap());
    let file = fs::OpenOptions::new().write(true).open(&copy).unwrap();
    file.set_len(file.metadata().unwrap().len() / 2).unwrap();
    drop(file);
    let supervisor = supervise(&home, patient());
    let before = ask(&supervisor).unwrap();

    batch.reading = 1;
    batch.messages.first_mut().unwrap().skill = Some("deploy".to_owned());
    store.apply(&batch).unwrap();

    assert_eq!(ask(&supervisor), Err(RequestError::Failed(Failure::Copy)));
    assert!(ask(&supervisor).unwrap().change_number > before.change_number);
}

/// Asks the real worker once, so that a test can read what it logs.
fn ask_lustrumd(home: PathBuf) {
    let program = WORKER_PROGRAM.into();
    let supervisor = Supervisor::start(program, DataFolder::new(home), patient()).unwrap();
    ask(&supervisor).unwrap_err();
}

fn why_a_worker_failed_is_logged_before_it_is_stopped() {
    let home = Home::new();
    drop(home.store());
    fs::create_dir(home.data().copy()).unwrap();

    let asker = Command::new(this_program())
        .arg(ASKER)
        .arg(home.data().path())
        .output()
        .unwrap();

    let log = String::from_utf8_lossy(&asker.stderr);
    assert!(asker.status.success(), "{log}");
    assert!(log.contains("files could not be opened or removed"), "{log}");
    assert!(log.contains("os error"), "{log}");
}

fn a_sqlite_database_in_place_of_the_copy_is_not_worth_retrying() {
    let home = Home::new();
    drop(home.store());
    fs::copy(home.data().database(), home.data().copy()).unwrap();
    let supervisor = supervise(&home, patient());

    let error = ask(&supervisor).unwrap_err();

    assert_eq!(error, RequestError::Failed(Failure::SqliteDatabase));
    assert!(!error.is_retryable());
}

fn a_database_that_cannot_be_read_is_reported() {
    let home = Home::new();
    let supervisor = supervise(&home, patient());

    assert_eq!(ask(&supervisor), Err(RequestError::Failed(Failure::Database)));

    drop(home.store());
    ask(&supervisor).unwrap();
}

fn a_program_that_cannot_be_started_is_reported() {
    let home = Home::new();
    let missing = home.path().join("missing");
    let supervisor = Supervisor::start(missing, home.data(), patient()).unwrap();

    let error = ask(&supervisor).unwrap_err();

    assert_eq!(error, RequestError::NotStarted(io::ErrorKind::NotFound));
    assert!(error.is_retryable());
}

fn collect_and_panic() {
    set_up_process();
    let claim = Claim::take(&Environment::read().unwrap()).unwrap();
    log_to_files(claim.folders.data.logs(), "lustrumd");
    let config = Config::read(&claim.folders.config_file(), &claim.folders.default_source).unwrap();
    let mut daemon = Daemon::start(claim, WORKER_PROGRAM.into(), Limits::default()).unwrap();
    thread::Builder::new()
        .name("reader".to_owned())
        .spawn(|| panic!("{SECRET}"))
        .unwrap();
    daemon.collect(&config, Inbox::default()).unwrap();
}

fn a_panic_in_any_thread_ends_the_process_without_being_quoted() {
    let home = Home::new();

    let output = isolated(env::current_exe().unwrap())
        .arg(PANICKING)
        .env("LUSTRUM_HOME", home.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();

    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(101), "{log}");
    assert!(output.stdout.is_empty());
    for log in [log, logged_by("lustrumd", &home.data())] {
        assert!(
            log.contains("supervision.rs:") && log.contains(r#"thread="reader""#),
            "{log}"
        );
        assert!(!log.contains(SECRET), "{log}");
    }
}
