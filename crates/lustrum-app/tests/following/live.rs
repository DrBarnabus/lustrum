//! Follows the cards and rows of the page of running sessions to what is behind them, in the transcripts.
//!
//! What counts up by itself has no name for a screen reader, so it can't be read here: the time on a card, that of a row
//! that is open, and that of a turn so far. The page's own tests cover them. They also cover what these sessions don't
//! come to: "and N more" threads, and the groups "in the background" and "not known".

use std::{
    fmt::Debug,
    fs, thread,
    time::{Duration, Instant},
};

use gpui_kit::{TestAppContext, test::ElementSnapshot};
use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use lustrum_model::ProjectKey;

use crate::{
    app::{App, Hand, has_part, name},
    service::{PATIENCE, Service, ZONE},
};
use fixtures::{But, Main, OpenSession, Subagent, Writer};

#[expect(dead_code, reason = "only some of the records are needed here")]
#[path = "../../../lustrum-collect/src/claude_code/tests/fixtures.rs"]
mod fixtures;

/// How long before now the sessions began.
const AGE: SignedDuration = SignedDuration::from_secs(900);

struct Session {
    id: &'static str,
    title: &'static str,
    project: &'static str,
    status: &'static str,
    /// As the card says it.
    state: &'static str,
    context: &'static str,
    cost: &'static str,
}

const fn session(
    id: &'static str,
    title: &'static str,
    project: &'static str,
    status: &'static str,
    state: &'static str,
    context: &'static str,
    cost: &'static str,
) -> Session {
    Session {
        id,
        title,
        project,
        status,
        state,
        context,
        cost,
    }
}

/// What the numbers of the page are read from.
const NUMBERS: [&str; 4] = ["filter-summary", "board", "at-work", "activity"];

const WAITING: usize = 0;
const BUSY: usize = 1;

/// In the order of their cards.
const SESSIONS: [Session; 5] = [
    session(
        "5e550000-0000-4000-8000-0000000000a1",
        "Pick the pears",
        "orchard",
        "waiting",
        "Waits for you",
        "30",
        "$0.03",
    ),
    session(
        "5e550000-0000-4000-8000-0000000000a2",
        "Prune the orchard",
        "orchard",
        "busy",
        "Busy",
        "50",
        "$0.55",
    ),
    session(
        "5e550000-0000-4000-8000-0000000000a3",
        "Graft the plums",
        "plum",
        "idle",
        "Idle",
        "10",
        "$0.01",
    ),
    session(
        "5e550000-0000-4000-8000-0000000000a4",
        "Dry the plums",
        "plum",
        "idle",
        "Idle",
        "20",
        "$0.02",
    ),
    session(
        "5e550000-0000-4000-8000-0000000000a5",
        "Sweep the shed",
        "orchard",
        "idle",
        "Idle",
        "40",
        "$0.04",
    ),
];

/// The second of the fixtures at which each of the idle sessions began, and the thousands of tokens that it read.
const IDLE: [(u32, u64); 3] = [(200, 10), (210, 20), (220, 40)];

/// A row of the activity of the busy session.
struct Row {
    /// What it is called, before the time.
    what: &'static str,
    second: u32,
    /// The time that the timeline gives for what it selects.
    began: u32,
    /// Further parts of what is selected.
    selected: &'static [&'static str],
}

const fn row(what: &'static str, second: u32, selected: &'static [&'static str]) -> Row {
    Row {
        what,
        second,
        began: second,
        selected,
    }
}

const MAIN_BASH: &[&str] = &["Bash, cargo build", "Thread: Main thread"];
const OF_SUBAGENT: &str = "Thread: general-purpose";

const ROWS: [Row; 13] = [
    row("Turn, started by you", 100, &["Message", "Thread: Main thread"]),
    row("Bash cargo build, 5.00s", 105, MAIN_BASH),
    row(
        "Read /srv/orchard/pears.rs, Failed, 1.00s",
        120,
        &["Read, /srv/orchard/pears.rs", "Outcome: Failed"],
    ),
    row(
        "Compaction 160K to 9K, 42.0s",
        130,
        &["Compaction", "Context before: 160K", "After: 9K"],
    ),
    row("Agent general-purpose, 15.0s", 140, &["Agent, general-purpose"]),
    row("Subagent started general-purpose", 141, &["general-purpose"]),
    row(
        "Read /srv/orchard/pears.rs, in general-purpose, 1.00s",
        143,
        &["Read, /srv/orchard/pears.rs", OF_SUBAGENT],
    ),
    Row {
        what: "Subagent ended general-purpose, 9.00s",
        second: 150,
        began: 141,
        selected: &["general-purpose", "Active: 9.00s"],
    },
    row("Agent general-purpose, 2.00s", 160, &["Agent, general-purpose"]),
    row("Subagent started general-purpose", 161, &["general-purpose"]),
    row(
        "Bash cargo build, in general-purpose, 2.00s",
        163,
        &["Bash, cargo build", OF_SUBAGENT],
    ),
    row(
        "Bash cargo build, in general-purpose",
        170,
        &["Bash, cargo build", OF_SUBAGENT, "Outcome: Not finished"],
    ),
    row("Bash cargo build", 180, MAIN_BASH),
];

/// What the busy session does while the page is open.
const ENDED_CALL: Row = row("Bash cargo build, 2m 0s", 180, MAIN_BASH);
const ARRIVING: Row = row(
    "Read /srv/orchard/pears.rs, 3.00s",
    310,
    &["Read, /srv/orchard/pears.rs", "Thread: Main thread"],
);

pub async fn follow(hand: Hand, cx: &mut TestAppContext) {
    let mut live = Live::begin(hand, cx).await;
    live.board();
    live.filtered();
    live.at_work();
    live.activity();
    live.arrival();
    live.through_the_overview();
    live.end();
    live.only_one_left();
}

struct Live {
    service: Service,
    app: App,
    start: Timestamp,
    processes: Vec<u32>,
    passed: Instant,
}

/// The ID that Claude Code gives the machine that it runs on.
fn domain() -> String {
    if cfg!(windows) {
        format!("win32:{}", std::env::var("COMPUTERNAME").unwrap())
    } else if cfg!(target_os = "macos") {
        "darwin".to_owned()
    } else {
        let machine = fs::read_to_string("/etc/machine-id").unwrap();
        let namespace = fs::read_link("/proc/self/ns/pid").unwrap();
        format!("linux:{}:{}", machine.trim(), namespace.display())
    }
}

fn folder(project: &str) -> String {
    let path = if cfg!(windows) {
        format!(r"C:\lustrum-made-up\{project}")
    } else {
        format!("/lustrum-made-up/{project}")
    };
    serde_json::to_string(&path).unwrap()
}

/// What was read, and nothing else.
fn read(thousands: u64) -> String {
    fixtures::usage(thousands * 1000, 0, 0, 0, 0, 0)
}

fn shell(id: &str) -> String {
    fixtures::tool_use(id, "Bash", r#"{"command":"cargo build","description":"made up"}"#)
}

fn file_read(id: &str) -> String {
    fixtures::tool_use(id, "Read", r#"{"file_path":"/srv/orchard/pears.rs"}"#)
}

fn spawn(id: &str) -> String {
    fixtures::tool_use(
        id,
        "Agent",
        r#"{"description":"made up","subagent_type":"general-purpose"}"#,
    )
}

impl Live {
    async fn begin(hand: Hand, cx: &mut TestAppContext) -> Self {
        let mut service = Service::start();
        let now = Timestamp::now();
        let start = Timestamp::from_second((now - AGE).as_second()).unwrap();
        let processes: Vec<_> = SESSIONS.iter().map(|_| service.start_process()).collect();
        let mut live = Self {
            app: App::open(service.surroundings(), hand, cx).await,
            service,
            start,
            processes,
            passed: Instant::now(),
        };
        live.app.make_room();
        live.write_sessions();
        live.service.wait_for(&SESSIONS.map(|session| session.title));
        for (at, session) in SESSIONS.iter().enumerate() {
            live.open_session_file(at, session.status);
        }
        live.app.go_to("Live");
        live
    }

    /// Writes what Claude Code keeps for as long as the session is open.
    fn open_session_file(&self, at: usize, status: &str) {
        let file = OpenSession {
            process: self.processes[at],
            session: SESSIONS[at].id,
            status,
            started_at: self.start.as_millisecond(),
            domain: &domain().replace('\\', "\\\\"),
        };
        fs::write(self.service.source().join(file.path()), file.json()).unwrap();
    }

    /// The session's process stops, and its file goes.
    fn close(&mut self, at: usize) {
        let process = self.processes[at];
        self.service.stop_process(process);
        fs::remove_file(self.service.source().join(format!("sessions/{process}.json"))).unwrap();
    }

    fn clock(&self, second: u32) -> String {
        let at = self.start + SignedDuration::from_secs(second.into());
        at.to_zoned_datetime(TimeZone::get(ZONE).unwrap())
            .strftime("%H:%M:%S")
            .to_string()
    }

    /// The record as this session would have written it, that many seconds after the sessions began.
    fn record(&self, record: &str, second: u32, session: &Session) -> String {
        let at = self.start + SignedDuration::from_secs(second.into());
        record
            .replace(&fixtures::at(second), &format!("{at:.3}"))
            .replace(fixtures::SESSION, session.id)
            .replace(r#""C:\\dev\\orchard""#, &folder(session.project))
    }

    /// Adds records to a transcript of a session, each with its second.
    fn write(&self, session: &Session, agent: Option<&str>, records: &[(u32, String)]) {
        let project = session.project;
        let path = match agent {
            None => format!("projects/{project}/{}.jsonl", session.id),
            Some(agent) => format!("projects/{project}/{}/subagents/agent-{agent}.jsonl", session.id),
        };
        let lines: Vec<_> = records
            .iter()
            .map(|(second, record)| {
                let record = self.record(record, *second, session);
                agent.map_or_else(|| record.clone(), |agent| record.replace(fixtures::AGENT, agent))
            })
            .collect();
        self.service.write(&path, &lines);
    }

    fn write_sessions(&self) {
        let title = |session: &Session| (0, fixtures::title(session.title));
        let reply = |writer: Writer, second, message: &str, block: &str, thousands| {
            (second, writer.reply_with(second, message, block, &read(thousands)))
        };
        let result = |writer: Writer, second, call: &str| (second, writer.shell_result(second, "p1", call));

        let waiting = &SESSIONS[WAITING];
        let question = fixtures::tool_use("toolu_w1", "AskUserQuestion", r#"{"questions":[]}"#);
        self.write(
            waiting,
            None,
            &[
                title(waiting),
                (0, Main.prompt(0, "p1")),
                reply(Main, 5, "msg_w1", &question, 30),
            ],
        );

        let busy = &SESSIONS[BUSY];
        let (done, running) = (fixtures::OTHER_AGENT, fixtures::AGENT);
        for (agent, call) in [(done, "toolu_done"), (running, "toolu_run")] {
            let metadata = fixtures::agent_metadata().but("toolu_spawn", call);
            let metadata = if agent == running {
                metadata.but(r#","finished":true"#, "")
            } else {
                metadata
            };
            let path = format!(
                "projects/{}/{}/subagents/agent-{agent}.meta.json",
                busy.project, busy.id
            );
            self.service.write(&path, &[metadata]);
        }
        self.write(
            busy,
            Some(done),
            &[
                (141, Subagent.user(141, "p1", "")),
                reply(Subagent, 143, "msg_o1", &file_read("toolu_o1"), 100),
                result(Subagent, 144, "toolu_o1"),
                reply(Subagent, 150, "msg_o2", &fixtures::text(), 100),
            ],
        );
        self.write(
            busy,
            Some(running),
            &[
                (161, Subagent.user(161, "p1", "")),
                reply(Subagent, 163, "msg_s1", &shell("toolu_s1"), 100),
                result(Subagent, 165, "toolu_s1"),
                reply(Subagent, 170, "msg_s2", &shell("toolu_s2"), 100),
            ],
        );
        let completed = fixtures::async_agent(done).but("async_launched", "completed");
        self.write(
            busy,
            None,
            &[
                title(busy),
                (100, Main.prompt(100, "p1")),
                reply(Main, 105, "msg_b1", &shell("toolu_b1"), 10),
                result(Main, 110, "toolu_b1"),
                reply(Main, 120, "msg_b2", &file_read("toolu_b2"), 20),
                (121, Main.failed_result(121, "p1", "toolu_b2", "")),
                (130, Main.compaction(130)),
                reply(Main, 140, "msg_b3", &spawn("toolu_done"), 30),
                (155, Main.spawn_result(155, "p1", "toolu_done", &completed)),
                reply(Main, 160, "msg_b4", &spawn("toolu_run"), 40),
                (
                    162,
                    Main.spawn_result(162, "p1", "toolu_run", &fixtures::async_agent(running)),
                ),
                reply(Main, 180, "msg_b5", &shell("toolu_b5"), 50),
            ],
        );

        for (session, (second, thousands)) in SESSIONS.iter().skip(2).zip(IDLE) {
            self.write(
                session,
                None,
                &[
                    title(session),
                    (second, Main.prompt(second, "p1")),
                    reply(Main, second + 1, session.id, &fixtures::text(), thousands),
                ],
            );
        }
    }

    /// Gives the app what the service has told it, and the time that has gone by.
    fn pass(&mut self) {
        self.service.pass_on();
        self.app.pass(self.passed.elapsed());
        self.passed = Instant::now();
    }

    /// Waits for as long as the service may need until what `reads` says is as expected.
    #[track_caller]
    fn wait<T: Debug>(
        &mut self,
        expected: impl Debug,
        mut reads: impl FnMut(&mut App) -> T,
        is_expected: impl Fn(&T) -> bool,
    ) {
        let until = Instant::now() + PATIENCE;
        loop {
            self.pass();
            let found = reads(&mut self.app);
            if is_expected(&found) {
                return;
            }
            assert!(
                Instant::now() < until,
                "{}: expected {expected:#?}, only {found:#?}",
                self.app.step
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn groups(app: &mut App) -> Vec<String> {
        let mut groups: Vec<_> = app.elements_in("board");
        groups.retain(|element| {
            let name = name(element);
            ["waits for you", "busy", "idle", "ended"]
                .iter()
                .any(|end| name.ends_with(end))
        });
        groups.sort_by(|one, other| one.bounds().top().partial_cmp(&other.bounds().top()).unwrap());
        groups.iter().map(name).collect()
    }

    /// The names of the cards, row by row and each from the left.
    fn cards(&mut self) -> Vec<String> {
        let mut cards = self.app.elements_in("board");
        cards.retain(|element| {
            let name = name(element);
            SESSIONS.iter().any(|session| name.starts_with(session.title))
        });
        cards.sort_by(|one, other| {
            let place = |element: &ElementSnapshot| (element.bounds().top(), element.bounds().left());
            place(one).partial_cmp(&place(other)).unwrap()
        });
        cards.iter().map(name).collect()
    }

    fn card_name(session: &Session) -> String {
        format!("{}. {}. {}", session.title, session.state, session.project)
    }

    /// The session's page, with the numbers that its card had.
    #[track_caller]
    fn check_session(&mut self, session: &Session) {
        assert_eq!(self.app.says("title"), session.title, "{}", self.app.step);
        let context = self.app.labelled("Context size: ");
        assert!(
            has_part(&context, &format!("Context size: {}K", session.context)),
            "{context}"
        );
        let cost = self.app.labelled("Cost, API-equivalent: ");
        assert!(
            has_part(&cost, &format!("Cost, API-equivalent: {}", session.cost)),
            "{cost}"
        );
    }

    fn board(&mut self) {
        self.app.step = "Live, the board".to_owned();
        let groups = ["1 waits for you", "1 busy", "3 idle"];
        self.wait(
            (groups, "5 running"),
            |app| {
                (
                    Self::groups(app),
                    app.says_if_there("filter-summary").unwrap_or_default(),
                )
            },
            |(shown, summary)| shown == &groups && summary == "5 running",
        );
        let in_order: Vec<_> = SESSIONS.iter().map(Self::card_name).collect();
        assert_eq!(self.cards(), in_order, "the cards, from the top left");
        for session in &SESSIONS {
            self.app.step = format!("Live, the card of {}", session.title);
            let title = session.title;
            let context = format!("Context: {},000 tokens", session.context);
            let cost = format!("Cost so far: {}", session.cost);
            let expected = Self::card_name(session);
            self.wait(
                (&expected, &context, &cost),
                |app| {
                    let card = app.named("board", title);
                    (name(&card), card.description().unwrap_or_default().to_owned())
                },
                |(card, told)| {
                    let parts = ["Model: claude-alder-9", &context, &cost];
                    *card == expected && parts.iter().all(|part| has_part(told, part))
                },
            );
            self.app.follow("board", title, "right");
            assert_eq!(self.app.says("chosen-session"), title, "{}", self.app.step);
            self.app.follow("chosen", "Open session", "right");
            self.check_session(session);
            self.app.leave_session();
            assert_eq!(self.app.page(), "Live");
        }
        self.app.step = "Live, what the busy card says".to_owned();
        let busy = self.app.named("board", SESSIONS[BUSY].title);
        let told = busy.description().unwrap_or_default().to_owned();
        for part in ["Current call: cargo build", "Subagents: 1 subagent at work"] {
            assert!(has_part(&told, part), "{part} isn't in {told}");
        }
    }

    fn filtered(&mut self) {
        self.app.step = "Live, filtered by project".to_owned();
        let projects = self.service.projects();
        let plum = projects.iter().find(|project| project.display_name == "plum").unwrap();
        let key = ProjectKey {
            root_path: plum.root_path.clone(),
            host: plum.host.clone(),
        };
        self.app.change_filter(|chosen| chosen.projects = vec![Some(key)]);
        self.wait(
            ("2 of 5 running", "2 idle"),
            |app| {
                (
                    app.says_if_there("filter-summary").unwrap_or_default(),
                    Self::groups(app),
                )
            },
            |(summary, groups)| summary == "2 of 5 running" && groups == &["2 idle"],
        );
        for session in &SESSIONS[2..4] {
            assert_eq!(name(&self.app.named("board", session.title)), Self::card_name(session));
        }
        assert_eq!(self.app.says("chosen-session"), SESSIONS[2].title, "{}", self.app.step);
        self.app.change_filter(|chosen| chosen.projects.clear());
        self.wait(
            "5 running",
            |app| app.says_if_there("filter-summary").unwrap_or_default(),
            |summary| summary == "5 running",
        );
    }

    fn at_work(&mut self) {
        self.app.step = "Live, at work now".to_owned();
        self.app.follow("board", SESSIONS[WAITING].title, "right");
        let asking = ["Main thread, AskUserQuestion"];
        self.wait(asking, Self::threads, |threads| threads == &asking);
        assert!(self.times().is_empty(), "a call has a time while the session waits");

        self.app.follow("board", SESSIONS[BUSY].title, "right");
        let building = ["Main thread, Bash cargo build", "general-purpose, Bash cargo build"];
        self.wait(building, Self::threads, |threads| threads == &building);
        let before = Timestamp::now();
        self.pass();
        let times = self.times();
        let after = Timestamp::now();
        assert_eq!(times.len(), 2);
        for (time, second) in times.iter().zip([180, 170]) {
            let began = self.start + SignedDuration::from_secs(second);
            // The page last looked at the clock up to a second ago.
            let at_least = before.duration_since(began).as_secs() - 1;
            let at_most = after.duration_since(began).as_secs();
            let (minutes, seconds) = time.split_once("m ").unwrap();
            let told: i64 =
                minutes.parse::<i64>().unwrap() * 60 + seconds.trim_end_matches('s').parse::<i64>().unwrap();
            assert!(
                (at_least..=at_most).contains(&told),
                "{}: {time}, not {at_least}s to {at_most}s",
                self.app.step
            );
        }
    }

    fn threads(app: &mut App) -> Vec<String> {
        app.names_in("at-work", |name| name.contains(", "))
    }

    #[track_caller]
    fn times(&mut self) -> Vec<String> {
        self.app
            .names_in("at-work", |name| name.ends_with('s') && !name.contains(", "))
    }

    fn row_name(&self, row: &Row) -> String {
        format!("{}, {}", row.what, self.clock(row.second))
    }

    /// The names of the rows, from the top.
    fn rows(app: &mut App) -> Vec<String> {
        app.names_in("activity", |name| {
            !name.is_empty() && !name.starts_with("Go to the end")
        })
    }

    #[track_caller]
    fn wait_for_rows(&mut self, rows: &[&Row]) {
        let expected: Vec<_> = rows.iter().map(|row| self.row_name(row)).collect();
        self.wait(expected.clone(), Self::rows, |shown| *shown == expected);
    }

    /// Chooses a row, which leads to the session.
    #[track_caller]
    fn open_row(&mut self, at: usize, name: &str) {
        match self.app.hand {
            Hand::Mouse => {
                let row = self.app.named("activity", name);
                self.app.click_at(row.bounds().center());
            }
            Hand::Keyboard => {
                self.app.tab_into("activity");
                self.app.press("home");
                for _ in 0..at {
                    self.app.press("down");
                }
                self.app.enter();
            }
        }
    }

    #[track_caller]
    fn check_selected(&mut self, row: &Row) {
        assert_eq!(self.app.says("title"), SESSIONS[BUSY].title, "{}", self.app.step);
        let selected = self.app.says("selected");
        let time = self.clock(row.began);
        assert!(
            selected.contains(&time),
            "{}: {time} isn't in {selected}",
            self.app.step
        );
        for part in row.selected {
            assert!(
                has_part(&selected, part),
                "{}: {part} isn't in {selected}",
                self.app.step
            );
        }
    }

    /// Follows a row, and finds the way back to it.
    #[track_caller]
    fn follow_row(&mut self, at: usize, row: &Row) {
        let name = self.row_name(row);
        self.app.step = format!("Live, the row {name}");
        let before = self.app.named("activity", &name).bounds();
        self.open_row(at, &name);
        self.check_selected(row);
        match self.app.hand {
            Hand::Mouse => {
                self.app.leave_session();
                assert_eq!(self.app.page(), "Live");
                assert_eq!(self.app.named("activity", &name).bounds(), before, "{}", self.app.step);
            }
            Hand::Keyboard => {
                self.app.leave_session();
                assert_eq!(self.app.page(), "Live", "{}", self.app.step);
                self.app.enter();
                self.check_selected(row);
                self.app.press_with_main_modifier("2");
                assert_eq!(self.app.page(), "Live", "{}", self.app.step);
                self.app.enter();
                self.check_selected(row);
                self.app.leave_session();
            }
        }
        assert_eq!(self.app.says("chosen-session"), SESSIONS[BUSY].title);
    }

    fn activity(&mut self) {
        self.app.step = "Live, the activity".to_owned();
        let rows: Vec<_> = ROWS.iter().collect();
        self.wait_for_rows(&rows);
        self.app.assert_numbers_are_read(&NUMBERS);
        for (at, row) in ROWS.iter().enumerate() {
            self.follow_row(at, row);
        }
    }

    /// The call that was open ends, and another one follows.
    fn arrival(&mut self) {
        self.app.step = "Live, a row that arrives".to_owned();
        let busy = &SESSIONS[BUSY];
        // With the first row in view and not the last, so that the page counts what arrives.
        self.app.make_window_low();
        self.app.tab_into("activity");
        self.app.press("home");
        self.write(
            busy,
            None,
            &[
                (300, Main.shell_result(300, "p1", "toolu_b5")),
                (310, Main.reply_with(310, "msg_b6", &file_read("toolu_b6"), &read(60))),
                (313, Main.shell_result(313, "p1", "toolu_b6")),
            ],
        );
        let new = "Go to the end, 1 new";
        self.wait(
            new,
            |app| app.says_if_there("to-the-end").unwrap_or_default(),
            |button| button == new,
        );
        self.app.activate("to-the-end");
        assert_eq!(self.app.says_if_there("to-the-end"), None, "{}", self.app.step);
        self.app.make_room();
        let rows = Self::rows_after_arrival();
        self.wait_for_rows(&rows);
        self.follow_row(rows.len() - 1, &ARRIVING);
        self.follow_row(rows.len() - 2, &ENDED_CALL);

        let title = busy.title;
        let parts = ["Context: 60,000 tokens", "Cost so far: $0.61"];
        self.wait(
            parts,
            |app| app.named("board", title).description().unwrap_or_default().to_owned(),
            |told| parts.iter().all(|part| has_part(told, part)),
        );
        let card = self.app.named("board", title);
        let told = card.description().unwrap_or_default();
        assert!(!told.contains("Current call"), "{}: {told}", self.app.step);
        let between = ["Main thread, Between calls", "general-purpose, Bash cargo build"];
        assert_eq!(Self::threads(&mut self.app), between, "{}", self.app.step);
    }

    fn rows_after_arrival() -> Vec<&'static Row> {
        let mut rows: Vec<_> = ROWS.iter().collect();
        rows[ROWS.len() - 1] = &ENDED_CALL;
        rows.push(&ARRIVING);
        rows
    }

    /// The line names those that wait for a person, so they all come to do that.
    fn through_the_overview(&mut self) {
        self.app.go_to("Overview");
        self.app.step = "Overview, the running sessions".to_owned();
        self.wait_for_line("Running now: 5 running, 1 waits for you, 1 busy with 1 subagent, 3 idle");
        for at in 0..SESSIONS.len() {
            self.open_session_file(at, "waiting");
        }
        self.wait_for_line("Running now: 5 running, 5 wait for you");
        let named = ["Pick the pears", "Prune the orchard", "Graft the plums"];
        let buttons = ["and 2 more", "Show all"];
        self.wait(
            (named, buttons),
            |app| app.names_in("running", |name| !name.is_empty()),
            |names| {
                named
                    .iter()
                    .chain(&buttons)
                    .all(|wanted| names.iter().any(|name| name == wanted))
            },
        );
        for session in &SESSIONS[..3] {
            self.app.step = format!("Overview, the running session {}", session.title);
            self.follow_line(session);
        }
        for button in buttons {
            self.app.step = format!("Overview, {button}");
            self.app.follow("running", button, "right");
            assert_eq!(self.app.page(), "Live");
            assert_eq!(self.app.says("filter-summary"), "5 running");
            self.app.go_to("Overview");
        }
        self.app.go_to("Live");
    }

    #[track_caller]
    fn wait_for_line(&mut self, line: &str) {
        self.wait(
            line,
            |app| app.says_if_there("running").unwrap_or_default(),
            |said| said == line,
        );
    }

    #[track_caller]
    fn follow_line(&mut self, session: &Session) {
        self.app.follow("running", session.title, "right");
        assert_eq!(self.app.says("title"), session.title, "{}", self.app.step);
        self.app.leave_session();
        assert_eq!(self.app.page(), "Overview", "{}", self.app.step);
    }

    fn end(&mut self) {
        self.app.step = "Live, a session that ends".to_owned();
        let busy = &SESSIONS[BUSY];
        self.app.follow("board", busy.title, "right");
        let minute = || {
            let now = Timestamp::now().to_zoned_datetime(TimeZone::get(ZONE).unwrap());
            format!("{}. Ended {}. {}", busy.title, now.strftime("%H:%M"), busy.project)
        };
        let before = minute();
        self.close(BUSY);
        self.wait("1 ended", Self::groups, |groups| groups.contains(&"1 ended".to_owned()));
        let card = name(&self.app.named("board", busy.title));
        assert!(card == before || card == minute(), "{card}");

        let ended = card.split(". ").nth(1).unwrap().to_owned();
        assert_eq!(self.app.says(&ended), ended, "{}", self.app.step);
        assert_eq!(self.app.says("chosen-session"), busy.title, "{}", self.app.step);
        assert_eq!(self.app.says("filter-summary"), "4 running", "{}", self.app.step);
        assert_eq!(self.app.says_if_there("at-work"), None, "{}", self.app.step);
        let rows = Self::rows_after_arrival();
        self.wait_for_rows(&rows);
        self.app
            .assert_numbers_are_read(&["filter-summary", "board", "activity", &ended]);
        self.follow_row(rows.len() - 1, &ARRIVING);
    }

    /// With only one session left, the line is about it alone.
    fn only_one_left(&mut self) {
        for at in [2, 3, 4] {
            self.close(at);
        }
        self.app.go_to("Overview");
        self.app.step = "Overview, the only running session".to_owned();
        let session = &SESSIONS[WAITING];
        self.wait_for_line("Running now: 1 running: Pick the pears, Waits for you");
        self.follow_line(session);
    }
}
