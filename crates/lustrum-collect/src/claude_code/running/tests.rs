use std::process::{Command, Stdio};

use super::*;
use crate::{
    claude_code::{collector_tests::Home, tests::fixtures::*},
    project::tests::link,
};

const MINUTE: Timestamp = 60_000;
const HERE: bool = true;
const ELSEWHERE: bool = false;

/// The `pidDomain` of the machine that `files_of` is on.
const OURS: &str = "win32:orchard";

fn files_of(home: &Home) -> SessionFiles {
    let mut files = SessionFiles::new(&home.source());
    files.machine = machine("win32", None);
    files
}

fn now() -> Timestamp {
    jiff::Timestamp::now().as_millisecond()
}

/// Of this very process, which began just before it.
fn open<'a>(domain: &'a str, status: &'a str) -> OpenSession<'a> {
    OpenSession {
        process: std::process::id(),
        session: SESSION,
        status,
        started_at: now(),
        domain,
    }
}

fn parsed(status: &str) -> SessionFile {
    SessionFile::parse(open("linux:orchard", status).json().as_bytes()).unwrap()
}

/// The ID of a process that has ended.
fn ended_process() -> u32 {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child.wait().unwrap();
    child.id()
}

fn look(files: &mut SessionFiles, is_remote: bool) -> Vec<RunningSession> {
    files.read().unwrap();
    files.running(is_remote, Instant::now())
}

#[test]
fn a_file_says_which_session_is_open_and_how_it_is_doing() {
    for (status, state) in [
        ("busy", Some(LiveState::Busy)),
        ("waiting", Some(LiveState::Waiting)),
        ("shell", Some(LiveState::Background)),
        ("idle", Some(LiveState::Idle)),
        (CONTENT, None),
    ] {
        let file = parsed(status);
        assert_eq!((file.id.as_str(), file.state), (SESSION, state), "{status}");
        assert_eq!(file.domain.as_deref(), Some("linux:orchard"));
        assert!(!format!("{file:?}").contains(MARKER));
    }
}

#[test]
fn only_the_id_of_the_session_is_needed() {
    let least = SessionFile::parse(format!(r#"{{"sessionId":"{SESSION}"}}"#).as_bytes()).unwrap();
    let odd = format!(r#"{{"sessionId":"{SESSION}","status":[1],"startedAt":"soon","pidDomain":7}}"#);

    assert_eq!((least.state, least.started_at, &least.domain), (None, None, &None));
    assert_eq!(SessionFile::parse(odd.as_bytes()), Ok(least));
    assert_eq!(SessionFile::parse(b"{}"), Err(RecordError::MissingValue));
    assert_eq!(SessionFile::parse(b""), Err(RecordError::CutOff));
}

#[test]
fn what_follows_the_json_is_ignored() {
    let json = open("linux:orchard", "busy").json();
    let whole = SessionFile::parse(json.as_bytes()).unwrap();

    for after in ["\n", "}", "\0\0\0", r#"ption":"cli"}"#, &json, &json[..100]] {
        let followed = format!("{json}{after}");
        assert_eq!(SessionFile::parse(followed.as_bytes()).as_ref(), Ok(&whole), "{after}");
    }
    let half = &json[..100];
    for cut_off in [half.to_owned(), format!("{half}\0\0"), format!("{half}{json}")] {
        assert!(SessionFile::parse(cut_off.as_bytes()).is_err(), "{cut_off}");
    }
}

#[test]
fn only_a_file_that_is_named_after_a_process_is_read() {
    assert_eq!(process_of("4711.json"), Some(4711));
    for name in [
        "4711.key",
        "4711.json.tmp",
        ".json",
        "+1.json",
        "peers.json",
        "99999999999.json",
    ] {
        assert_eq!(process_of(name), None, "{name}");
    }
}

#[test]
fn the_id_of_a_session_is_short_and_plain() {
    let parse = |id: &str| {
        let file = OpenSession {
            session: id,
            ..open("", "busy")
        };
        SessionFile::parse(file.json().as_bytes()).map(|file| file.id)
    };
    let longest = "a".repeat(LONGEST_ID);

    assert_eq!(parse(&longest).as_ref(), Ok(&longest));
    for odd in [format!("{longest}a").as_str(), "two words", "../pears", "pärchen"] {
        assert_eq!(parse(odd), Err(RecordError::UnexpectedValue), "{odd}");
    }
}

#[test]
fn an_unknown_state_is_remembered_once_and_only_if_it_looks_like_a_name() {
    let home = Home::new();
    let mut files = files_of(&home);
    for (status, is_new) in [
        ("busy", false),
        ("made-up", true),
        ("made-up", false),
        (CONTENT, false),
        ("other", true),
    ] {
        let before = files.logged_states.len();
        let file = open("", status);
        home.write(&file.path(), file.json());
        look(&mut files, false);
        assert_eq!(files.logged_states.len() > before, is_new, "{status}");
        home.remove(&file.path());
        look(&mut files, false);
    }
    assert!(files.logged_states.iter().eq(["made-up", "other"]));
}

fn started(at: Timestamp) -> Process {
    Process::Running(Some(Start { at, after_own_ms: at }))
}

/// Of one file about this process, which is written again whenever a test wants.
struct Followed {
    files: SessionFiles,
    now: Instant,
}

impl Followed {
    fn of(began_at: Option<Timestamp>, written_at: Timestamp, is_from_here: bool) -> Self {
        let home = Home::new();
        let mut files = files_of(&home);
        let file = open(if is_from_here { "" } else { "plan9:orchard" }, "busy");
        home.write(&file.path(), file.json());
        files.read().unwrap();
        let known = files.files.get_mut(&file.process).unwrap();
        known.file.as_mut().unwrap().started_at = began_at;
        known.stamp.modified_at = written_at;
        known.noticed_at = written_at;
        Self {
            files,
            now: Instant::now(),
        }
    }

    fn known(&self) -> &Known {
        self.files.files.values().next().unwrap()
    }

    /// `None` if nobody asks.
    fn look(&mut self, process: Process) -> Option<Option<SignOfLife>> {
        let is_needed = self.known().needs_look(self.now);
        self.files.settle(false, self.now, |_| process);
        is_needed.then(|| self.known().sign_of_life)
    }

    fn look_after(&mut self, pause: Duration, process: Process) -> Option<Option<SignOfLife>> {
        self.now += pause;
        self.look(process)
    }
}

const RUNNING: Option<SignOfLife> = Some(SignOfLife::Process);

fn written(at: Timestamp) -> Option<SignOfLife> {
    Some(SignOfLife::File {
        written_at: at,
        noticed_at: at,
    })
}

#[test]
fn a_session_runs_for_as_long_as_the_process_that_opened_it() {
    let (began_at, written_at) = (100 * MINUTE, 200 * MINUTE);
    let nobody_knows = Process::Running(None);
    let unsure = written(written_at);
    for (process, is_from_here, expected) in [
        (started(began_at - 1), HERE, RUNNING),
        (started(began_at - 90 * MINUTE), HERE, RUNNING),
        (started(written_at), HERE, RUNNING),
        (started(written_at + 1), HERE, None),
        (nobody_knows, HERE, RUNNING),
        (Process::Gone, HERE, None),
        (Process::Unknown, HERE, unsure),
        (started(began_at - 1), ELSEWHERE, RUNNING),
        (started(began_at - MINUTE - 1), ELSEWHERE, unsure),
        (started(began_at + MINUTE + 1), ELSEWHERE, unsure),
        (nobody_knows, ELSEWHERE, unsure),
        (Process::Gone, ELSEWHERE, unsure),
        (Process::Unknown, ELSEWHERE, unsure),
    ] {
        let mut followed = Followed::of(Some(began_at), written_at, is_from_here);
        assert_eq!(followed.look(process), Some(expected), "{process:?} {is_from_here}");
    }
    // Its times are rounded, and the file is written soon after the process has started.
    for (after, expected) in [(MINUTE, RUNNING), (MINUTE + 1, None)] {
        let mut followed = Followed::of(Some(began_at), began_at, HERE);
        assert_eq!(followed.look(started(began_at + after)), Some(expected));
        let mut followed = Followed::of(None, began_at, HERE);
        assert_eq!(followed.look(started(began_at + after)), Some(expected));
    }
}

#[test]
fn a_look_that_failed_ends_nothing_and_brings_nothing_back() {
    let moment = Duration::from_secs(2);
    let mut followed = Followed::of(Some(1), 1, HERE);
    assert_eq!(followed.look(Process::Unknown), Some(written(1)));
    assert!(followed.files.is_unsettled());
    assert_eq!(
        followed.look_after(moment, started(1)),
        Some(RUNNING),
        "asked again at once"
    );
    assert!(!followed.files.is_unsettled());

    assert_eq!(followed.look_after(moment, Process::Unknown), Some(RUNNING));
    assert_eq!(followed.look_after(moment, Process::Gone), Some(None));
    assert_eq!(followed.look_after(TIME_TO_DOUBT, Process::Unknown), Some(None));
}

#[test]
fn a_process_that_seemed_gone_is_looked_for_again_from_time_to_time() {
    for is_from_here in [HERE, ELSEWHERE] {
        let mut followed = Followed::of(Some(1), 1, is_from_here);
        followed.look(Process::Gone);

        assert_eq!(followed.look_after(TIME_TO_DOUBT / 2, started(1)), None);
        assert_eq!(followed.look_after(TIME_TO_DOUBT / 2, started(1)), Some(RUNNING));
    }
}

#[test]
fn a_process_stays_the_same_when_the_clock_is_changed() {
    let start = |at, after_own_ms| Process::Running(Some(Start { at, after_own_ms }));
    let mut followed = Followed::of(Some(1), 1, HERE);
    assert_eq!(followed.look(start(1, -500)), Some(RUNNING));

    assert_eq!(followed.look(start(90 * MINUTE, -500)), Some(RUNNING));
    assert_eq!(followed.look(start(90 * MINUTE, 7_000)), Some(None), "another process");
}

#[test]
fn a_clock_that_was_set_forward_ends_no_session_on_linux() {
    let hours_later = started(8 * 60 * MINUTE);
    for (system, expected) in [("linux", written(1)), ("win32", None), ("darwin", None)] {
        let mut followed = Followed::of(Some(1), 1, HERE);
        followed.files.machine = machine(system, None);

        assert_eq!(followed.look(hours_later), Some(expected), "{system}");
    }
}

#[test]
fn an_id_that_is_reused_after_its_process_was_seen_ends_the_session_on_linux() {
    let start = |at| Process::Running(Some(Start { at, after_own_ms: at }));
    let mut followed = Followed::of(Some(1), 1, HERE);
    followed.files.machine = machine("linux", None);
    assert_eq!(followed.look(start(1)), Some(RUNNING));

    assert_eq!(followed.look(start(8 * 60 * MINUTE)), Some(None));
}

#[test]
fn a_process_is_the_one_from_before_unless_its_session_began_at_another_time() {
    let home = Home::new();
    let mut files = files_of(&home);
    let mut signs = |file: &OpenSession<'_>, at, after_own_ms| {
        home.write_again(&file.path(), &file.json());
        files.read().unwrap();
        files.settle(false, Instant::now(), |_| {
            Process::Running(Some(Start { at, after_own_ms }))
        });
        let known = files.files.values();
        known.map(|known| known.sign_of_life).collect::<Vec<_>>()
    };
    let first = open(OURS, "busy");
    assert_eq!(signs(&first, first.started_at, -500), [RUNNING]);

    let idle = OpenSession {
        status: "idle",
        ..first
    };
    let by_a_later_clock = first.started_at + 90 * MINUTE;
    assert_eq!(signs(&idle, by_a_later_clock, -500), [RUNNING]);

    let next = OpenSession {
        started_at: first.started_at + 1,
        ..first
    };
    assert_eq!(signs(&next, next.started_at, 7_000), [RUNNING], "another process");
}

#[test]
fn what_is_written_while_someone_looks_is_noticed_by_the_local_clock() {
    let home = Home::new();
    let mut files = files_of(&home);
    let long_ago = |process| {
        let file = OpenSession {
            process,
            ..open("plan9:orchard", "busy")
        };
        home.write(&file.path(), file.json());
        home.touch(&file.path(), 2);
    };
    let hours_since_noticed = |files: &mut SessionFiles| {
        let running = look(files, false).into_iter();
        let times = running.map(|session| match session.sign_of_life {
            SignOfLife::File { written_at, noticed_at } => (now() - written_at, now() - noticed_at),
            SignOfLife::Process => panic!("it is elsewhere"),
        });
        let in_hours = |ms: Timestamp| (ms + 30 * MINUTE) / (60 * MINUTE);
        times
            .map(|(written, noticed)| (in_hours(written), in_hours(noticed)))
            .collect::<Vec<_>>()
    };

    long_ago(1);
    assert_eq!(hours_since_noticed(&mut files), [(2, 2)]);
    long_ago(2);
    assert_eq!(hours_since_noticed(&mut files), [(2, 2), (2, 0)]);
}

#[test]
fn a_look_that_failed_forgets_nothing_and_makes_nothing_new() {
    let home = Home::new();
    let mut files = files_of(&home);
    let file = OpenSession {
        process: 1,
        ..open("plan9:orchard", "idle")
    };
    home.write(&file.path(), file.json());
    home.touch(&file.path(), 30);
    let before = look(&mut files, false);
    assert_eq!(before.len(), 1);

    std::fs::rename(home.path("sessions"), home.path("away")).unwrap();
    home.write("sessions", "not a folder");
    assert_eq!(look(&mut files, false), before);
    assert!(!files.is_up_to_date);

    home.remove("sessions");
    std::fs::rename(home.path("away"), home.path("sessions")).unwrap();
    assert_eq!(look(&mut files, false), before);
    assert!(files.is_up_to_date);
}

#[test]
fn a_session_ends_with_its_file_and_not_when_that_cannot_be_looked_at() {
    let file = OpenSession {
        process: 1,
        ..open("plan9:orchard", "idle")
    };
    for (target, is_open) in [(file.path().as_str(), true), ("missing", false)] {
        let home = Home::new();
        let mut files = files_of(&home);
        home.write(&file.path(), file.json());
        let before = look(&mut files, false);
        assert_eq!(before.len(), 1);

        home.remove(&file.path());
        link(&home.path(target), &home.path(&file.path()));

        let expected = if is_open { before } else { Vec::new() };
        assert_eq!(look(&mut files, false), expected, "a link to {target}");
    }
}

const NAMESPACE: &str = "0f3c9a5e7b1d4c2a8e6f0b9d3a7c1e54:pid:[4026531836]";

fn machine(system: &'static str, pid_namespace: Option<&str>) -> ThisMachine {
    ThisMachine {
        system,
        host: Some("Orchard".to_owned()),
        pid_namespace: pid_namespace.map(str::to_owned),
    }
}

#[test]
fn each_form_of_domain_says_whether_it_names_this_machine() {
    let windows = machine("win32", None);
    let linux = machine("linux", Some(NAMESPACE));
    let unread = machine("linux", None);
    let mac = machine("darwin", None);
    let nameless = ThisMachine {
        host: None,
        ..machine("win32", None)
    };
    let ours = format!("linux:{NAMESPACE}");
    let other_namespace = ours.replace("4026531836", "4026532201");
    let other_id = ours.replace("0f3c", "1f3c");

    for (domain, here, expected) in [
        ("win32:orchard", &windows, Some(true)),
        ("win32:ORCHARD", &windows, Some(true)),
        ("win32:orchard:new", &windows, Some(true)),
        ("win32:hedge", &windows, Some(false)),
        ("win32", &windows, Some(false)),
        ("win32:orchard", &nameless, None),
        ("win32:orchard", &linux, Some(false)),
        ("win32:orchard", &mac, Some(false)),
        (&ours, &linux, Some(true)),
        (&other_namespace, &linux, Some(false)),
        (&other_id, &linux, Some(false)),
        (&ours, &unread, Some(false)),
        (&ours, &windows, Some(false)),
        (&ours, &mac, Some(false)),
        ("linux:orchard", &linux, Some(false)),
        ("darwin", &mac, None),
        ("darwin:orchard", &mac, None),
        ("darwin:hedge:pid:[1]", &mac, None),
        ("darwin", &windows, Some(false)),
        ("darwin", &linux, Some(false)),
        ("plan9:orchard", &windows, Some(false)),
        ("", &windows, Some(false)),
    ] {
        let file = SessionFile {
            domain: Some(domain.to_owned()),
            ..parsed("idle")
        };
        assert_eq!(file.is_from(here), expected, "{domain} {here:?}");
    }
    let unnamed = SessionFile {
        domain: None,
        ..parsed("idle")
    };
    assert_eq!(unnamed.is_from(&windows), None);
}

/// As Claude Code 2.1.358 writes it on Linux, where `procStart` is the start in ticks after the boot, as in
/// `/proc/<pid>/stat`.
fn linux_record() -> String {
    format!(
        r#"{{"pid":4711,"sessionId":"{SESSION}","cwd":"/home/sam/{MARKER}","startedAt":1798243200000,"procStart":"1843276","version":"9.1.4","peerProtocol":1,"peerFeatures":["{CONTENT}","{CONTENT}","{CONTENT}"],"kind":"interactive","entrypoint":"sdk-cli","pidDomain":"linux:{NAMESPACE}","asksForConvertedSkills":null,"messagingSocketPath":"/run/user/1000/{MARKER}/4711.sock","name":"{CONTENT}","nameSource":"derived","nameSince":1798243200500,"status":"idle","updatedAt":1798243201000,"statusUpdatedAt":1798243201000}}"#
    )
}

#[test]
fn a_file_as_claude_code_writes_it_on_linux_is_understood() {
    let file = SessionFile::parse(linux_record().as_bytes()).unwrap();

    assert_eq!((file.id.as_str(), file.state), (SESSION, Some(LiveState::Idle)));
    assert_eq!(file.started_at, Some(1_798_243_200_000));
    assert_eq!(file.is_from(&machine("linux", Some(NAMESPACE))), Some(true));
    assert!(!format!("{file:?}").contains(MARKER));
}

/// As Claude Code 2.1.358 writes it on macOS for a session that waits, where `procStart` is a date and time in words.
fn macos_record() -> String {
    format!(
        r#"{{"pid":4711,"sessionId":"{SESSION}","cwd":"/Users/sam/{MARKER}","startedAt":1798243200000,"procStart":"Sat Dec 26 00:00:00 2026","version":"9.1.4","peerProtocol":1,"peerFeatures":["{CONTENT}","{CONTENT}","{CONTENT}"],"kind":"interactive","entrypoint":"sdk-cli","pidDomain":"darwin","asksForConvertedSkills":true,"messagingSocketPath":"/tmp/{MARKER}/4711.sock","name":"{CONTENT}","nameSource":"derived","nameSince":1798243200500,"status":"waiting","updatedAt":1798243201000,"statusUpdatedAt":1798243201000,"bridgeSessionId":"{MARKER}","promptedAt":1798243201000,"waitingFor":"{CONTENT}"}}"#
    )
}

#[test]
fn a_file_as_claude_code_writes_it_on_macos_is_understood() {
    let file = SessionFile::parse(macos_record().as_bytes()).unwrap();

    assert_eq!((file.id.as_str(), file.state), (SESSION, Some(LiveState::Waiting)));
    assert_eq!(file.started_at, Some(1_798_243_200_000));
    assert_eq!(file.is_from(&machine("darwin", None)), None);
    let debugged = format!("{file:?}");
    assert!(!debugged.contains(MARKER) && !debugged.contains(CONTENT));
}

#[test]
fn a_file_is_from_here_if_it_names_this_machine_or_none_on_a_disk_of_its_own() {
    let home = Home::new();
    let mut files = files_of(&home);
    let process = ended_process();
    let mut signs = |here: ThisMachine, domain: &str, is_remote| {
        files.machine = here;
        let file = OpenSession {
            process,
            ..open(domain, "idle")
        };
        home.write_again(&file.path(), &file.json().replace(r#""pidDomain":"","#, ""));
        let running = look(&mut files, is_remote);
        running.into_iter().map(|session| session.sign_of_life).next()
    };

    let ours = format!("linux:{NAMESPACE}");
    for (system, domain, is_remote, is_known_to_have_ended) in [
        ("win32", "win32:orchard", false, true),
        ("win32", "win32:orchard", true, true),
        ("win32", "win32:hedge", false, false),
        ("win32", "", false, true),
        ("win32", "", true, false),
        ("linux", &ours, false, true),
        ("darwin", "darwin", false, true),
        ("darwin", "darwin", true, false),
    ] {
        let sign = signs(machine(system, Some(NAMESPACE)), domain, is_remote);
        assert_eq!(sign.is_none(), is_known_to_have_ended, "{domain} {is_remote}");
        assert!(!matches!(sign, Some(SignOfLife::Process)), "{domain} {is_remote}");
    }
}

#[test]
fn a_process_can_change_its_session_and_a_session_have_several_processes() {
    let home = Home::new();
    let mut files = files_of(&home);
    assert_eq!(look(&mut files, false), []);

    let file = open(OURS, "busy");
    home.write(&file.path(), file.json());
    let expected = RunningSession {
        id: SESSION.to_owned(),
        state: Some(LiveState::Busy),
        since: Some(file.started_at),
        sign_of_life: SignOfLife::Process,
    };
    assert_eq!(look(&mut files, false), [expected]);

    let elsewhere = OpenSession {
        process: 1,
        ..open("plan9:orchard", "idle")
    };
    home.write(&elsewhere.path(), elsewhere.json());
    let ids = |running: Vec<RunningSession>| running.into_iter().map(|session| session.id).collect::<Vec<_>>();
    assert_eq!(ids(look(&mut files, false)), [SESSION, SESSION]);

    home.remove(&elsewhere.path());
    let next = OpenSession {
        session: "another",
        ..file
    };
    home.write(&next.path(), next.json());
    assert_eq!(ids(look(&mut files, false)), ["another"]);

    home.remove("sessions");
    assert_eq!(look(&mut files, false), []);
}

#[test]
fn a_process_is_only_looked_for_as_long_as_it_can_be_running() {
    let home = Home::new();
    let mut files = files_of(&home);
    let leftover = OpenSession {
        process: ended_process(),
        ..open(OURS, "busy")
    };
    let elsewhere = OpenSession {
        process: 1,
        ..open("plan9:orchard", "busy")
    };
    for file in [open(OURS, "busy"), leftover, elsewhere] {
        home.write(&file.path(), file.json());
    }

    for _ in 0..2 {
        assert_eq!(look(&mut files, false).len(), 2);
        let sought = files.files.iter().filter(|(_, known)| known.needs_look(Instant::now()));
        assert_eq!(sought.map(|(id, _)| *id).collect::<Vec<_>>(), [std::process::id()]);
    }

    let resumed = OpenSession {
        process: leftover.process,
        ..elsewhere
    };
    home.write_again(&resumed.path(), &resumed.json());
    assert_eq!(look(&mut files, false).len(), 3);
}

#[test]
fn a_file_that_is_being_written_says_what_it_said_before() {
    let home = Home::new();
    let mut files = files_of(&home);
    let file = open(OURS, "busy");
    home.write(&file.path(), &file.json()[..100]);
    assert_eq!(look(&mut files, false), []);

    home.write(&file.path(), file.json());
    let whole = look(&mut files, false);
    assert_eq!(whole.len(), 1);
    for cut_off in ["", &file.json()[..100]] {
        home.write(&file.path(), cut_off);
        assert_eq!(look(&mut files, false), whole);
    }
    let idle = OpenSession { status: "idle", ..file };
    home.write(&idle.path(), idle.json());
    assert_eq!(look(&mut files, false)[0].state, Some(LiveState::Idle));
}

#[test]
fn a_session_with_a_long_history_is_understood() {
    let home = Home::new();
    let mut files = files_of(&home);
    let file = open(OURS, "busy");
    let former = format!(
        r#"{{"name":"{CONTENT}","until":{},"sessionId":"{SESSION}"}},"#,
        file.started_at
    );
    let names = r#""formerNames":["#;
    let json = file.json().but(names, &format!("{names}{}", former.repeat(1_000)));
    home.write(&file.path(), json);

    assert_eq!(look(&mut files, false).len(), 1);
}

#[test]
fn what_lies_beside_the_files_is_never_opened() {
    let home = Home::new();
    home.write("sessions/4711.key", CONTENT);
    home.write("sessions/peers.json", CONTENT);
    let mut files = files_of(&home);

    assert!(files.read().unwrap().is_empty());
    assert!(files.files.is_empty());
}

#[test]
fn a_source_that_is_gone_is_not_one_without_open_sessions() {
    let home = Home::new();
    let mut files = files_of(&home);
    assert!(files.read().is_ok());

    home.remove("projects");
    std::fs::remove_dir_all(home.root()).unwrap();

    assert!(files.read().is_err());
}
