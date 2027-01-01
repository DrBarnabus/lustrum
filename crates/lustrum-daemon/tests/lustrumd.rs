#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

#[allow(dead_code)]
#[path = "../../lustrum-collect/src/claude_code/tests/fixtures.rs"]
mod fixtures;
mod support;
#[path = "../../lustrum-collect/src/claude_code/collector/tests/unreadable.rs"]
mod unreadable;
#[path = "lustrumd/worker.rs"]
mod worker;

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    iter,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use fixtures::*;
use jiff::Timestamp;
use lustrum_collect::claude_code::PARSER_VERSION;
use lustrum_daemon::{Config, Daemon, DataFolder, Inbox, Limits, Supervisor};
use lustrum_model::{
    CallList, ConfigurationProblemKind, DateRange, Defect, DescriptorChoice, DescriptorOrder, Dimension, Direction,
    EfficiencyRequest, Evidence, Filter, FindSessionsRequest, FirstOf, Following, LiveEvent, LiveEventKind,
    LivePicture, LiveSession, LiveState, LiveUpdate, MalformedLines, Measure, OverviewRequest, Place,
    PriceCheckProblem, PricesRequest, ReindexRequest, Remaining, Report, ReportRequest, ServiceStatus, SessionColumn,
    SessionDetail, SessionRequest, SessionsRequest, SourceState, SourceStatus, StackBy, StoringFailureReason, ThreadId,
    ToolCallDetail, ToolRequest, UnreadableError, WaitingReason,
};
use lustrum_protocol::{
    ALREADY_RUNNING, Changes, Client, ClientError, ClientMessage, Hello, LOGIN_START, Live, Pending, Request,
    RequestError,
    connection::Stream,
    frame::{self, Frame},
    stop_service,
};
use lustrum_store::ReadOnlyStore;
use rusqlite::{
    Connection, OpenFlags,
    types::{FromSql, Value},
};
use support::{Claude, Home, WORKER_PROGRAM, claim, eventually, logged_by, logged_in, lustrumd};
use unreadable::Unreadable;

const MAIN: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001.jsonl";
const SUBAGENT: &str =
    "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/agent-a0b1c2d3e4f5a6b7c.jsonl";
const SUBAGENT_METADATA: &str =
    "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/agent-a0b1c2d3e4f5a6b7c.meta.json";

const MESSAGES: &str = "SELECT coalesce(group_concat(external_id, ' '), '')
                        FROM (SELECT external_id FROM message ORDER BY external_id)";
const STATES: &str = "SELECT coalesce(group_concat(name || ' ' || state, ', '), '')
                      FROM (SELECT * FROM source ORDER BY name)";

struct Running {
    process: Child,
    log: Arc<Mutex<String>>,
}

impl Running {
    fn start(home: &Path) -> Self {
        Self::spawn(lustrumd().env("LUSTRUM_HOME", home))
    }

    fn spawn(command: &mut Command) -> Self {
        let mut process = command.stdin(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        let (lines, heard) = (BufReader::new(process.stderr.take().unwrap()).lines(), log.clone());
        thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                let mut log = heard.lock().unwrap();
                log.push_str(&line);
                log.push('\n');
            }
        });
        let running = Self { process, log };
        running.wait_for_log("collecting: ready");
        running
    }

    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    #[track_caller]
    fn wait_for_log(&self, text: &str) {
        eventually(text, || self.log().contains(text));
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        if thread::panicking() {
            eprintln!("{}", self.log());
        }
    }
}

/// `None` as long as there is no such row, or no database yet.
fn find<T: FromSql>(home: &Home, query: &str) -> Option<T> {
    find_in(&home.data(), query)
}

fn find_in<T: FromSql>(data: &DataFolder, query: &str) -> Option<T> {
    let connection = Connection::open_with_flags(data.database(), OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    connection.query_row(query, [], |row| row.get(0)).ok()
}

#[track_caller]
fn wait_until<T: FromSql + PartialEq>(home: &Home, query: &str, expected: T) {
    eventually(query, || find(home, query).as_ref() == Some(&expected));
}

#[track_caller]
fn wait_for_messages(home: &Home, messages: &str) {
    wait_until(home, MESSAGES, messages.to_owned());
}

fn text_of(lines: &[String]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

fn reply(second: u32, message: &str) -> String {
    text_of(&[Main.reply(second, message, &text())])
}

#[track_caller]
fn assert_refused(output: &Output, message: &str) {
    assert_ended(output, 1, message);
}

#[track_caller]
fn assert_already_running(output: &Output) {
    assert_ended(output, ALREADY_RUNNING.into(), "already running");
}

#[track_caller]
fn assert_ended(output: &Output, code: i32, message: &str) {
    let log = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{log}");
    assert!(log.contains(message), "{log}");
    assert!(output.stdout.is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn a_development_build_does_not_start_without_a_home() {
    let elsewhere = tempfile::tempdir().unwrap();

    for home in [None, Some("")] {
        let mut command = lustrumd();
        command.current_dir(elsewhere.path());
        if let Some(home) = home {
            command.env("LUSTRUM_HOME", home);
        }
        assert_refused(
            &command.output().unwrap(),
            "this is a development build, so LUSTRUM_HOME must be set",
        );
    }

    assert_eq!(elsewhere.path().read_dir().unwrap().count(), 0);
}

#[test]
fn a_copy_with_a_home_of_its_own_has_no_login_start() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("new");

    for change in ["enable", "disable"] {
        let mut command = lustrumd();
        command.args([LOGIN_START, change]).env("LUSTRUM_HOME", &home);
        assert_refused(
            &command.output().unwrap(),
            "a copy of Lustrum that uses LUSTRUM_HOME can't be started when you log in",
        );
    }

    assert!(!home.exists());
}

/// Windows opens a window for a program with a console before that can do anything about it.
#[cfg(windows)]
#[test]
fn windows_opens_no_window_for_it_at_login() {
    const WITHOUT_CONSOLE: u8 = 2;
    let program = fs::read(WORKER_PROGRAM).unwrap();
    let header = usize::from(program[0x3c]) + usize::from(program[0x3d]) * 256;

    assert_eq!(program[header..header + 4], *b"PE\0\0");
    assert_eq!(program[header + 0x5c], WITHOUT_CONSOLE);
}

/// Unlike this program, `cmd` leaves it to `lustrumd` to find out that something is redirected.
#[cfg(windows)]
#[test]
fn what_cmd_redirects_does_not_go_to_the_terminal() {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("output");
    let run = |command: &str| {
        let mut cmd = support::isolated("cmd");
        cmd.raw_arg(format!(r#"/d /s /c ""{WORKER_PROGRAM}" {command}""#));
        // With a terminal of its own, but without a window for it.
        let output = cmd.creation_flags(CREATE_NO_WINDOW).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let redirected = |command: &str| {
        assert_eq!(run(&format!("{command} \"{}\"", file.display())), "");
        fs::read_to_string(&file).unwrap()
    };
    let version = concat!("lustrumd ", env!("CARGO_PKG_VERSION"));

    assert_eq!(redirected("--version >").trim_end(), version);
    let errors = redirected("nonsense 2>");
    assert!(errors.contains("nonsense"), "{errors}");
    assert_eq!(run("--version | findstr lustrumd").trim_end(), version);
}

#[test]
fn only_one_runs_for_a_home() {
    let (home, other_home) = (Home::new(), Home::new());
    let first = Running::start(&home.path());

    let second = lustrumd().env("LUSTRUM_HOME", home.path()).output().unwrap();

    assert_already_running(&second);
    drop(Running::start(&other_home.path()));
    drop(first);
    drop(Running::start(&home.path()));
    assert!(home.path().join("state").join("lustrumd.lock").exists());
}

#[test]
fn it_creates_the_data_folder_and_leaves_analytics_alone_until_asked() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("new");

    let running = Running::start(&home);

    let data = DataFolder::new(home.join("data"));
    assert!(data.database().exists());
    assert!(!data.copy().exists());
    drop(running);
}

#[test]
fn a_newer_database_is_refused() {
    let home = Home::new();
    drop(home.store());
    Connection::open(home.data().database())
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();

    let output = lustrumd().env("LUSTRUM_HOME", home.path()).output().unwrap();

    assert_refused(&output, "schema version 99");
}

#[test]
fn a_configuration_that_cannot_be_understood_stops_the_start() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("config.toml"), "[[source]\n").unwrap();

    let output = lustrumd().env("LUSTRUM_HOME", folder.path()).output().unwrap();

    assert_refused(&output, "config.toml can't be understood at line 1, column 10");
    let data = DataFolder::new(folder.path().join("data"));
    assert!(!data.database().exists());
    assert!(logged_by("lustrumd", &data).contains("config.toml can't be understood"));
}

#[test]
fn everything_is_logged_to_a_file_as_well_as_to_standard_error() {
    let home = Home::new();
    let running = Running::start(&home.path());
    running.wait_for_log("online");

    eventually("both logs are the same", || {
        logged_by("lustrumd", &home.data()) == running.log()
    });
}

#[test]
fn it_logs_to_a_file_even_if_nothing_reads_its_standard_error() {
    let home = Home::new();
    let mut command = lustrumd();
    command.env("LUSTRUM_HOME", home.path()).stdin(Stdio::null());

    for errors in [Stdio::null(), Stdio::piped()] {
        let logged_before = home.data().logs().exists().then(|| logged_by("lustrumd", &home.data()));
        let mut process = command.stderr(errors).spawn().unwrap();
        drop(process.stderr.take());

        eventually("it says that it is ready", || {
            let logged_before = logged_before.as_deref().unwrap_or_default();
            home.data().logs().exists()
                && logged_by("lustrumd", &home.data())
                    .strip_prefix(logged_before)
                    .is_some_and(|log| log.contains("online"))
        });

        let has_stopped = process.try_wait().unwrap().is_some();
        process.kill().unwrap();
        process.wait().unwrap();
        assert!(!has_stopped);
    }
}

#[test]
fn only_its_own_log_files_of_the_last_week_are_kept() {
    let home = Home::new();
    let logs = home.data().logs();
    fs::create_dir(&logs).unwrap();
    let name = |process: &str, day: u32| format!("{process}.2026-01-{day}.log");
    for day in 10..20 {
        fs::write(logs.join(name("lustrumd", day)), "").unwrap();
        fs::write(logs.join(name("worker", day)), "").unwrap();
    }

    let is_todays = |file: &str| file.starts_with("lustrumd.") && *file > *name("lustrumd", 19);
    let files = || {
        let files = logs.read_dir().unwrap().map(|file| file.unwrap().file_name());
        let mut files: Vec<_> = files.map(|name| name.into_string().unwrap()).collect();
        files.sort_unstable();
        files
    };
    let todays_log = || {
        let file = files().into_iter().find(|file| is_todays(file))?;
        Some(fs::read_to_string(logs.join(file)).unwrap())
    };

    for run in 1..=2 {
        let running = Running::start(&home.path());
        eventually("it has logged to today's file", || {
            todays_log().is_some_and(|log| log.matches("ready").count() == run)
        });
        drop(running);

        let mut left = files();
        let todays = left.remove(6);
        assert!(is_todays(&todays), "{todays}");
        let mut expected: Vec<_> = (14..20).map(|day| name("lustrumd", day)).collect();
        expected.extend((10..20).map(|day| name("worker", day)));
        assert_eq!(left, expected);
    }
}

#[test]
fn an_old_log_file_that_cannot_be_deleted_is_no_more_than_a_warning() {
    const WARNING: &str = "old log files can't be deleted";
    let home = Home::new();
    // A folder can't be deleted as a file.
    for day in 10..20 {
        fs::create_dir_all(home.data().logs().join(format!("lustrumd.2026-01-{day}.log"))).unwrap();
    }

    let running = Running::start(&home.path());

    running.wait_for_log("online");
    let log = running.log();
    assert_eq!(log.matches(WARNING).count(), 1, "{log}");
    assert!(!log.contains("2026-01-"), "{log}");
    drop(running);

    let mut command = lustrumd();
    command.env("LUSTRUM_HOME", home.path()).stdin(Stdio::null());
    let mut process = command.stderr(Stdio::piped()).spawn().unwrap();
    drop(process.stderr.take());
    let todays_log = || {
        let files = home.data().logs().read_dir().unwrap().map(|file| file.unwrap().path());
        files
            .filter(|file| file.is_file())
            .map(|file| fs::read_to_string(file).unwrap())
            .collect::<String>()
    };
    eventually("it starts without a standard error", || {
        todays_log().matches("online").count() == 2
    });
    assert_eq!(todays_log().matches(WARNING).count(), 2);
    assert!(process.try_wait().unwrap().is_none());
    process.kill().unwrap();
    process.wait().unwrap();
}

#[test]
fn a_start_that_never_learns_its_data_folder_is_logged_in_the_state_folder() {
    let home = Home::new();
    let state = home.path().join("state");
    let running = Running::start(&home.path());
    let start = || lustrumd().env("LUSTRUM_HOME", home.path()).output().unwrap();
    assert_already_running(&start());
    assert!(!state.join("logs").exists());
    drop(running);
    fs::write(state.join("folders.toml"), "config = 'orchard'").unwrap();

    let output = start();

    assert_refused(&output, "folders.toml in the state folder can't be understood");
    assert_eq!(
        logged_in(&state.join("logs"), "lustrumd"),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_data_folder_that_another_state_folder_uses_is_a_conflict_that_is_logged() {
    let (home, other_home) = (Home::new(), Home::new());
    let state = other_home.path().join("state");
    fs::create_dir(&state).unwrap();
    let data = home.data().path().display().to_string();
    let folders = format!("config = ''\ndata = '{data}'\ndefault_source = 'nowhere'\n");
    fs::write(state.join("folders.toml"), folders).unwrap();
    let _running = Running::start(&home.path());

    let output = lustrumd().env("LUSTRUM_HOME", other_home.path()).output().unwrap();

    assert_refused(&output, "the data folder is in use by another lustrumd");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains(&data), "{log}");
    assert_eq!(logged_in(&state.join("logs"), "lustrumd"), log);
}

#[test]
fn the_data_folder_can_also_be_the_state_folder() {
    let home = Home::new();
    let state = home.path().join("state");
    fs::create_dir(&state).unwrap();
    let folders = "config = ''\ndata = 'state'\ndefault_source = 'nowhere'\n";
    fs::write(state.join("folders.toml"), folders).unwrap();

    let _running = Running::start(&home.path());

    assert!(DataFolder::new(state).database().exists());
}

#[test]
fn a_database_that_has_gone_since_an_earlier_start_is_warned_about() {
    const WARNING: &str = "its data folder has no database, so a new one is created";
    let home = Home::new();

    let first = Running::start(&home.path());
    assert!(!first.log().contains(WARNING), "{}", first.log());
    drop(first);
    let second = Running::start(&home.path());
    assert!(!second.log().contains(WARNING), "{}", second.log());
    drop(second);
    fs::remove_dir_all(home.data().path()).unwrap();

    let third = Running::start(&home.path());

    let log = third.log();
    let folder = home.path().file_name().unwrap().to_string_lossy().into_owned();
    assert!(log.contains(WARNING) && !log.contains(&folder), "{log}");
    assert!(home.data().database().exists());
}

#[test]
fn the_default_source_of_the_first_start_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("home");
    let [first, second] = ["first", "second"].map(|name| Claude::new(folder.path().join(name)));
    first.write(MAIN, reply(1, "msg_first"));
    second.write(MAIN, reply(1, "msg_second"));
    let data = DataFolder::new(home.join("data"));

    for claude in [&first, &second] {
        let mut command = lustrumd();
        command
            .env("LUSTRUM_HOME", &home)
            .env("CLAUDE_CONFIG_DIR", claude.root());
        let running = Running::spawn(&mut command);
        running.wait_for_log("online");
        eventually("the first folder is collected", || {
            find_in(&data, MESSAGES) == Some("msg_first".to_owned())
        });
        assert!(!running.log().contains("another folder"), "{}", running.log());
    }
}

#[test]
fn the_worker_mode_is_hidden() {
    let help = lustrumd().arg("--help").output().unwrap();
    assert!(!String::from_utf8_lossy(&help.stdout).contains("worker"));
}

#[test]
fn everything_there_is_gets_imported() {
    let home = Home::new();
    let main = [
        Main.prompt(1, "p1"),
        Main.reply(2, "msg_1", &tool_use("toolu_spawn", "Agent", "{}")),
        title("Pears"),
    ];
    home.claude().write(MAIN, text_of(&main));
    home.claude()
        .write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_2", &text())]));
    home.claude().write(SUBAGENT_METADATA, agent_metadata());

    let _running = Running::start(&home.path());

    wait_for_messages(&home, "msg_1 msg_2");
    wait_until(
        &home,
        "SELECT title || ', ' || subagent_type || ', ' || tool_call.external_id
         FROM thread JOIN session ON session.id = thread.session_id
         JOIN tool_call ON tool_call.id = spawning_tool_call_id",
        "Pears, general-purpose, toolu_spawn".to_owned(),
    );
}

#[test]
fn a_new_line_is_stored_whether_its_source_is_watched_or_polled() {
    for mode in ["watch", "poll"] {
        let home = Home::new();
        let claude = home.claude();
        home.configure(&format!("{}mode = '{mode}'\n", claude.as_source("home")));
        claude.write(MAIN, reply(1, "msg_1"));
        let running = Running::start(&home.path());
        wait_for_messages(&home, "msg_1");

        claude.append(MAIN, reply(2, "msg_2"));
        wait_for_messages(&home, "msg_1 msg_2");
        claude.write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_3", &text())]));
        wait_for_messages(&home, "msg_1 msg_2 msg_3");
        claude.remove(SUBAGENT);
        wait_until(&home, "SELECT expired FROM source_item WHERE name LIKE '%agent-%'", 1);

        running.wait_for_log(if mode == "watch" {
            "watching"
        } else {
            "polling, as configured"
        });
        assert_eq!(find(&home, MESSAGES), Some("msg_1 msg_2 msg_3".to_owned()));
        assert!(!running.log().contains("no projects folder"), "{}", running.log());
    }
}

#[test]
fn a_source_that_is_offline_holds_up_no_other() {
    let home = Home::new();
    let away = Claude::new(home.path().join("away"));
    home.configure(&(away.as_source("away") + &home.claude().as_source("home")));
    home.claude().write(MAIN, reply(1, "msg_1"));

    let running = Running::start(&home.path());

    wait_for_messages(&home, "msg_1");
    wait_until(&home, STATES, "away offline, home online".to_owned());
    away.write(&MAIN.replace("orchard", "hedge"), reply(1, "msg_away"));
    wait_for_messages(&home, "msg_1 msg_away");
    wait_until(&home, STATES, "away online, home online".to_owned());
    running.wait_for_log(r#"the source is offline, and is tried again from time to time source="away""#);
}

#[test]
fn a_restart_carries_on_from_what_is_stored() {
    let home = Home::new();
    let claude = home.claude();
    claude.write(MAIN, reply(1, "msg_1"));
    claude.write(SUBAGENT, text_of(&[Subagent.reply(2, "msg_2", &text())]));
    let running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1 msg_2");
    drop(running);
    let latest_change = "SELECT value FROM meta WHERE key = 'change_number'";
    let before: Option<i64> = find(&home, latest_change);

    let running = Running::start(&home.path());
    running.wait_for_log("online");
    drop(running);
    assert_eq!(find(&home, latest_change), before);

    claude.append(MAIN, reply(3, "msg_3"));
    claude.remove(SUBAGENT);
    let _running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1 msg_2 msg_3");
    let items = "SELECT group_concat(reading || ' ' || expired, ', ') FROM (SELECT * FROM source_item ORDER BY name)";
    wait_until(&home, items, "1 0, 1 1".to_owned());
}

#[test]
fn a_source_that_is_pointed_at_another_folder_says_so_once() {
    for level in ["info", "debug"] {
        let home = Home::new();
        let old = home.claude();
        old.write(MAIN, reply(1, "msg_1"));
        old.write(SUBAGENT, text_of(&[Subagent.reply(2, "msg_2", &text())]));
        let start = || Running::spawn(lustrumd().env("LUSTRUM_HOME", home.path()).env("LUSTRUM_LOG", level));
        let running = start();
        wait_for_messages(&home, "msg_1 msg_2");
        assert!(!running.log().contains("another folder"), "{}", running.log());
        drop(running);
        let new = Claude::new(home.path().join("elsewhere"));
        new.write(&MAIN.replace("0001.jsonl", "0002.jsonl"), reply(3, "msg_3"));
        home.configure(&new.as_source("home"));

        let running = start();

        running.wait_for_log("the source is another folder than before. What was stored from the old one is kept");
        wait_for_messages(&home, "msg_1 msg_2 msg_3");
        assert_eq!(find(&home, "SELECT sum(expired) FROM source_item"), Some(2));
        assert_eq!(
            running.log().contains("elsewhere"),
            level == "debug",
            "{}",
            running.log()
        );
        drop(running);
        let running = start();
        running.wait_for_log("online");
        assert!(!running.log().contains("another folder"), "{}", running.log());
    }
}

#[test]
fn what_the_old_folder_had_expires_even_if_the_new_one_has_no_sessions() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1");
    drop(running);
    let new = home.path().join("elsewhere");
    fs::create_dir(&new).unwrap();
    home.configure(&Claude::new(new).as_source("home"));

    let running = Running::start(&home.path());

    running.wait_for_log("the source has no projects folder");
    running.wait_for_log("the source is another folder than before");
    assert_eq!(find(&home, "SELECT min(expired) FROM source_item"), Some(1));
}

#[test]
fn a_folder_that_is_only_written_differently_is_not_another_one() {
    let home = Home::new();
    let claude = home.claude();
    claude.write(MAIN, reply(1, "msg_1"));
    let running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1");
    drop(running);
    #[cfg(windows)]
    let same = Claude::new(claude.root().to_str().unwrap().to_lowercase());
    #[cfg(unix)]
    let same = {
        let link = home.path().join("link");
        std::os::unix::fs::symlink(claude.root(), &link).unwrap();
        Claude::new(link)
    };
    assert_ne!(same.root().to_str(), claude.root().to_str());
    home.configure(&same.as_source("home"));

    let running = Running::start(&home.path());

    same.append(MAIN, reply(2, "msg_2"));
    wait_for_messages(&home, "msg_1 msg_2");
    assert!(!running.log().contains("another folder"), "{}", running.log());
}

#[test]
fn files_that_nobody_reads_are_counted_and_named_only_at_debug_level() {
    const WARNING: &str = "sessions have files that Lustrum doesn't know";
    let unknown = |name: &str| MAIN.replace(".jsonl", &format!("/subagents/{name}.txt"));
    for level in ["info", "debug"] {
        let home = Home::new();
        home.claude().write(MAIN, reply(1, "msg_1"));
        home.claude().write(&unknown("pears"), "");

        let running = Running::spawn(lustrumd().env("LUSTRUM_HOME", home.path()).env("LUSTRUM_LOG", level));

        running.wait_for_log(&format!(r#"{WARNING}, and doesn't read source="home" files=1"#));
        if level == "debug" {
            running.wait_for_log("nobody reads this");
        }
        assert_eq!(running.log().matches(WARNING).count(), 1);
        assert_eq!(running.log().contains("pears"), level == "debug", "{}", running.log());
    }
}

#[test]
fn a_source_without_its_sessions_folder_is_warned_about_each_time_it_goes() {
    const WARNING: &str = "the source has no projects folder, so there is nothing to collect yet";
    let home = Home::new();
    let claude = home.claude();
    home.configure(&format!("{}mode = 'poll'\n", claude.as_source("home")));
    claude.remove("projects");
    let warnings = |running: &Running| running.log().matches(WARNING).count();

    let running = Running::start(&home.path());
    running.wait_for_log(WARNING);
    claude.write(MAIN, reply(1, "msg_1"));
    wait_for_messages(&home, "msg_1");
    assert_eq!(warnings(&running), 1);

    // Only read once it has been noticed that the folder is there.
    claude.append(MAIN, reply(2, "msg_2"));
    wait_for_messages(&home, "msg_1 msg_2");
    claude.remove("projects");
    eventually("it is warned about again", || warnings(&running) == 2);
}

#[test]
fn a_changed_override_changes_stored_costs_at_once_and_at_the_next_start() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let source = home.claude().as_source("home");
    let price = |input| {
        format!(
            "{source}[prices.models.claude-alder-9]\ninput = {input}\noutput = 25\ncache_read = 0.5\n\
             cache_write_5m = 6.25\ncache_write_1h = 10\n"
        )
    };
    let cost = "SELECT coalesce(cost_nanodollars, 'none') || '' FROM model_call";

    let steps = [
        (source.clone(), "none"),
        (price(5), "20847500"),
        (price(6), "20859500"),
        (source.clone(), "none"),
    ];
    let is_warned = |running: &Running| running.log().contains("left unpriced: web_search");
    for (config, expected) in &steps {
        home.configure(config);
        let running = Running::start(&home.path());
        wait_until(&home, cost, (*expected).to_owned());
        assert_eq!(is_warned(&running), *config != source);
    }

    let running = Running::start(&home.path());
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);
    for (config, expected) in &steps[1..] {
        home.configure(config);
        // The worker's copy has to follow as well.
        loop {
            changes.next().unwrap();
            let report = client
                .report(report_by(Dimension::Model), None)
                .unwrap()
                .wait()
                .unwrap();
            let Report::Usage(usage) = report.value else {
                panic!("{:?}", report.value);
            };
            let cost = usage.total.usage.cost.nanodollars;
            if cost == expected.parse().ok() {
                break;
            }
        }
        assert_eq!(find(&home, cost), Some((*expected).to_owned()));
        let warnings = status_of(&home).configuration.warnings;
        assert_eq!(warnings.total, u64::from(*config != source));
    }
    assert!(is_warned(&running));
}

#[test]
fn sources_can_be_added_moved_and_removed_while_it_runs() {
    for level in ["info", "debug"] {
        let home = Home::new();
        let new = Claude::new(home.path().join("elsewhere"));
        home.claude().write(MAIN, reply(1, "msg_1"));
        new.write(&MAIN.replace("0001.jsonl", "0002.jsonl"), reply(2, "msg_2"));
        let running = Running::spawn(lustrumd().env("LUSTRUM_HOME", home.path()).env("LUSTRUM_LOG", level));
        let kept = imported(&home);
        let client = Client::connect(&state_of(&home)).unwrap();
        let changes = subscribed_to_changes(&client);
        let next_sources = |names: &[&str]| {
            let status = next_status(&client, &changes, |status| {
                let found = status.sources.iter().map(|source| source.name.as_str());
                found.eq(names.iter().copied()) && status.sources.iter().all(|source| source.up_to_date_since.is_some())
            });
            status.sources
        };
        let entry = home.claude().as_source("home");

        home.configure(&(new.as_source("new") + &entry));
        assert_eq!(next_sources(&["new", "home"])[1], kept);
        wait_for_messages(&home, "msg_1 msg_2");

        home.configure(&new.as_source("home"));
        next_sources(&["home"]);
        running.wait_for_log(r#"the source is no longer followed. What was stored from it is kept source="new""#);
        running.wait_for_log("the source is another folder than before. What was stored from the old one is kept");
        new.append(&MAIN.replace("0001.jsonl", "0002.jsonl"), reply(3, "msg_3"));
        wait_for_messages(&home, "msg_1 msg_2 msg_3");
        assert_eq!(
            running.log().contains("elsewhere"),
            level == "debug",
            "{}",
            running.log()
        );
    }
}

#[test]
fn a_source_that_is_added_out_of_reach_holds_up_no_other() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let _running = Running::start(&home.path());
    imported(&home);
    let [away, gone, new] = ["away", "gone", "new"].map(|name| Claude::new(home.path().join(name)));
    new.write(&MAIN.replace("0001.jsonl", "0002.jsonl"), reply(2, "msg_2"));

    home.configure(&(gone.as_source("home") + &away.as_source("away") + &new.as_source("new")));

    wait_for_messages(&home, "msg_1 msg_2");
    wait_until(&home, STATES, "away offline, home offline, new online".to_owned());
}

#[test]
fn a_file_without_a_source_changes_nothing_at_first_and_the_status_says_when_it_will() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let running = Running::start(&home.path());
    let before = imported(&home);
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);
    let entry = home.claude().as_source("home");

    home.configure("");

    let status = next_status(&client, &changes, |status| status.configuration.waiting.is_some());
    let waiting = status.configuration.waiting.unwrap();
    assert_eq!(waiting.reason, WaitingReason::NamesNoSource);
    assert_eq!(waiting.takes_effect_at, Some(waiting.since + 60_000));
    assert_eq!((status.sources, status.configuration.problem), (vec![before], None));
    running.wait_for_log("config.toml names no source any more. If that is still so after 60 seconds");

    home.configure(&entry);
    next_status(&client, &changes, |status| status.configuration.waiting.is_none());
    running.wait_for_log("config.toml names its sources again");
    assert_eq!(
        find(&home, "SELECT group_concat(name) FROM source"),
        Some("home".to_owned())
    );
}

#[test]
fn a_path_that_was_typed_as_a_key_is_only_in_the_status() {
    let key = "'/home/sam/orchard' = 1\n";
    for level in ["info", "debug"] {
        let home = Home::new();
        home.configure(&(home.claude().as_source("home") + key));
        let running = Running::spawn(lustrumd().env("LUSTRUM_HOME", home.path()).env("LUSTRUM_LOG", level));
        let client = Client::connect(&state_of(&home)).unwrap();
        let changes = subscribed_to_changes(&client);

        running.wait_for_log("a key that isn't known and has no effect at line 4, column 1");
        let warnings = status_of(&home).configuration.warnings.first;
        assert!(
            warnings[0].message.ends_with(": source.0./home/sam/orchard"),
            "{warnings:?}"
        );
        assert_eq!(warnings[0].place, Some(Place { line: 4, column: 1 }));
        home.configure(key);
        let status = next_status(&client, &changes, |status| status.configuration.problem.is_some());
        let problem = status.configuration.problem.unwrap();
        assert_eq!(problem.place, Some(Place { line: 1, column: 1 }));
        assert!(problem.message.ends_with(": /home/sam/orchard"), "{}", problem.message);

        running.wait_for_log("a key that isn't known at line 1, column 1");
        assert_eq!(running.log().contains("orchard"), level == "debug", "{}", running.log());
    }
}

#[test]
fn a_configuration_that_cannot_be_understood_changes_nothing_while_it_runs() {
    const AGAIN: &str = "config.toml can be understood again";
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let running = Running::start(&home.path());
    let before = imported(&home);
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);
    let entry = home.claude().as_source("home");

    home.configure(&format!("{entry}mode = secret\n"));

    let status = next_status(&client, &changes, |status| status.configuration.problem.is_some());
    let problem = status.configuration.problem.unwrap();
    assert_eq!(problem.kind, ConfigurationProblemKind::Syntax);
    assert_eq!(problem.place, Some(Place { line: 4, column: 8 }));
    assert!(problem.since > before.up_to_date_since.unwrap());
    assert_eq!(status.sources, [before]);
    running.wait_for_log("the configuration from before stays in use: config.toml can't be understood at line 4");
    home.claude().append(MAIN, reply(2, "msg_2"));
    wait_for_messages(&home, "msg_1 msg_2");
    assert!(!running.log().contains("secret"), "{}", running.log());

    home.configure(&entry);
    next_status(&client, &changes, |status| status.configuration.problem.is_none());
    running.wait_for_log(AGAIN);
}

#[test]
fn without_a_configuration_the_users_own_folder_is_collected() {
    let folder = tempfile::tempdir().unwrap();
    let elsewhere = Claude::new(folder.path().join("elsewhere"));
    elsewhere.write(MAIN, reply(1, "msg_elsewhere"));
    let own = Claude::new(folder.path().join(".claude"));
    own.write(MAIN, reply(1, "msg_own"));

    for (variable, message) in [(Some(elsewhere.root()), "msg_elsewhere"), (None, "msg_own")] {
        let home = Home::new();
        fs::remove_file(home.path().join("config.toml")).unwrap();
        let mut command = lustrumd();
        command.env("LUSTRUM_HOME", home.path()).env_remove("CLAUDE_CONFIG_DIR");
        command.env("HOME", folder.path()).env("USERPROFILE", folder.path());
        if let Some(root) = variable {
            command.env("CLAUDE_CONFIG_DIR", root);
        }

        let _running = Running::spawn(&mut command);

        wait_for_messages(&home, message);
    }
}

#[test]
fn what_cannot_be_stored_is_collected_again() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1");
    let other = Connection::open(home.data().database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();

    home.claude().append(MAIN, reply(2, "msg_2"));
    running.wait_for_log("could not be stored, and is collected again later");
    other.execute_batch("ROLLBACK").unwrap();

    wait_for_messages(&home, "msg_1 msg_2");
}

#[test]
fn a_database_that_is_damaged_from_the_start_is_reported() {
    let home = Home::new();
    drop(home.store());
    let database = home.data().database();
    let whole = fs::read(&database).unwrap();
    let cut_short = &whole[..whole.len() / 2];
    fs::write(&database, cut_short).unwrap();

    let output = lustrumd().env("LUSTRUM_HOME", home.path()).output().unwrap();

    assert_refused(&output, "the database is damaged. The file is kept");
    assert_eq!(fs::read(&database).unwrap(), cut_short);
}

#[test]
fn a_damaged_database_stops_it() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1");
    drop(running);
    // Merges the log, so that everything is read from the database itself.
    drop(home.store());
    let connection = Connection::open(home.data().database()).unwrap();
    let page: i64 = connection
        .query_row(
            "SELECT rootpage * page_size FROM sqlite_schema, pragma_page_size WHERE name = 'message'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    drop(connection);
    let mut database = fs::read(home.data().database()).unwrap();
    database[page as usize - 4096..page as usize].fill(0xFF);
    fs::write(home.data().database(), &database).unwrap();
    home.claude().append(MAIN, reply(2, "msg_2"));

    let output = lustrumd().env("LUSTRUM_HOME", home.path()).output().unwrap();

    assert_refused(&output, "the database is damaged");
}

#[test]
fn a_file_that_cannot_be_read_is_logged_without_its_path() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1");
    drop(running);
    home.claude().append(MAIN, reply(2, "msg_2"));
    let unreadable = Unreadable::make(&home.claude().path(MAIN));

    let running = Running::start(&home.path());

    running.wait_for_log("part of the source can't be read");
    let log = running.log();
    let line = log.lines().find(|line| line.contains("can't be read")).unwrap();
    assert!(line.contains(r#"source="home" item=1 error="#), "{line}");
    assert!(!log.contains("orchard") && !log.contains("5e550000"), "{log}");
    drop(unreadable);
    wait_for_messages(&home, "msg_1 msg_2");
}

#[test]
fn malformed_lines_are_logged_together_with_their_item() {
    let home = Home::new();
    home.claude()
        .write(&MAIN.replace("0001.jsonl", "0002.jsonl"), reply(1, "msg_1"));
    let running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1");
    drop(running);
    let first = reply(2, "msg_2");
    let lines = "no JSON\n{\"type\":\nno JSON either\n{\"type\":\"fruit-basket\"}\n";
    home.claude().write(MAIN, first.clone() + lines);

    let running = Running::start(&home.path());

    running.wait_for_log("a type that was never seen before");
    let log = running.log();
    let item: i64 = find(&home, "SELECT id FROM source_item WHERE name LIKE '%0001.jsonl'").unwrap();
    let malformed: Vec<_> = log.lines().filter(|line| line.contains("malformed lines")).collect();
    assert_eq!(malformed.len(), 2, "{log}");
    for (error, position, lines) in [
        ("the record isn't valid JSON", first.len(), 2),
        ("the record is cut off", first.len() + "no JSON\n".len(), 1),
    ] {
        let line = malformed.iter().find(|line| line.contains(error)).unwrap();
        for field in [
            format!("item={item} "),
            format!("position={position} "),
            format!("lines={lines} "),
        ] {
            assert!(line.contains(&field), "{field}: {line}");
        }
    }
    assert!(!log.contains("unknown requests"), "{log}");
}

fn config_of(home: &Home) -> Config {
    Config::read(&home.path().join("config.toml"), Path::new("nowhere")).unwrap()
}

fn status_of(home: &Home) -> ServiceStatus {
    let client = Client::connect(&state_of(home)).unwrap();
    client.status().unwrap().wait().unwrap().value
}

/// Its status once everything that it has is stored.
fn imported(home: &Home) -> SourceStatus {
    let mut found = None;
    eventually("everything is stored", || {
        let [source] = status_of(home).sources.try_into().unwrap();
        let is_complete = source.up_to_date_since.is_some();
        found = is_complete.then_some(source);
        is_complete
    });
    found.unwrap()
}

fn state_of(home: &Home) -> PathBuf {
    home.path().join("state")
}

fn everything_in(time_zone: &str) -> Filter {
    Filter::new(time_zone, DateRange::default())
}

fn report_by(by: Dimension) -> ReportRequest {
    let filter = everything_in("Europe/London");
    ReportRequest { filter, by }
}

fn sessions_of(filter: Filter, sort_by: SessionColumn) -> SessionsRequest {
    SessionsRequest {
        filter,
        sort_by,
        direction: Direction::Descending,
        offset: 0,
        limit: 100,
        with_totals: false,
    }
}

fn tool_of(filter: Filter, name: &str, descriptor: Option<&str>) -> ToolRequest {
    ToolRequest {
        filter,
        name: name.to_owned(),
        descriptor: descriptor.map_or(DescriptorChoice::Any, |value| DescriptorChoice::Only(value.to_owned())),
        descriptors_by: DescriptorOrder::Calls,
        calls: CallList::Slowest,
    }
}

fn reindex(source: Option<&str>, day: Option<&str>, time_zone: &str) -> ReindexRequest {
    let day = day.map(|day| day.parse().unwrap());
    ReindexRequest {
        source: source.map(str::to_owned),
        dates: DateRange { first: day, last: day },
        time_zone: time_zone.to_owned(),
    }
}

fn session_of(id: &str, sync: bool) -> SessionRequest {
    SessionRequest {
        id: id.to_owned(),
        agent_type: None,
        sync,
    }
}

/// At least one of each kind. The last one stops the service.
fn every_request() -> Vec<Request> {
    // A new kind has to be added here and below.
    let _ = |request| match request {
        Request::Status
        | Request::Overview(_)
        | Request::Report(_)
        | Request::Sessions(_)
        | Request::Session(_)
        | Request::Tool(_)
        | Request::Efficiency(_)
        | Request::Prices(_)
        | Request::Projects
        | Request::FindSessions(_)
        | Request::FilterOptions
        | Request::SubscribeToChanges
        | Request::SubscribeToLive
        | Request::Reindex(_)
        | Request::UpdatePrices
        | Request::Stop => {}
    };
    let mut requests = vec![Request::Status];
    for time_zone in ["Europe/London", CONTENT] {
        for stack_by in [StackBy::Model, StackBy::Project] {
            let filter = everything_in(time_zone);
            let now = 0;
            requests.push(Request::Overview(OverviewRequest { filter, stack_by, now }));
        }
    }
    for by in [
        Dimension::Day,
        Dimension::Project,
        Dimension::Branch,
        Dimension::Model,
        Dimension::Tool,
        Dimension::Skill,
        Dimension::Subagent,
    ] {
        requests.push(Request::Report(report_by(by)));
    }
    let filter = || everything_in("Europe/London");
    for sort_by in [SessionColumn::Title, SessionColumn::Branches] {
        requests.push(Request::Sessions(sessions_of(filter(), sort_by)));
    }
    requests.extend([
        Request::Tool(tool_of(filter(), "Bash", None)),
        Request::Tool(tool_of(filter(), "Bash", Some("git commit"))),
        Request::Tool(tool_of(filter(), CONTENT, Some(CONTENT))),
        Request::Tool(ToolRequest {
            descriptor: DescriptorChoice::Without,
            descriptors_by: DescriptorOrder::FailureRate,
            calls: CallList::Denied,
            ..tool_of(filter(), "Bash", None)
        }),
        Request::Efficiency(EfficiencyRequest { filter: filter() }),
        Request::Prices(PricesRequest { now: 0 }),
        Request::Projects,
        Request::FilterOptions,
    ]);
    for text in ["", "pEARS", CONTENT] {
        let (text, limit) = (text.to_owned(), 10);
        requests.push(Request::FindSessions(FindSessionsRequest { text, limit }));
    }
    for source in [None, Some("home"), Some(CONTENT)] {
        let time_zone = if source.is_some() { "Europe/London" } else { CONTENT };
        requests.push(Request::Reindex(reindex(source, None, time_zone)));
    }
    requests.push(Request::Reindex(reindex(None, None, "Europe/London")));
    for (id, sync) in [(SESSION, false), (SESSION, true), (CONTENT, false), (CONTENT, true)] {
        requests.push(Request::Session(session_of(id, sync)));
    }
    requests.extend([
        Request::UpdatePrices,
        Request::SubscribeToLive,
        Request::SubscribeToChanges,
        Request::Stop,
    ]);
    requests
}

/// Every byte of the answers to every request, and to some that make no sense.
fn everything_sent_by(home: &Home) -> String {
    let stream = Stream::connect(&state_of(home)).unwrap();
    Hello::exchange(&stream).unwrap();
    let mut messages: Vec<_> = [
        format!(r#"{{"id":1,"request":"{MARKER}"}}"#),
        format!(r#"{{"id":1,"{MARKER}":0}}"#),
    ]
    .map(String::into_bytes)
    .to_vec();
    for (id, request) in (2..).zip(every_request()) {
        let slot = Some(MARKER.to_owned());
        let mut message = Vec::new();
        let frame = Frame::new(&ClientMessage { id, slot, request }).unwrap();
        frame.write(&mut message).unwrap();
        messages.push(message.split_off(size_of::<u32>()));
    }
    let next = || frame::read_body(&mut &stream, frame::MAX_FRAME_BYTES).unwrap();
    let mut sent = Vec::new();
    for message in messages {
        (&stream).write_all(&(message.len() as u32).to_le_bytes()).unwrap();
        (&stream).write_all(&message).unwrap();
        sent.extend(next());
    }
    sent.extend(iter::from_fn(next));
    sent.into_iter().map(|body| String::from_utf8(body).unwrap()).collect()
}

#[test]
fn what_is_stored_can_be_asked_for_before_anything_is_collected() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    drop(home.collected());
    let mut daemon = Daemon::start(claim(&home.path()), WORKER_PROGRAM.into(), Limits::default()).unwrap();

    daemon.listen(&config_of(&home), &Inbox::default()).unwrap();

    let client = Client::connect(&state_of(&home)).unwrap();
    let status = client.status().unwrap().wait().unwrap();
    assert_eq!(
        (status.value.sources[0].state, status.freshness.is_importing),
        (None, true)
    );
    assert_eq!(status.value.folders.data, home.data().path().display().to_string());
    let answer = client
        .report(report_by(Dimension::Model), None)
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(sessions_in(&answer.value), 1);
    let changed_at = find(&home, "SELECT changed_at FROM write_run ORDER BY id DESC LIMIT 1");
    assert_eq!(answer.freshness.changed_at, changed_at);
    assert!(changed_at.is_some());
    assert_eq!(client.subscribe_to_changes().unwrap().next().unwrap(), answer.freshness);
}

#[test]
fn prices_are_refused_until_those_of_this_start_are_stored() {
    let own = "[prices.models.\"claude-own\"]\ninput = 1.0\noutput = 2.0\n";
    // The second start finds everything stored already, and the third has no source.
    let home = Home::new();
    let source = home.claude().as_source("home");
    let with_source = format!("{source}{own}");
    for config in [&with_source, &with_source, &format!("source = []\n{own}")] {
        home.configure(config);
        let inbox = Inbox::default();
        let stopper = inbox.stopper();
        let mut daemon = Daemon::start(claim(&home.path()), WORKER_PROGRAM.into(), Limits::default()).unwrap();
        daemon.listen(&config_of(&home), &inbox).unwrap();
        let client = Client::connect(&state_of(&home)).unwrap();
        let ask = || client.prices(PricesRequest { now: 0 }, None).unwrap().wait();

        assert!(matches!(ask(), Err(ClientError::Refused(RequestError::Preparing))));
        assert!(client.projects(None).unwrap().wait().is_ok());

        thread::scope(|scope| {
            scope.spawn(|| {
                let mut prices = None;
                eventually("the prices are stored", || {
                    prices = ask().ok();
                    prices.is_some()
                });
                let prices = prices.unwrap().value;
                stopper.stop();
                let has = |model| prices.iter().any(|listed| listed.price.model == model);
                assert!(has("claude-own") && prices.len() > 1, "{prices:?}");
            });
            daemon.collect(&config_of(&home), inbox).unwrap();
        });
    }
}

impl Home {
    /// Until everything there is has been stored.
    fn collected(&self) -> Running {
        let running = Running::start(&self.path());
        wait_for_messages(self, "msg_1");
        running
    }
}

fn sessions_in(report: &Report) -> u64 {
    match report {
        Report::Usage(usage) => usage.total.sessions,
        Report::Tools(_) => panic!("{report:?}"),
    }
}

#[test]
fn the_status_says_how_a_source_is_doing() {
    let home = Home::new();
    let unknown = r#"{"type":"fruit-basket"}"#;
    let lines = format!("{}no JSON\n{unknown}\n{unknown}\n", reply(1, "msg_1"));
    home.claude().write(MAIN, &lines);
    home.claude().write(&MAIN.replace(".jsonl", "/pears.bin"), "");
    let _unreadable = {
        home.claude().write(SUBAGENT, reply(2, "msg_2"));
        Unreadable::make(&home.claude().path(SUBAGENT))
    };
    let _running = Running::start(&home.path());

    let source = imported(&home);

    assert_eq!(
        (source.name.as_str(), source.state),
        ("home", Some(SourceState::Online))
    );
    assert_eq!(source.path, home.claude().root().display().to_string());
    assert_eq!(source.following, Some(Following::Watching));
    assert_eq!(source.has_sessions_folder, Some(true));
    assert_eq!(source.remaining, Some(Remaining::default()));
    let unreadable: Vec<_> = source
        .unreadable
        .first
        .iter()
        .map(|part| (part.path.as_str(), part.error))
        .collect();
    let error = if cfg!(windows) {
        UnreadableError::Busy
    } else {
        UnreadableError::PermissionDenied
    };
    assert_eq!(unreadable, [(SUBAGENT, error)]);
    let files = vec![MAIN.replace(".jsonl", "/pears.bin")];
    assert_eq!(source.unrecognised_files, FirstOf { total: 1, first: files });
    let lines = MalformedLines {
        error: "invalid_json".to_owned(),
        lines: 1,
        files: 1,
    };
    assert_eq!(source.malformed_lines, [lines]);
    let types: Vec<_> = source.unknown_types.first.iter().collect();
    assert_eq!((types[0].name.as_deref(), types[0].times), (Some("fruit-basket"), 2));
    assert!(!home.data().copy().exists());
}

#[test]
fn a_restart_does_not_forget_what_was_skipped_or_count_it_twice() {
    const NEVER_SEEN: &str = "a type that was never seen before";
    let home = Home::new();
    let unknown = "{\"type\":\"fruit-basket\"}\n";
    home.claude()
        .write(MAIN, format!("{}no JSON\n{unknown}", reply(1, "msg_1")));
    let running = Running::start(&home.path());
    let before = imported(&home);
    running.wait_for_log(NEVER_SEEN);
    drop(running);

    let running = Running::start(&home.path());

    let after = imported(&home);
    assert_eq!(after.unknown_types.first[0].times, 1);
    assert_eq!(
        (&after.unknown_types, &after.malformed_lines),
        (&before.unknown_types, &before.malformed_lines)
    );
    home.claude().append(MAIN, unknown);
    eventually("it is seen again", || imported(&home).unknown_types.first[0].times == 2);
    assert!(!running.log().contains(NEVER_SEEN), "{}", running.log());
}

#[test]
fn a_session_that_exceeds_its_recorded_total_is_a_defect() {
    let home = Home::new();
    let transcript = |replies: u32| {
        let mut lines: Vec<_> = (0..replies)
            .map(|second| Main.reply(second, &format!("msg_{replies}_{second}"), &text()))
            .collect();
        lines.push(cost_state());
        text_of(&lines)
    };
    home.claude().write(MAIN, transcript(3));
    let other = transcript(1).replace(SESSION, "5e550000-0000-4000-8000-000000000002");
    home.claude()
        .write(&MAIN.replace("000001.jsonl", "000002.jsonl"), other);
    let defects_become = |expected: &[&str]| {
        eventually("the defects have been looked for", || {
            let defects = status_of(&home).defects;
            defects.is_some_and(|defects| {
                let sessions = defects.first.iter().map(|defect| defect.session.id.as_str());
                sessions.collect::<Vec<_>>() == expected
            })
        });
    };

    for _ in 0..2 {
        let running = Running::start(&home.path());
        defects_become(&[SESSION]);
        running.wait_for_log("more usage was computed for some sessions");
        assert!(!running.log().contains(SESSION), "{}", running.log());
        assert!(!home.data().copy().exists());
    }
    let defect = {
        let _running = Running::start(&home.path());
        let client = Client::connect(&state_of(&home)).unwrap();
        let changes = subscribed_to_changes(&client);
        let defects_are_told = |total: u64| {
            let is_total = |defects: &FirstOf<Defect>| defects.total == total;
            let status = next_status(&client, &changes, |status| {
                status.defects.as_ref().is_some_and(is_total)
            });
            status.defects.unwrap().first
        };
        let defect = defects_are_told(1).remove(0);
        home.claude().append(MAIN, reply(10, "msg_later"));
        defects_are_told(0);
        defect
    };
    // Three replies write 978 tokens to the cache each.
    assert_eq!(
        (
            defect.model.as_deref(),
            defect.measure,
            defect.computed,
            defect.recorded
        ),
        (Some("claude-alder-9"), Measure::CacheWrite, 2_934, 1_718)
    );
}

const REQUESTS: &str =
    "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/model-calls/calls.jsonl.record";
const OF_ONE_PROCESS: &str = "5e550000-0000-4000-8000-000000000002";
const EXPIRED: &str = "5e550000-0000-4000-8000-000000000003";

/// What the store's database of schema 1 was imported from. The transcript of the last session has expired since.
fn write_transcripts_of_schema_1(claude: &Claude) {
    let continued_in_another_process = text_of(&[
        title("Pruning pears"),
        Main.prompt(1, "p1"),
        Main.reply(2, "msg_1", &tool_use("toolu_1", "Bash", &shell_input())),
        Main.shell_result(3, "p1", "toolu_1"),
        Main.reply(4, "msg_2", &text()),
        turn_duration(5, 4_000),
        Main.prompt(20, "p2"),
        Main.reply(21, "msg_3", &text()),
        cost_state().but("1772445600000", "1772445615000"),
    ]);
    let mut of_one_process = every_record(Main);
    of_one_process.retain(|line| *line != cost_state());
    of_one_process.push(
        cost_state()
            .but(":42,", ":4200,")
            .but(":740,", ":74000,")
            .but(":16300,", ":1630000,")
            .but(":1718,", ":171800,"),
    );
    let write_as = |session: &str, content: &str| {
        let content = content
            .replace(SESSION, session)
            .replace("msg_", &format!("msg_{session}_"))
            .replace("toolu_", &format!("toolu_{session}_"));
        claude.write(&MAIN.replace(SESSION, session), content);
    };

    claude.write(MAIN, &continued_in_another_process);
    claude.write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_4", &text())]));
    claude.write(SUBAGENT_METADATA, agent_metadata());
    claude.write(REQUESTS, text_of(&every_request_record()));
    write_as(OF_ONE_PROCESS, &text_of(&of_one_process));
    write_as(EXPIRED, &continued_in_another_process);
}

fn write_database_of_schema_1(home: &Home) {
    let connection = Connection::open(home.data().database()).unwrap();
    connection
        .execute_batch(include_str!("../../lustrum-store/migrations/0001_initial.sql"))
        .unwrap();
    connection
        .execute_batch(include_str!("../../lustrum-store/migrations/fixtures/schema_1.sql"))
        .unwrap();
    let folder = home.claude().root().display().to_string();
    connection
        .execute("UPDATE source SET path = ?1 WHERE name = 'home'", [folder])
        .unwrap();
}

/// Every row by table, without prices and the models that have one, and without what only says when or by which parser a
/// row was stored.
fn facts_in(home: &Home) -> BTreeMap<String, Vec<Vec<Value>>> {
    let connection = Connection::open_with_flags(home.data().database(), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut tables = connection
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table'
                 AND name NOT IN ('meta', 'write_run', 'model', 'price', 'price_multiplier')",
        )
        .unwrap();
    let tables = tables.query_map([], |row| row.get::<_, String>(0)).unwrap();
    let rows_of = |table: String| {
        let mut rows = connection.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let is_fact = |(_, column): &(usize, &str)| {
            !column.ends_with("parser_version")
                && !["change_number", "reading", "checkpoint", "starts_at"].contains(column)
        };
        let facts: Vec<_> = rows
            .column_names()
            .enumerate()
            .filter(is_fact)
            .map(|(index, _)| index)
            .collect();
        let rows = rows.query_map([], |row| facts.iter().map(|&index| row.get(index)).collect());
        let rows = rows.unwrap().map(Result::unwrap).collect();
        (table, rows)
    };
    tables.map(Result::unwrap).map(rows_of).collect()
}

#[test]
fn an_upgrade_of_a_database_of_schema_1_loses_nothing_and_ends_a_defect_that_is_none() {
    let home = Home::new();
    write_transcripts_of_schema_1(&home.claude());
    home.claude().remove(&MAIN.replace(SESSION, EXPIRED));
    write_database_of_schema_1(&home);
    let before = facts_in(&home);
    let is_filled = |table: &str| !before[table].is_empty();
    assert!(
        ["message", "model_call", "tool_call", "compaction", "recorded_total"]
            .into_iter()
            .all(is_filled)
    );

    drop(home.store());
    let mut migrated = ReadOnlyStore::open(home.data().database()).unwrap();
    let snapshot = migrated.snapshot().unwrap();
    let sessions = snapshot.sessions_with_total(None).unwrap().into_iter();
    let mut defects: Vec<_> = sessions
        .filter_map(|session| snapshot.defect(session).unwrap())
        .map(|defect| defect.session.id)
        .collect();
    defects.sort_unstable();
    assert_eq!(defects, [SESSION, EXPIRED]);
    drop(snapshot);
    drop(migrated);
    assert_eq!(facts_in(&home), before);

    let _running = Running::start(&home.path());

    let read_again =
        format!("SELECT group_concat(parser_version = {PARSER_VERSION}) FROM source_item WHERE NOT expired");
    wait_until(&home, &read_again, "1,1,1,1".to_owned());
    eventually("only the session that can't be read again has a defect", || {
        let defects = status_of(&home).defects.map(|defects| defects.first);
        defects.is_some_and(|defects| defects.len() == 1 && defects[0].session.id == EXPIRED)
    });
    assert_eq!(facts_in(&home), before);
    let starts = "SELECT group_concat(starts_at, ' ') FROM (
                      SELECT DISTINCT external_id, coalesce(starts_at, 'unknown') AS starts_at
                      FROM recorded_total JOIN session ON session.id = session_id ORDER BY external_id)";
    assert_eq!(
        find(&home, starts),
        Some("1772445615000 1772445600000 unknown".to_owned())
    );
}

/// Whatever is stored from now on is told of.
fn subscribed_to_changes(client: &Client) -> Changes {
    let changes = client.subscribe_to_changes().unwrap();
    changes.next().unwrap();
    changes
}

/// Asks only when told to, so it waits for ever if nobody says that something has changed.
fn next_status(client: &Client, changes: &Changes, is_awaited: impl Fn(&ServiceStatus) -> bool) -> ServiceStatus {
    loop {
        changes.next().unwrap();
        let status = client.status().unwrap().wait().unwrap().value;
        if is_awaited(&status) {
            break status;
        }
    }
}

#[test]
fn clients_hear_when_nothing_can_be_stored_and_when_it_works_again() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let _running = Running::start(&home.path());
    imported(&home);
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);
    let next_status = |is_awaited: fn(&ServiceStatus) -> bool| next_status(&client, &changes, is_awaited);
    let other = Connection::open(home.data().database()).unwrap();

    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    home.claude().append(MAIN, reply(2, "msg_2"));

    let status = next_status(|status| status.storing_failure.is_some());
    assert_eq!(
        status.storing_failure.unwrap().reason,
        StoringFailureReason::DatabaseLocked
    );
    assert_eq!(status.sources[0].up_to_date_since, None);
    other.execute_batch("ROLLBACK").unwrap();
    let status = next_status(|status| status.storing_failure.is_none());
    assert!(status.sources[0].up_to_date_since.is_some());
    assert_eq!(find(&home, MESSAGES), Some("msg_1 msg_2".to_owned()));
}

#[test]
fn a_reindex_reads_everything_that_is_meant_again_and_changes_nothing_else() {
    let home = Home::new();
    let lines: Vec<_> = (0..60)
        .map(|second| Main.reply(second, &format!("msg_{second:02}"), &text()))
        .collect();
    home.claude().write(MAIN, text_of(&lines));
    let _running = Running::start(&home.path());
    imported(&home);
    let client = Client::connect(&state_of(&home)).unwrap();
    let reindex_and_wait = |request| {
        client.reindex(request).unwrap().wait().unwrap();
        eventually("it has been read again", || imported(&home).reindexing_since.is_none());
        let messages: i64 = find(&home, "SELECT count(*) FROM message").unwrap();
        let last_change: i64 = find(&home, "SELECT value FROM meta WHERE key = 'change_number'").unwrap();
        (messages, last_change)
    };

    let (messages, last_change) = reindex_and_wait(reindex(None, None, "UTC"));
    assert_eq!(messages, 60);
    assert_eq!(reindex_and_wait(reindex(Some("home"), None, "UTC")), (60, last_change));

    // An edit that keeps the size and both ends goes unnoticed until then.
    let edited = text_of(&lines).replace("msg_30", "msg_xx");
    home.claude().write(MAIN, edited);
    assert_eq!(
        reindex_and_wait(reindex(None, Some("2026-03-04"), "UTC")),
        (60, last_change)
    );
    assert_eq!(reindex_and_wait(reindex(None, Some("2026-03-02"), "UTC")).0, 61);

    let refused = client
        .reindex(reindex(Some("orchard"), None, "UTC"))
        .unwrap()
        .wait()
        .unwrap_err();
    assert!(
        matches!(refused, ClientError::Refused(RequestError::UnknownSource)),
        "{refused}"
    );
}

#[test]
fn clients_hear_of_a_reindex_and_of_what_cannot_be_read() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let _running = Running::start(&home.path());
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);
    eventually("the first search has ended", || status_of(&home).defects.is_some());
    let last_change = || find::<i64>(&home, "SELECT value FROM meta WHERE key = 'change_number'");
    let before = last_change();

    client.reindex(reindex(None, None, "UTC")).unwrap().wait().unwrap();
    next_status(&client, &changes, |status| status.sources[0].reindexing_since.is_none());

    let unreadable = Unreadable::make(&home.claude().path(MAIN));
    client.reindex(reindex(None, None, "UTC")).unwrap().wait().unwrap();
    next_status(&client, &changes, |status| status.sources[0].unreadable.total == 1);
    drop(unreadable);
    next_status(&client, &changes, |status| status.sources[0].unreadable.total == 0);
    assert_eq!(last_change(), before);
}

#[test]
fn a_reindex_that_is_asked_for_many_times_is_logged_once_while_one_waits() {
    const ASKED: &str = "a client asked to have what there is read again";
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let running = Running::start(&home.path());
    imported(&home);
    let client = Client::connect(&state_of(&home)).unwrap();
    let other = Connection::open(home.data().database()).unwrap();

    // Nothing can be stored until this ends, so the reindex can't end either.
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    home.claude().append(MAIN, reply(2, "msg_2"));
    eventually("storing has failed", || status_of(&home).storing_failure.is_some());
    for source in [None, Some("home"), None] {
        client.reindex(reindex(source, None, "UTC")).unwrap().wait().unwrap();
    }
    other.execute_batch("ROLLBACK").unwrap();
    eventually("it has been read again", || imported(&home).reindexing_since.is_none());
    assert_eq!(running.log().matches(ASKED).count(), 1, "{}", running.log());

    client.reindex(reindex(None, None, "UTC")).unwrap().wait().unwrap();
    eventually("it is logged again", || running.log().matches(ASKED).count() == 2);
}

/// The only way to the network for a `lustrumd` that uses it. It lets nobody through, and passes on what it was asked for.
fn proxy() -> (String, Receiver<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (sender, asked) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let head = BufReader::new(&stream).lines().map_while(Result::ok);
            let head = head.take_while(|line| !line.is_empty()).collect();
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n");
            sender.send(head).unwrap();
        }
    });
    (address, asked)
}

#[test]
fn with_a_home_of_its_own_only_a_client_that_asks_for_newer_prices_makes_it_use_the_network() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let (proxy, asked) = proxy();
    let running = Running::spawn(lustrumd().env("LUSTRUM_HOME", home.path()).env("ALL_PROXY", proxy));
    imported(&home);
    eventually("the first search has ended", || status_of(&home).defects.is_some());
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);

    client.update_prices().unwrap().wait().unwrap();

    let status = next_status(&client, &changes, |status| status.prices.problem.is_some());
    assert_eq!(status.update, None);
    assert_eq!(status.prices.checking_since, None);
    assert_eq!(status.prices.problem.unwrap().kind, PriceCheckProblem::Unreachable);
    assert_eq!(
        asked.recv().unwrap(),
        [
            "CONNECT raw.githubusercontent.com:443 HTTP/1.1",
            "Host: raw.githubusercontent.com:443",
            "User-Agent: lustrum",
            "Proxy-Connection: Keep-Alive",
        ]
    );
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    running.wait_for_log("a client asked for newer prices");
    running.wait_for_log("newer prices could not be looked for: LiteLLM's price list can't be downloaded");
}

#[test]
fn a_failed_look_for_newer_prices_is_not_repeated_by_a_restart() {
    let home = Home::new();
    home.configure(&(home.claude().as_source("home") + "[prices]\nauto_update = true\n"));
    let (proxy, asked) = proxy();
    let start = || Running::spawn(lustrumd().env("LUSTRUM_HOME", home.path()).env("ALL_PROXY", &proxy));

    let running = start();
    running.wait_for_log("newer prices are looked for, as config.toml says");
    asked.recv().unwrap();
    eventually("it has failed", || status_of(&home).prices.problem.is_some());
    let failed = "SELECT failure FROM price_check";
    wait_until(&home, failed, "unreachable".to_owned());
    let prices = status_of(&home).prices;
    drop(running);

    let _running = start();
    home.claude().write(MAIN, reply(1, "msg_1"));
    wait_for_messages(&home, "msg_1");
    assert_eq!(asked.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(status_of(&home).prices, prices);
    assert!(prices.auto_update);
}

#[test]
fn clients_hear_when_an_import_ends() {
    let home = Home::new();
    for file in 0..40 {
        let lines: Vec<_> = (0..60)
            .map(|second| Main.reply(second, &format!("msg_{file:02}_{second:02}"), &text()))
            .collect();
        let path = MAIN.replace("0001.jsonl", &format!("{file:04}.jsonl"));
        home.claude().write(&path, text_of(&lines));
    }
    let claim = claim(&home.path());
    let mut daemon = Daemon::start(claim, WORKER_PROGRAM.into(), Limits::default()).unwrap();
    let (config, inbox) = (config_of(&home), Inbox::default());
    let stopper = inbox.stopper();
    daemon.listen(&config, &inbox).unwrap();
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = client.subscribe_to_changes().unwrap();
    assert!(changes.next().unwrap().is_importing);

    thread::scope(|scope| {
        let collecting = scope.spawn(|| daemon.collect(&config, inbox));
        while changes.next().unwrap().is_importing {}
        let messages: Option<i64> = find(&home, "SELECT count(*) FROM message");
        let status = client.status().unwrap().wait().unwrap();
        stopper.stop();
        collecting.join().unwrap().unwrap();

        assert_eq!(messages, Some(40 * 60));
        assert!(!status.freshness.is_importing);
        assert!(status.value.sources[0].up_to_date_since.is_some());
    });
}

#[test]
fn clients_hear_of_what_is_collected_and_then_find_it_in_their_answers() {
    let home = Home::new();
    let _running = Running::start(&home.path());
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);

    home.claude().write(MAIN, reply(1, "msg_1"));

    loop {
        let notice = changes.next().unwrap();
        let answer = client.report(report_by(Dimension::Day), None).unwrap().wait().unwrap();
        assert!(answer.freshness.changed_at >= notice.changed_at);
        if sessions_in(&answer.value) == 1 {
            break;
        }
    }
}

#[test]
fn clients_get_what_the_worker_answers_to_each_kind_of_request() {
    use lustrum_query::worker;

    let home = Home::new();
    let session = |second: u32, message: &str, call: &str| {
        text_of(&[
            Main.reply(second, message, &tool_use(call, "Bash", &shell_input())),
            Main.shell_result(second + 1, "p1", call),
            Main.reply(second + 2, &format!("{message}_done"), &text()),
        ])
    };
    home.claude().write(MAIN, session(1, "msg_1", "toolu_1"));
    let other = session(11, "msg_2", "toolu_2")
        .replace(SESSION, "5e550000-0000-4000-8000-000000000002")
        .replace("feature/pears", "main");
    home.claude()
        .write(&MAIN.replace("000001.jsonl", "000002.jsonl"), other);
    let _running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1 msg_1_done msg_2 msg_2_done");
    let mut filter = everything_in("Europe/London");
    filter.branches = vec![Some("feature/pears".to_owned())];
    let sessions = sessions_of(filter.clone(), SessionColumn::StartedAt);
    let tools = tool_of(filter.clone(), "Bash", None);
    let overview = OverviewRequest {
        filter: filter.clone(),
        stack_by: StackBy::Model,
        now: Timestamp::now().as_millisecond(),
    };
    let efficiency = EfficiencyRequest { filter };
    let state = state_of(&home);
    let client = Client::connect(&state).unwrap();

    let page = client.sessions(sessions.clone(), Some("page")).unwrap().wait().unwrap();
    let usage = client.tool(tools.clone(), None).unwrap().wait().unwrap();
    let trends = client.efficiency(efficiency.clone(), None).unwrap().wait().unwrap();
    let summary = client.overview(overview.clone(), None).unwrap().wait().unwrap();

    stop_service(&state).unwrap();
    let worker = Supervisor::start(WORKER_PROGRAM.into(), home.data(), Limits::default()).unwrap();
    let answer = |request| worker.request(&request).unwrap();
    assert_eq!((page.value.total, page.value.rows.len()), (1, 1));
    assert_eq!(usage.value.totals.calls, 1);
    let calls = trends.value.buckets.iter().map(|bucket| bucket.succeeded_tool_calls);
    assert_eq!(calls.sum::<u64>(), 1);
    assert_eq!(summary.value.totals.sessions, 1);
    assert_eq!(
        answer(worker::Request::Overview(overview)),
        worker::Answer::Overview(Box::new(summary.value))
    );
    assert_eq!(
        answer(worker::Request::Sessions(sessions)),
        worker::Answer::Sessions(page.value)
    );
    assert_eq!(
        answer(worker::Request::Tool(tools)),
        worker::Answer::Tool(Box::new(usage.value))
    );
    assert_eq!(
        answer(worker::Request::Efficiency(efficiency)),
        worker::Answer::Efficiency(trends.value)
    );
}

#[test]
fn the_worker_finds_what_a_new_message_makes_inefficient_and_what_it_could_have_saved() {
    let home = Home::new();
    home.configure(&format!(
        "{}[prices.models.claude-alder-9]\ninput = 5\noutput = 25\ncache_read = 0.5\ncache_write_5m = 6.25\n\
         cache_write_1h = 10\n",
        home.claude().as_source("home")
    ));
    home.claude().write(MAIN, reply(1, "msg_1"));
    let _running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1");
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);
    let efficiency = || {
        let request = EfficiencyRequest {
            filter: everything_in("Europe/London"),
        };
        client.efficiency(request, None).unwrap().wait().unwrap().value
    };
    assert_eq!(efficiency().findings().total, 0);

    let usage = usage(20_000, 340, 1_000, 0, 100_000, 150);
    home.claude()
        .append(MAIN, text_of(&[Main.reply_with(2, "msg_2", &text(), &usage)]));
    let found = loop {
        changes.next().unwrap();
        let found = efficiency();
        if found.findings().total > 0 {
            break found;
        }
    };

    let [finding] = found.findings().first.try_into().unwrap();
    let expected = Evidence::LowCacheHit {
        messages: 1,
        cache_read_tokens: 1_000,
        uncached_tokens: 120_000,
        after_5m_lifetime: 0,
        after_1h_lifetime: 0,
    };
    assert_eq!((&finding.evidence, finding.session.id.as_str()), (&expected, SESSION));
    assert_eq!(finding.involved[0].id, "msg_2");
    let above_reading = 20_000 * (5_000 - 500) + 100_000 * (10_000 - 500);
    assert_eq!(finding.avoidable_nanodollars, Some(above_reading));
}

/// A process that has a session open, and does nothing until it is killed.
struct Agent {
    process: Child,
    started_at: i64,
}

impl Agent {
    fn start() -> Self {
        let process = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "wait_for_the_end_of_the_input"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            process,
            started_at: Timestamp::now().as_millisecond(),
        }
    }

    /// It doesn't say which machine it is on, so that this one is assumed.
    fn open(&self) -> OpenSession<'static> {
        OpenSession {
            process: self.process.id(),
            session: SESSION,
            status: "busy",
            started_at: self.started_at,
            domain: "",
        }
    }

    fn kill(&mut self) {
        self.process.kill().unwrap();
        self.process.wait().unwrap();
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
#[ignore = "only a process for other tests to start"]
fn wait_for_the_end_of_the_input() {
    std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).unwrap();
}

/// Moves the hour that the fixtures play in to the one that begins with the start of the process.
fn since_start_of(agent: &Agent, lines: &[String]) -> String {
    let hour: Timestamp = at(0).parse().unwrap();
    let text = text_of(lines);
    let mut moved = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("2026-03-02T10:") {
        let (before, after) = rest.split_at(start);
        let (time, after) = after.split_at(at(0).len());
        let since = time.parse::<Timestamp>().unwrap().as_millisecond() - hour.as_millisecond();
        let time = Timestamp::from_millisecond(agent.started_at + since).unwrap();
        moved.extend([before, &time.to_string()]);
        rest = after;
    }
    moved + rest
}

/// Waits until the only running session is like that, and returns it with everything told of its events meanwhile.
#[track_caller]
fn next_running(live: &Live, is_awaited: impl Fn(&LiveSession) -> bool) -> (LiveSession, Vec<LiveEvent>) {
    let mut events = Vec::new();
    loop {
        for session in live.next().unwrap().sessions {
            events.extend(session.events);
            if is_awaited(&session.summary) {
                return (session.summary, events);
            }
        }
    }
}

fn main_call(session: &LiveSession) -> Option<&ToolCallDetail> {
    let main = session.at_work.first.first();
    main.filter(|thread| thread.thread == ThreadId::Main)?
        .open_call
        .as_ref()
}

#[test]
fn a_running_session_is_followed_until_its_process_ends_without_tidying_up() {
    let home = Home::new();
    let mut agent = Agent::start();
    let write = |path: &str, lines: &[String]| {
        let text = since_start_of(&agent, lines);
        if home.claude().path(path).exists() {
            home.claude().append(path, text);
        } else {
            home.claude().write(path, text);
        }
    };
    let shell = &described_calls()[0].1;
    write(
        MAIN,
        &[
            Main.prompt(0, "p1"),
            Main.reply(1, "msg_1", &tool_use("toolu_1", "Bash", shell)),
            title("Pears"),
        ],
    );
    home.claude().write(&agent.open().path(), agent.open().json());
    let running = Running::start(&home.path());
    let state = state_of(&home);
    let client = Client::connect(&state).unwrap();
    let live = client.subscribe_to_live().unwrap();

    let (shown, events) = next_running(&live, |session| session.title.is_some());
    let call = main_call(&shown).cloned().unwrap();
    let answer = client
        .session(session_of(SESSION, false), None)
        .unwrap()
        .wait()
        .unwrap()
        .value;
    let summary = answer.summary;
    assert_eq!(shown.session, summary.session);
    assert_eq!((shown.title, shown.project), (summary.title, summary.project));
    assert_eq!(shown.cost, Some(summary.usage.cost));
    assert_eq!(shown.cost.unwrap().unpriced_tokens, 6_930);
    assert_eq!(
        (shown.context_tokens, shown.started_at),
        (answer.context_tokens, summary.started_at)
    );
    assert_eq!(shown.model.as_deref(), Some("claude-alder-9"));
    assert_eq!(
        (shown.state, shown.sources),
        (Some(LiveState::Busy), vec!["home".to_owned()])
    );
    assert_eq!(
        (call.id.as_str(), call.descriptor.as_deref()),
        ("toolu_1", Some("git commit"))
    );
    assert_eq!(call.started_at, agent.started_at + 1_000);
    assert_eq!(events.len(), 2);

    write(MAIN, &[Main.shell_result(2, "p1", "toolu_1")]);
    write(
        SUBAGENT,
        &[
            Subagent.prompt(2, "p1"),
            Subagent.reply(3, "msg_2", &tool_use("toolu_2", "Bash", shell)),
        ],
    );
    let (shown, events) = next_running(&live, |session| {
        main_call(session).is_none() && session.active_subagents == 1
    });
    assert_eq!(shown.cost.unwrap().unpriced_tokens, 2 * 6_930);
    let [_, subagent] = &shown.at_work.first[..] else {
        panic!("{shown:?}");
    };
    let call = subagent.open_call.as_ref().unwrap();
    assert_eq!(
        (call.id.as_str(), call.descriptor.as_deref()),
        ("toolu_2", Some("git commit"))
    );
    let ended_at = |event: &LiveEvent| match &event.event {
        LiveEventKind::ToolCall(call) if call.id == "toolu_1" => call.ended_at,
        _ => None,
    };
    assert_eq!(events.iter().find_map(ended_at), Some(agent.started_at + 2_000));

    write(SUBAGENT, &[Subagent.last_result(4, "p1", "toolu_2")]);
    let (_, events) = next_running(&live, |session| session.active_subagents == 0);
    let has_ended = |event: &LiveEvent| matches!(event.event, LiveEventKind::SubagentEnded { .. });
    assert!(events.iter().any(has_ended));

    let idle = OpenSession {
        status: "idle",
        ..agent.open()
    };
    home.claude().write(&idle.path(), idle.json());
    next_running(&live, |session| session.state == Some(LiveState::Idle));
    drop(running);
    let _running = Running::start(&home.path());
    let client = Client::connect(&state).unwrap();
    let live = client.subscribe_to_live().unwrap();
    let (_, events) = next_running(&live, |session| session.title.is_some());
    assert!(events.len() >= 4, "{events:?}");

    agent.kill();

    while live.next().unwrap().ended.is_empty() {}
    let live = client.subscribe_to_live().unwrap();
    assert_eq!(live.next().unwrap(), LiveUpdate::default());
    assert!(home.claude().path(&idle.path()).exists());
}

#[test]
fn a_main_thread_that_has_finished_is_at_work_again_before_the_first_reply_to_a_prompt() {
    let home = Home::new();
    let agent = Agent::start();
    let final_reply = |second, id: &str| {
        Main.reply(second, id, &text())
            .but(r#""stop_reason":"tool_use""#, r#""stop_reason":"end_turn""#)
    };
    let write = |path: &str, lines: &[String]| home.claude().write(path, since_start_of(&agent, lines));
    write(MAIN, &[Main.prompt(0, "p1"), final_reply(1, "msg_1")]);
    let call = tool_use("toolu_1", "Bash", &described_calls()[0].1);
    write(SUBAGENT, &[Subagent.prompt(0, "p1"), Subagent.reply(1, "msg_2", &call)]);
    home.claude().write(&agent.open().path(), agent.open().json());
    let _running = Running::start(&home.path());
    let client = Client::connect(&state_of(&home)).unwrap();
    let live = client.subscribe_to_live().unwrap();
    let main_is_listed = |is_listed: bool| {
        next_running(&live, |session| {
            let threads = session.at_work.first.iter().map(|thread| &thread.thread);
            let mains = threads.filter(|thread| **thread == ThreadId::Main).count();
            session.active_subagents == 1 && mains == usize::from(is_listed)
        });
    };
    let append = |lines: &[String]| home.claude().append(MAIN, since_start_of(&agent, lines));

    main_is_listed(false);
    append(&[Main.prompt(2, "p2")]);
    main_is_listed(true);
    append(&[final_reply(3, "msg_3")]);
    main_is_listed(false);
    let notice = r#""origin":{"kind":"task-notification"},"promptSource":"system","turnOrigin":"task_notification","#;
    append(&[Main.user(4, "p3", notice)]);
    main_is_listed(true);
}

/// Takes in what is told until the running sessions are like that.
#[track_caller]
fn follow(live: &Live, picture: &mut LivePicture, is_awaited: impl Fn(&LivePicture) -> bool) {
    while !is_awaited(picture) {
        picture.apply(live.next().unwrap());
    }
}

/// What a client sees that has only just come.
fn picture_of(home: &Home) -> LivePicture {
    let client = Client::connect(&state_of(home)).unwrap();
    let mut picture = LivePicture::default();
    picture.apply(client.subscribe_to_live().unwrap().next().unwrap());
    picture
}

fn has_messages(picture: &LivePicture, session: &str, count: u64) -> bool {
    let shown = picture
        .sessions
        .values()
        .find(|shown| shown.summary.session.id == session);
    let cost = shown.and_then(|shown| shown.summary.cost);
    cost.is_some_and(|cost| cost.unpriced_tokens == count * 6_930)
}

#[test]
fn a_source_that_is_removed_ends_its_sessions_and_no_others() {
    let home = Home::new();
    let agent = Agent::start();
    let other = Claude::new(home.path().join("elsewhere"));
    let of_other = OpenSession {
        session: "5e550000-0000-4000-8000-000000000002",
        ..agent.open()
    };
    home.claude().write(MAIN, reply(1, "msg_1"));
    home.claude().write(&agent.open().path(), agent.open().json());
    other.write(&MAIN.replace("0001.jsonl", "0002.jsonl"), reply(2, "msg_2"));
    other.write(&of_other.path(), of_other.json());
    home.configure(&(home.claude().as_source("home") + &other.as_source("other")));
    let _running = Running::start(&home.path());
    let client = Client::connect(&state_of(&home)).unwrap();
    let live = client.subscribe_to_live().unwrap();
    let mut picture = LivePicture::default();
    follow(&live, &mut picture, |picture| {
        has_messages(picture, SESSION, 1) && has_messages(picture, of_other.session, 1)
    });

    home.configure(&home.claude().as_source("home"));

    follow(&live, &mut picture, |picture| picture.sessions.len() == 1);
    assert!(has_messages(&picture, SESSION, 1));
    assert_eq!(picture_of(&home), picture);
    assert!(other.path(&of_other.path()).exists());
    wait_for_messages(&home, "msg_1 msg_2");
}

#[test]
fn a_source_that_is_changed_ends_with_the_right_picture() {
    let home = Home::new();
    let agent = Agent::start();
    let file = agent.open();
    home.claude().write(MAIN, reply(1, "msg_1"));
    home.claude().write(&file.path(), file.json());
    let _running = Running::start(&home.path());
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);
    let live = client.subscribe_to_live().unwrap();
    let mut picture = LivePicture::default();
    follow(&live, &mut picture, |picture| has_messages(picture, SESSION, 1));
    let entry = home.claude().as_source("home");

    for (config, name, messages) in [
        (format!("{entry}mode = 'poll'\n"), "home", 2),
        (entry.replace("'home'", "'renamed'"), "renamed", 3),
    ] {
        home.configure(&config);
        next_status(&client, &changes, |status| {
            let source = &status.sources[0];
            let is_polled = matches!(source.following, Some(Following::Polling(_)));
            source.name == name && source.up_to_date_since.is_some() && is_polled == config.contains("poll")
        });
        home.claude().append(MAIN, reply(messages, &format!("msg_{messages}")));

        follow(&live, &mut picture, |picture| {
            let sessions = picture.sessions.values();
            has_messages(picture, SESSION, messages.into())
                && sessions.map(|shown| &shown.summary.sources).eq([&[name]])
        });
        assert_eq!(picture_of(&home), picture);
    }
}

#[test]
fn a_changed_override_changes_the_cost_of_a_running_session_at_once() {
    let home = Home::new();
    let agent = Agent::start();
    home.claude().write(MAIN, reply(1, "msg_1"));
    home.claude().write(&agent.open().path(), agent.open().json());
    let _running = Running::start(&home.path());
    let client = Client::connect(&state_of(&home)).unwrap();
    let live = client.subscribe_to_live().unwrap();
    let mut picture = LivePicture::default();
    follow(&live, &mut picture, |picture| has_messages(picture, SESSION, 1));

    let source = home.claude().as_source("home");
    home.configure(&format!(
        "{source}[prices.models.claude-alder-9]\ninput = 5\noutput = 25\ncache_read = 0.5\n\
         cache_write_5m = 6.25\ncache_write_1h = 10\n"
    ));

    follow(&live, &mut picture, |picture| !has_messages(picture, SESSION, 1));
    let shown = picture.sessions.into_values().next().unwrap();
    assert_eq!(shown.summary.cost.unwrap().nanodollars, Some(20_847_500));
}

fn synced(client: &Client, id: &str) -> Result<SessionDetail, ClientError> {
    Ok(client.session(session_of(id, true), None)?.wait()?.value)
}

/// How many messages of each thread have a known context.
fn messages_in(session: &SessionDetail) -> Vec<usize> {
    let threads = session.threads.iter();
    threads.map(|thread| thread.context_over_time.len()).collect()
}

#[test]
fn a_line_written_just_before_a_synced_request_is_in_its_answer() {
    for mode in ["watch", "poll"] {
        let home = Home::new();
        let claude = home.claude();
        home.configure(&format!("{}mode = '{mode}'\n", claude.as_source("home")));
        claude.write(MAIN, reply(1, "msg_1"));
        let _running = home.collected();
        let client = Client::connect(&state_of(&home)).unwrap();

        for number in 2..12 {
            claude.append(MAIN, reply(number, &format!("msg_{number}")));
            let session = synced(&client, SESSION).unwrap();
            assert_eq!(session.is_synced, Some(true));
            assert_eq!(messages_in(&session), [number as usize], "{mode}");
        }
        claude.write(SUBAGENT, text_of(&[Subagent.reply(20, "msg_sub", &text())]));
        assert_eq!(messages_in(&synced(&client, SESSION).unwrap()), [11, 1], "{mode}");

        for number in 2..12 {
            let id = format!("5e550000-0000-4000-8000-0000000000{number:02}");
            let new = reply(1, &format!("msg_of_{number}")).replace(SESSION, &id);
            claude.write(&MAIN.replace(SESSION, &id), new);
            let session = synced(&client, &id).unwrap();
            assert_eq!(
                (messages_in(&session), session.is_synced),
                (vec![1], Some(true)),
                "{mode}"
            );
        }
        let unknown = synced(&client, "5e550000");
        assert!(matches!(
            unknown,
            Err(ClientError::Refused(RequestError::UnknownSession))
        ));
    }
}

#[test]
fn a_source_out_of_reach_only_matters_to_a_session_that_is_not_found() {
    let home = Home::new();
    let away = Claude::new(home.path().join("away"));
    home.configure(&(away.as_source("away") + &home.claude().as_source("home")));
    home.claude().write(MAIN, reply(1, "msg_1"));
    let _running = home.collected();
    wait_until(&home, STATES, "away offline, home online".to_owned());
    let client = Client::connect(&state_of(&home)).unwrap();

    assert_eq!(synced(&client, SESSION).unwrap().is_synced, Some(true));
    let unknown = synced(&client, "5e550000");

    assert!(matches!(
        unknown,
        Err(ClientError::Refused(RequestError::SessionNotReadYet))
    ));
}

#[test]
fn a_source_out_of_reach_does_not_matter_to_a_session_that_was_deleted_from_it() {
    let home = Home::new();
    let away = Claude::new(home.path().join("away"));
    home.configure(&(away.as_source("away") + &home.claude().as_source("home")));
    for copy in [&away, &home.claude()] {
        copy.write(MAIN, reply(1, "msg_1"));
    }
    let running = home.collected();
    wait_until(&home, "SELECT count(*) FROM source_item", 2);
    away.remove(MAIN);
    wait_until(&home, "SELECT sum(expired) FROM source_item", 1);
    drop(running);
    fs::rename(away.root(), home.path().join("aside")).unwrap();

    let _running = Running::start(&home.path());
    wait_until(&home, STATES, "away offline, home online".to_owned());
    let client = Client::connect(&state_of(&home)).unwrap();

    assert_eq!(synced(&client, SESSION).unwrap().is_synced, Some(true));
}

#[test]
fn a_sync_does_not_vouch_for_a_source_whose_new_folder_is_out_of_reach() {
    let home = Home::new();
    let away = Claude::new(home.path().join("away"));
    home.configure(&(away.as_source("away") + &home.claude().as_source("home")));
    for copy in [&away, &home.claude()] {
        copy.write(MAIN, reply(1, "msg_1"));
    }
    let running = home.collected();
    wait_until(&home, "SELECT count(*) FROM source_item", 2);
    drop(running);
    let nowhere = Claude::new(home.path().join("nowhere"));
    home.configure(&(nowhere.as_source("away") + &home.claude().as_source("home")));

    let _running = Running::start(&home.path());
    wait_until(&home, STATES, "away offline, home online".to_owned());
    let client = Client::connect(&state_of(&home)).unwrap();

    assert_eq!(synced(&client, SESSION).unwrap().is_synced, Some(false));
}

#[test]
fn a_sync_that_finds_nothing_new_is_no_news_to_anyone() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let _running = home.collected();
    imported(&home);
    eventually("the first search has ended", || status_of(&home).defects.is_some());
    let client = Client::connect(&state_of(&home)).unwrap();
    let changes = subscribed_to_changes(&client);

    for _ in 0..5 {
        assert_eq!(synced(&client, SESSION).unwrap().is_synced, Some(true));
        assert!(synced(&client, "5e550000").is_err());
    }
    // Longer than a notice can be held back.
    thread::sleep(Duration::from_millis(600));
    home.claude().append(MAIN, reply(2, "msg_2"));
    let session = client.session(session_of(SESSION, true), None).unwrap().wait().unwrap();

    assert_eq!(messages_in(&session.value), [2]);
    assert_eq!(changes.next().unwrap(), session.freshness);
}

#[test]
fn a_sync_is_answered_in_time_although_a_reindex_cannot_go_on() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let _running = home.collected();
    imported(&home);
    let client = Client::connect(&state_of(&home)).unwrap();
    let other = Connection::open(home.data().database()).unwrap();

    // Nothing can be stored until this ends.
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    home.claude().append(MAIN, reply(2, "msg_2"));
    client.reindex(reindex(None, None, "UTC")).unwrap().wait().unwrap();
    let start = Instant::now();
    let session = synced(&client, SESSION).unwrap();
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    assert_eq!((messages_in(&session), session.is_synced), (vec![1], Some(false)));

    other.execute_batch("ROLLBACK").unwrap();
    eventually("it has been read again", || imported(&home).reindexing_since.is_none());
    let session = synced(&client, SESSION).unwrap();
    assert_eq!((messages_in(&session), session.is_synced), (vec![2], Some(true)));
}

#[test]
fn the_transcript_is_the_copy_that_is_left() {
    let home = Home::new();
    let copies = ["one", "two"].map(|name| Claude::new(home.path().join(name)));
    let sources = ["one", "two"].iter().zip(&copies);
    let sources: String = sources.map(|(name, copy)| copy.as_source(name)).collect();
    home.configure(&sources);
    for copy in &copies {
        copy.write(MAIN, reply(1, "msg_1"));
    }
    let _running = home.collected();
    wait_until(&home, "SELECT count(*) FROM source_item", 2);
    let client = Client::connect(&state_of(&home)).unwrap();

    copies[0].remove(MAIN);
    let session = synced(&client, SESSION).unwrap();

    let transcript = session.transcript.unwrap();
    assert_eq!((transcript.source.as_str(), transcript.expired), ("two", false));
}

#[test]
fn a_source_with_another_name_takes_over_its_sessions() {
    let home = Home::new();
    let claude = home.claude();
    let away = Claude::new(home.path().join("away")).as_source("away");
    home.configure(&(claude.as_source("old") + &away));
    claude.write(MAIN, reply(1, "msg_1"));
    drop(home.collected());
    home.configure(&(claude.as_source("new") + &away));
    let _running = Running::start(&home.path());
    let client = Client::connect(&state_of(&home)).unwrap();
    // From the first answer on, nobody is told of a source that isn't followed.
    let sources = client.status().unwrap().wait().unwrap().value.sources;
    let names: Vec<_> = sources.into_iter().map(|source| source.name).collect();
    assert_eq!(names, ["new", "away"]);
    let of_others = "SELECT count(*) FROM source_item JOIN source ON source.id = source_id
                     WHERE NOT expired AND source.name NOT IN ('new', 'away')";
    assert_eq!(find(&home, of_others), Some(0));
    wait_until(&home, "SELECT group_concat(expired) FROM source_item", "1,0".to_owned());
    let whose = |session: &SessionDetail| {
        let transcript = session.transcript.clone().unwrap();
        (transcript.source, transcript.expired, session.is_synced)
    };

    claude.append(MAIN, reply(2, "msg_2"));
    let session = synced(&client, SESSION).unwrap();
    assert_eq!(messages_in(&session), [2]);
    assert_eq!(whose(&session), ("new".to_owned(), false, Some(true)));

    claude.remove(MAIN);
    let session = synced(&client, SESSION).unwrap();
    assert!(session.transcript.unwrap().expired);
}

#[test]
fn a_session_is_the_same_as_in_the_list_and_needs_no_worker() {
    let home = Home::new();
    let main = [
        Main.prompt(1, "p1"),
        Main.reply(2, "msg_1", &tool_use("toolu_1", "Bash", &shell_input())),
        Main.shell_result(3, "p1", "toolu_1"),
        title("Pears"),
    ];
    home.claude().write(MAIN, text_of(&main));
    home.claude()
        .write(SUBAGENT, text_of(&[Subagent.reply(4, "msg_sub", &text())]));
    home.claude().write(SUBAGENT_METADATA, agent_metadata());
    let _running = Running::start(&home.path());
    wait_for_messages(&home, "msg_1 msg_sub");
    let client = Client::connect(&state_of(&home)).unwrap();

    let session = synced(&client, SESSION).unwrap();

    assert!(!home.data().copy().exists());
    let transcript = session.transcript.unwrap();
    assert_eq!(Path::new(&transcript.path), home.claude().path(MAIN));
    let list = sessions_of(everything_in("Europe/London"), SessionColumn::StartedAt);
    let page = client.sessions(list, None).unwrap().wait().unwrap().value;
    assert_eq!(page.rows, [session.summary]);
}

/// Three calls of `git commit` that fail one after another, from that second on.
fn failing_calls(second: u32) -> Vec<String> {
    let (name, input) = described_calls().swap_remove(0);
    let calls = (second..).step_by(2).zip(["toolu_a", "toolu_b", "toolu_c"]);
    calls
        .flat_map(|(second, id)| {
            let call = Main.reply(second, &format!("msg_of_{id}"), &tool_use(id, name, &input));
            [call, Main.failed_result(second + 1, "p1", id, "")]
        })
        .collect()
}

#[test]
fn a_client_gets_the_findings_of_a_session() {
    let home = Home::new();
    let mut lines = vec![Main.prompt(1, "p1")];
    lines.extend(failing_calls(2));
    home.claude().write(MAIN, text_of(&lines));
    let _running = Running::start(&home.path());
    wait_for_messages(&home, "msg_of_toolu_a msg_of_toolu_b msg_of_toolu_c");
    let client = Client::connect(&state_of(&home)).unwrap();

    let session = synced(&client, SESSION).unwrap();

    let [finding] = session.findings.first.try_into().unwrap();
    let expected = Evidence::RepeatedFailure {
        tool: "Bash".to_owned(),
        descriptor: Some("git commit".to_owned()),
        failures: 3,
    };
    assert_eq!((finding.evidence, finding.session), (expected, session.summary.session));
    let calls = &session.threads[0].tool_calls;
    let calls = calls.iter().map(|call| (call.id.as_str(), call.started_at));
    let involved = finding.involved.iter();
    assert!(calls.eq(involved.map(|involved| (involved.id.as_str(), involved.occurred_at))));
}

#[test]
fn a_client_can_stop_it_whatever_the_others_do() {
    let home = Home::new();
    home.claude().write(MAIN, reply(1, "msg_1"));
    let mut running = home.collected();
    let state = state_of(&home);
    let silent = Stream::connect(&state).unwrap();
    let [subscribed, idle] = [(); 2].map(|()| Client::connect(&state).unwrap());
    let changes = subscribed_to_changes(&subscribed);
    idle.report(report_by(Dimension::Day), None).unwrap().wait().unwrap();

    stop_service(&state).unwrap();

    let copy_lock = fs::File::open(home.data().copy().with_added_extension("lock")).unwrap();
    copy_lock.try_lock().unwrap();
    drop((claim(&home.path()), copy_lock));
    assert!(!home.data().database().with_extension("db-wal").exists());
    assert!(running.process.wait().unwrap().success());
    let end = iter::repeat_with(|| changes.next()).find_map(Result::err);
    assert!(matches!(end, Some(ClientError::Disconnected)));
    let asked = idle.report(report_by(Dimension::Day), None);
    assert!(asked.and_then(Pending::wait).is_err());
    let _again = Running::start(&home.path());
    drop(silent);
    assert!(Client::connect(&state).is_ok());
}

#[test]
fn a_client_that_asks_it_to_stop_need_not_stay() {
    let home = Home::new();
    let mut running = Running::start(&home.path());
    let stream = Stream::connect(&state_of(&home)).unwrap();
    Hello::exchange(&stream).unwrap();
    let request = Request::Stop;
    let stop = Frame::new(&ClientMessage {
        id: 1,
        slot: None,
        request,
    })
    .unwrap();

    stop.write(&mut &stream).unwrap();
    drop(stream);

    assert!(running.process.wait().unwrap().success());
}

#[test]
fn it_can_be_reached_again_after_it_was_killed() {
    let home = Home::new();
    let running = Running::start(&home.path());
    let state = state_of(&home);
    let client = Client::connect(&state).unwrap();

    drop(running);
    let _again = Running::start(&home.path());

    let is_subscribed = |client: Client| client.subscribe_to_changes().and_then(|changes| changes.next()).is_ok();
    assert!(!is_subscribed(client));
    assert!(is_subscribed(Client::connect(&state).unwrap()));
}

#[test]
fn no_content_reaches_a_file_or_the_log() {
    for level in ["info", "debug"] {
        let home = Home::new();
        let mut lines = every_record(Main);
        let cut_off: Vec<_> = lines.iter().map(|line| line[..line.len() / 2].to_owned()).collect();
        lines.extend(cut_off);
        lines.push(format!("{CONTENT} is no JSON"));
        lines.push(format!(r#"{{"type":"{MARKER}","message":"{MARKER}"}}"#));
        lines.extend(failing_calls(2990));
        lines.push(Main.reply(3000, "msg_last", &text()));
        home.claude().write(MAIN, text_of(&lines));
        home.claude()
            .write(SUBAGENT, text_of(&every_record(Subagent)).replace("msg_", "msg_sub_"));
        home.claude().write(SUBAGENT_METADATA, &agent_metadata()[..60]);
        let mut requests = every_request_record();
        requests.extend(requests.clone().iter().map(|line| line[..line.len() / 2].to_owned()));
        requests.push(request_answer(
            20,
            19,
            "compact",
            "req_unmatched",
            &usage(1, 2, 0, 0, 0, 0),
        ));
        let log = MAIN.replace(".jsonl", "/subagents/model-calls/calls.jsonl.record");
        home.claude().write(&log, text_of(&requests));
        let agent = Agent::start();
        home.claude().write(&agent.open().path(), agent.open().json());
        let mut command = lustrumd();
        let mut running = Running::spawn(command.env("LUSTRUM_HOME", home.path()).env("LUSTRUM_LOG", level));
        wait_until(&home, "SELECT count(*) FROM message WHERE external_id = 'msg_last'", 1);
        wait_until(&home, "SELECT count(*) FROM message WHERE purpose IS NOT NULL", 5);
        for skipped in [
            "malformed lines were skipped",
            "malformed metadata was skipped",
            "a type that was never seen before",
            "answers to unknown requests were stored without a model",
        ] {
            running.wait_for_log(skipped);
        }

        let client = Client::connect(&state_of(&home)).unwrap();
        next_running(&client.subscribe_to_live().unwrap(), |session| session.title.is_some());
        // Neither the file nor the reader's own message is quoted.
        home.configure(&format!("[[source]]\nname = 'home'\npath = \"C:\\{MARKER}\"\n"));
        running.wait_for_log("the configuration from before stays in use");
        eventually("the status has the problem", || {
            let status = client.status().unwrap().wait().unwrap();
            status.value.configuration.problem.is_some()
        });

        let sent = everything_sent_by(&home);

        for expected in [
            "alder",
            "Bash",
            "unknown_time_zone",
            "unknown_source",
            r#""answer":"reindexing""#,
            r#""answer":"updating_prices""#,
            "subscribed",
            r#""title":"Pears""#,
            r#""branches":["feature/pears"]"#,
            r#""descriptor":"git commit""#,
            r#""id":"toolu_1""#,
            r#""efficiency":{"#,
            r#"}],"sessions":[{"session":{"agent_type":"claude-code","id":"5e550000-0000-4000-8000-000000000001"},"title":"Pears""#,
            r#""answer":{"prices":[{"origin":"bundled""#,
            r#""answer":{"projects":[{"root_path":"#,
            r#""answer":{"filter_options":{"models":["#,
            r#""branches":["feature/pears"],"worktrees":["#,
            r#""answer":{"found_sessions":[{"session":{"agent_type":"claude-code","#,
            r#""evidence":{"repeated-failure":{"tool":"Bash","descriptor":"git commit","#,
            r#""status":{"program_version":"#,
            r#"{"of":"record","name":null,"#,
            r#""kind":"syntax","place":{"line":3,"column":"#,
            r#"{"error":"invalid_json","lines":"#,
            r#""is_synced":true"#,
            r#""triggered_by":""#,
            r#""update":{"sessions":[{"summary":{"#,
            r#""state":"busy""#,
            r#""subagent_started":{"#,
            "unknown_session",
        ] {
            assert!(sent.contains(expected), "{expected}: {sent}");
        }
        assert!(!sent.contains(MARKER), "{sent}");
        running.process.wait().unwrap();
        let log = running.log();
        drop(running);
        for log in [log, logged_by("lustrumd", &home.data())] {
            assert!(!log.contains(MARKER), "{log}");
            // The title, the branch and the project's folder.
            let has_stored_name = ["Pears", "feature/pears", "orchard"]
                .iter()
                .any(|name| log.contains(name));
            assert!(level == "debug" || !has_stored_name, "{log}");
            assert_eq!(log.contains("5e550000"), level == "debug", "{log}");
        }
        let worker_log = logged_by("worker", &home.data());
        assert!(
            worker_log.contains("rebuilt") && !worker_log.contains("5e550000"),
            "{worker_log}"
        );
        assert!(home.data().copy().exists());
        let folders = [
            home.data().path().to_owned(),
            home.data().logs(),
            home.path().join("state"),
        ];
        let files = folders.iter().flat_map(|folder| folder.read_dir().unwrap());
        for file in files.map(|file| file.unwrap().path()).filter(|file| file.is_file()) {
            let bytes = fs::read(&file).unwrap();
            let marker = MARKER.as_bytes();
            assert!(
                !bytes.windows(marker.len()).any(|part| part == marker),
                "{}",
                file.display()
            );
        }
    }
}

/// Runs it in this process, because Windows has no way to ask another process to stop.
#[test]
fn stopping_leaves_the_database_ready_to_carry_on() {
    let home = Home::new();
    for file in 0..40 {
        let lines: Vec<_> = (0..60)
            .map(|second| Main.reply(second, &format!("msg_{file:02}_{second:02}"), &text()))
            .collect();
        let path = MAIN.replace("0001.jsonl", &format!("{file:04}.jsonl"));
        home.claude().write(&path, text_of(&lines));
    }
    let claim = claim(&home.path());
    let config = Config::read(&claim.folders.config_file(), &claim.folders.default_source).unwrap();
    let mut daemon = Daemon::start(claim, WORKER_PROGRAM.into(), Limits::default()).unwrap();
    let inbox = Inbox::default();
    let stopper = inbox.stopper();

    thread::scope(|scope| {
        let collecting = scope.spawn(|| daemon.collect(&config, inbox));
        eventually("something is stored", || {
            find(&home, "SELECT count(*) > 0 FROM message") == Some(true)
        });
        stopper.stop();
        collecting.join().unwrap().unwrap();
    });
    drop(daemon);

    assert!(!home.data().database().with_extension("db-wal").exists());
    let _running = Running::start(&home.path());
    wait_until(&home, "SELECT count(*) FROM message", 40 * 60);
    assert_eq!(find(&home, "SELECT max(reading) FROM source_item"), Some(1));
}

#[cfg(unix)]
#[test]
fn only_its_user_can_open_the_folders_it_creates() {
    use std::os::unix::fs::PermissionsExt;

    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("new");
    let data = home.join("data");
    let mode = |folder: &Path| fs::metadata(folder).unwrap().permissions().mode() & 0o777;

    drop(Running::start(&home));
    for created in [&home, &data, &data.join("logs"), &home.join("state")] {
        assert_eq!(mode(created), 0o700);
    }

    fs::set_permissions(&data, fs::Permissions::from_mode(0o750)).unwrap();
    drop(Running::start(&home));
    assert_eq!(mode(&data), 0o750);
}

#[cfg(unix)]
#[test]
fn it_stops_when_told_to() {
    let home = Home::new();
    let mut running = Running::start(&home.path());

    support::terminate(running.process.id());

    assert!(running.process.wait().unwrap().success());
    assert!(!home.data().database().with_extension("db-wal").exists());
}

#[test]
fn every_start_writes_the_agent_guide_and_goes_on_if_it_cannot() {
    let home = Home::new();
    let file = home.path().join("AGENTS.md");
    fs::write(
        &file,
        "<!-- Lustrum writes this file at every start, so changes to it are lost. -->\nold\n",
    )
    .unwrap();

    drop(Running::start(&home.path()));

    let guide = fs::read_to_string(&file).unwrap();
    assert!(guide.ends_with(lustrum_guide::GUIDE), "{guide}");

    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let running = Running::start(&home.path());
    assert!(
        running.log().contains("the agent guide isn't written there"),
        "{}",
        running.log()
    );
}
