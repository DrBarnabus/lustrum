//! Every number of the page of efficiency, followed to the message, call or compaction behind it.

use gpui_kit::TestAppContext;
use lustrum_format::counted;
use lustrum_model::{Outcome, ToolKind};

use crate::{
    analytics::Analytics,
    app::{App, CallInTimeline, Hand, has_part, name},
    records::{self, Call, Made, Msg, SECOND, Shrunk, UNPRICED, at, call, said},
};

/// Not UTC, so that a day of the page and one of the records differ.
const ZONE: &str = "Europe/Berlin";
const READ: &str = "/home/sam/orchard/src/pear.rs";
const LARGE: &str = "/home/sam/orchard/big.log";
const ALSO_LARGE: &str = "/home/sam/orchard/small.log";

const NOTE: &str = "* 1 without a price. Each finding is shown whole, with what is outside these dates or this filter.";

/// What the numbers of the page are read from.
const NUMBERS: [&str; 9] = [
    NOTE,
    "Cache hit rate",
    "Compactions, by context size",
    "Tool calls that failed",
    "cache-hit-rate",
    "failure-rate",
    "compactions-over-time",
    "rules",
    "findings-of-rule",
];

fn made() -> Vec<Made> {
    let read = |file, bytes| call("Read", ToolKind::FileRead, file, 1, bytes);
    let cargo = || {
        call("Bash", ToolKind::Shell, "cargo", 60, 200)
            .outcome(Outcome::Failed)
            .exact()
    };
    let make = |seconds| call("Bash", ToolKind::Shell, "make", seconds, 300).exact();
    let web = |outcome| call("WebFetch", ToolKind::Web, "example.org", 1, 400).outcome(outcome);
    let reviewer = |seconds| call("Agent", ToolKind::Subagent, "reviewer", seconds, 5_000);
    let unfinished = Call {
        ended: None,
        ..web(Outcome::Succeeded)
    };
    let shrunk = |time, subagent, before| Shrunk {
        at: at(time),
        subagent,
        before,
    };
    vec![
        Made::new(
            "cold",
            vec![
                said("2026-12-22T10:00Z").tokens(1_000, 0).calling(call(
                    "Read",
                    ToolKind::FileRead,
                    "/home/sam/orchard/src/cold.rs",
                    30,
                    100,
                )),
                said("2026-12-22T10:01Z").tokens(200_000, 0).writing(100_000),
                said("2026-12-22T10:08Z").tokens(300_000, 0),
            ],
        ),
        Made::new(
            "stuck",
            vec![
                said("2026-12-22T11:00Z").calling(cargo()),
                said("2026-12-22T11:02Z").calling(cargo()),
                said("2026-12-22T11:04Z").calling(cargo()),
                said("2026-12-22T11:06Z").calling(read("/home/sam/orchard/src/a.rs", 100)),
                said("2026-12-22T11:08Z").calling(read("/home/sam/orchard/src/b.rs", 100)),
            ],
        ),
        Made {
            compactions: vec![shrunk("2026-12-22T12:02Z", None, 60_000)],
            ..Made::new("once", vec![said("2026-12-22T12:00Z"), said("2026-12-22T12:01Z")])
        },
        Made::new(
            "frost",
            vec![
                said("2026-12-23T10:30Z")
                    .model(UNPRICED)
                    .tokens(1_000, 0)
                    .calling(read("/home/sam/orchard/src/frost.rs", 100)),
                said("2026-12-23T10:31Z").model(UNPRICED).tokens(200_000, 0),
            ],
        ),
        Made::new(
            "bulky",
            vec![
                said("2026-12-23T13:00Z").calling(read(LARGE, 150_000)),
                said("2026-12-23T13:01Z").calling(reviewer(70)),
                said("2026-12-23T13:01:20Z")
                    .by("reviewer")
                    .calling(read(ALSO_LARGE, 120_000)),
            ],
        ),
        Made::new(
            "again",
            vec![
                said("2026-12-23T14:00Z").calling(read(READ, 1_000)),
                said("2026-12-23T14:01Z").calling(read(READ, 1_000)),
                said("2026-12-23T14:02Z").calling(read(READ, 1_000)),
                said("2026-12-23T14:03Z").calling(read(READ, 1_000)),
            ],
        ),
        Made::new(
            "web",
            vec![
                said("2026-12-22T22:59:55Z").calling(web(Outcome::Failed)),
                said("2026-12-23T15:01Z").calling(web(Outcome::Succeeded)),
                said("2026-12-23T15:02Z").calling(web(Outcome::Succeeded).denied()),
                said("2026-12-23T15:03Z").calling(unfinished),
            ],
        ),
        Made::new(
            "slow",
            vec![
                said("2026-12-29T09:00Z").calling(make(150)),
                said("2026-12-29T09:05Z").calling(make(180)),
            ],
        ),
        Made {
            compactions: vec![
                shrunk("2026-12-29T07:02Z", None, 150_000),
                shrunk("2026-12-29T07:07Z", Some("reviewer"), 90_000),
                shrunk("2026-12-29T07:12Z", None, 180_000),
            ],
            ..Made::new(
                "full",
                vec![
                    said("2026-12-29T07:00Z").calling(reviewer(500)),
                    said("2026-12-29T07:05Z").by("reviewer"),
                    said("2026-12-29T07:10Z"),
                ],
            )
        },
    ]
}

/// A day of the trends, worked out by hand.
struct Day {
    name: &'static str,
    hit_rate: &'static str,
    failures: &'static str,
    /// The sessions of the day.
    sessions: &'static [&'static str],
    /// The one with the lowest cache hit rate, unless several are equal.
    lowest: Option<&'static str>,
    /// The one that the walk goes on to, and a call of it on that day.
    followed: (&'static str, &'static str),
    /// The tool that failed most often of those of the day, and one of its calls.
    tool: &'static str,
    totals: &'static str,
    call: (&'static str, &'static str, &'static str),
}

const DAYS: [Day; 3] = [
    Day {
        name: "Tuesday 22 December",
        hit_rate: "1.2% of 609K context tokens came from the cache",
        failures: "3 of 6 tool calls failed, 50.0%",
        sessions: &["cold", "once", "stuck", "web"],
        lowest: Some("cold"),
        followed: ("cold", "Read, /home/sam/orchard/src/cold.rs"),
        tool: "Bash",
        totals: "3 calls, 3 failed",
        call: ("Failed", "stuck", "Bash, cargo"),
    },
    Day {
        name: "Wednesday 23 December",
        hit_rate: "4.3% of 211K context tokens came from the cache",
        failures: "1 of 10 tool calls failed, 10.0%",
        sessions: &["frost", "again", "bulky", "web"],
        lowest: Some("frost"),
        followed: ("frost", "Read, /home/sam/orchard/src/frost.rs"),
        tool: "WebFetch",
        totals: "4 calls, 1 failed, 1 denied, 1 not finished",
        call: ("Failed", "web", "WebFetch, example.org"),
    },
    Day {
        name: "Tuesday 29 December so far",
        hit_rate: "90.0% of 5K context tokens came from the cache",
        failures: "0 of 3 tool calls failed, 0.0%",
        sessions: &["full", "slow"],
        lowest: None,
        followed: ("slow", "Bash, make"),
        tool: "Bash",
        totals: "2 calls",
        call: ("Slowest", "slow", "Bash, make"),
    },
];

/// The compactions, in the order of time: when, their sizes, session and thread, and where the dot leads.
const DOTS: [(&str, &str, &str, &str, &str); 4] = [
    (
        "22 Dec, 13:02",
        "60K to 20K, automatic",
        "once",
        "Main thread",
        "Context before: 60K",
    ),
    (
        "29 Dec, 08:02",
        "150K to 20K, automatic",
        "full",
        "Main thread",
        "Context before: 150K",
    ),
    (
        "29 Dec, 08:07",
        "90K to 20K, automatic",
        "full",
        "reviewer",
        "Context before: 90K",
    ),
    (
        "29 Dec, 08:12",
        "180K to 20K, automatic",
        "full",
        "Main thread",
        "Context before: 180K",
    ),
];

/// A finding, worked out by hand.
struct Found {
    title: &'static str,
    session: &'static str,
    /// Where and when, and what else the list says of it.
    detail: &'static str,
    /// As the list has it, if the rule can tell.
    amount: Option<&'static str>,
    /// Parts of what is selected in the timeline.
    selected: &'static [&'static str],
}

struct OfRule {
    row: &'static str,
    findings: &'static [Found],
}

const RULES: [OfRule; 6] = [
    OfRule {
        row: "Low cache hit rate. Count: 2. Sessions: 2. Avoidable: at most $0.56 *. 1 without a price",
        findings: &[
            Found {
                title: "Low cache hit rate in 2 messages, 1 of them over 5 minutes after the one before",
                session: "cold",
                detail: "Main thread, 22 Dec, 11:01 to 11:08",
                amount: Some("at most $0.56"),
                selected: &[
                    "Message",
                    "Thread: Main thread",
                    "Started: 11:01:00",
                    "Context size: 300K",
                ],
            },
            Found {
                title: "Low cache hit rate in 1 message",
                session: "frost",
                detail: "Main thread, 23 Dec, 11:31",
                amount: Some("No price"),
                selected: &[
                    "Message",
                    "Thread: Main thread",
                    "Started: 11:31:00",
                    "Context size: 200K",
                ],
            },
        ],
    },
    OfRule {
        row: "Slow calls. Count: 1. Sessions: 1. ",
        findings: &[Found {
            title: "2 calls of make took over 2 minutes",
            session: "slow",
            detail: "Main thread, 29 Dec, 10:00 to 10:05, the longest 3m 0s",
            amount: None,
            selected: &["Bash, make", "Started: 10:05:10, exact", "Took: 3m 0s"],
        }],
    },
    OfRule {
        row: "Very large results. Count: 2. Sessions: 1. ",
        findings: &[
            Found {
                title: "Read returned a result of 150 KB",
                session: "bulky",
                detail: "Main thread, 23 Dec, 14:00",
                amount: None,
                selected: &["Read, /home/sam/orchard/big.log", "Started: 14:00:10", "Result: 150 KB"],
            },
            Found {
                title: "Read returned a result of 120 KB",
                session: "bulky",
                detail: "reviewer, 23 Dec, 14:01",
                amount: None,
                selected: &[
                    "Read, /home/sam/orchard/small.log",
                    "Thread: reviewer",
                    "Started: 14:01:30",
                    "Result: 120 KB",
                ],
            },
        ],
    },
    OfRule {
        row: "Failures in a row. Count: 1. Sessions: 1. ",
        findings: &[Found {
            title: "cargo failed 3 times in a row",
            session: "stuck",
            detail: "Main thread, 22 Dec, 12:00 to 12:04",
            amount: None,
            selected: &["Bash, cargo", "Outcome: Failed", "Started: 12:00:10, exact"],
        }],
    },
    OfRule {
        row: "Several compactions. Count: 1. Sessions: 1. ",
        findings: &[Found {
            title: "3 compactions, 1 in subagents",
            session: "full",
            detail: "29 Dec, 08:02 to 08:12. The largest context before one was 180K",
            amount: None,
            selected: &[
                "Compaction",
                "Thread: Main thread",
                "At: 08:02:00",
                "Context before: 150K",
            ],
        }],
    },
    OfRule {
        row: "Repeated reads. Count: 1. Sessions: 1. ",
        findings: &[Found {
            title: "pear.rs was read 4 times",
            session: "again",
            detail: "Main thread, 23 Dec, 15:00 to 15:03, 1.0 KB each",
            amount: None,
            selected: &["Read, /home/sam/orchard/src/pear.rs", "Started: 15:00:10"],
        }],
    },
];

struct Visit {
    app: App,
    made: Vec<Made>,
}

impl Visit {
    async fn begin(hand: Hand, cx: &mut TestAppContext) -> Self {
        let made = made();
        let analytics = Analytics::of(&records::prices(), records::batches(&made), Vec::new());
        let mut app = App::open(analytics.surroundings_in(ZONE), hand, cx).await;
        app.make_room();
        app.go_to("Efficiency");
        Self { app, made }
    }

    fn step(&mut self, number: &str, step: &str) {
        self.app.step = format!("Efficiency, {number}, {step}");
    }

    fn back_to_the_page(&mut self) {
        self.app.change_filter(|chosen| *chosen = Default::default());
        self.app.press_with_main_modifier("5");
        assert_eq!(self.app.page(), "Efficiency");
    }

    fn made(&self, session: &str) -> &Made {
        self.made.iter().find(|made| made.session == session).unwrap()
    }

    /// Selects a call of the session that is shown, in the lanes. It has to be the first of its title.
    #[track_caller]
    fn select_call(&mut self, session: &str, title: &str) {
        let made = self.made(session);
        let msg: &Msg = made
            .messages
            .iter()
            .find(|msg| {
                let call = msg.call.as_ref();
                call.is_some_and(|call| title.starts_with(call.tool) && title.ends_with(call.descriptor.unwrap_or("")))
            })
            .unwrap();
        let ended = msg.call.as_ref().and_then(|call| call.ended).unwrap();
        let started = msg.at + 10 * SECOND;
        let in_timeline = CallInTimeline {
            title: &format!("{title}. "),
            thread: msg.subagent.unwrap_or("Main thread"),
            is_of_subagent: msg.subagent.is_some(),
            session: made.span(),
            ran: [started, started + ended.seconds as i64 * SECOND],
        };
        self.app.select_call(&in_timeline);
        let selected = self.app.says("selected");
        assert!(selected.starts_with(in_timeline.title), "{selected}");
    }

    #[track_caller]
    fn check_session(&mut self, session: &str, parts: &[&str]) {
        assert_eq!(self.app.page(), "Session");
        assert_eq!(self.app.says("title"), session);
        let selected = self.app.says("selected");
        for part in parts {
            assert!(has_part(&selected, part), "{part} isn't in {selected}");
        }
    }

    fn headlines(&mut self) {
        for (number, expected) in [
            ("Cache hit rate", "Cache hit rate: 2.5%, lowest on 22 Dec"),
            (
                "Compactions, by context size",
                "Compactions, by context size: 4, median 90K",
            ),
            ("Tool calls that failed", "Tool calls that failed: 21.1%, 4 of 19"),
        ] {
            self.step(number, "its value");
            let said = self.app.says(number);
            assert!(said.starts_with(expected), "{said}");
        }
    }

    fn cache_hit_rate(&mut self, day: &Day) {
        self.step("Cache hit rate", day.name);
        let start = format!("{}, {}", day.name, day.hit_rate);
        let mark = self.app.go_to_mark_named("cache-hit-rate", "left", &start);
        self.app.activate_mark(&mark, false);
        assert_eq!(self.app.page(), "Sessions", "{start}");
        let count = self.app.says("session-count");
        assert!(count.starts_with(&day.sessions.len().to_string()), "{count}");
        let rows = self.app.names_in("session-body", |name| name.contains(". "));
        let mut listed: Vec<_> = rows.iter().filter_map(|row| Some(row.split_once(". ")?.0)).collect();
        if let Some(lowest) = day.lowest {
            assert_eq!(listed.first(), Some(&lowest), "{rows:#?}");
        }
        listed.sort_unstable();
        let mut expected = day.sessions.to_vec();
        expected.sort_unstable();
        assert_eq!(listed, expected, "{rows:#?}");

        self.step("Cache hit rate", "a session of the day");
        let (session, call) = day.followed;
        let row = self.app.follow("session-body", &format!("{session}. "), "down");
        assert_eq!(self.app.page(), "Session", "{row}");
        assert_eq!(self.app.says("title"), session);
        self.step("Cache hit rate", "a call of the session");
        self.select_call(session, call);
        self.app.leave_session();
        assert_eq!(self.app.page(), "Sessions", "the way back");
        assert_eq!(self.app.current_in("session-body"), row, "the way back");
        self.back_to_the_page();
    }

    fn failures(&mut self, day: &Day) {
        self.step("Tool calls that failed", day.name);
        let start = format!("{}, {}", day.name, day.failures);
        let mark = self.app.go_to_mark_named("failure-rate", "left", &start);
        self.app.activate_mark(&mark, false);
        assert_eq!(self.app.page(), "Tools", "{start}");
        assert_eq!(self.app.says("tool-name"), day.tool, "{start}");
        assert_eq!(self.app.says("totals"), day.totals, "{start}");
        let rows = self.app.names_in("by-tool", |name| name.contains(". Calls: "));
        assert!(rows.first().is_some_and(|row| row.starts_with(day.tool)), "{rows:#?}");

        let (list, session, call) = day.call;
        self.step("Tool calls that failed", &format!("{} of {}", list, day.tool));
        self.app.switch_to("which-calls", list);
        let rows = self.app.names_in("calls", |name| name.contains(". Session: "));
        let row = rows
            .iter()
            .find(|row| row.contains(&format!("Session: {session}")))
            .unwrap();
        let (begins, _) = row.split_once(". ").unwrap();
        let row = self.app.follow_row("calls", &format!("{begins}. "));
        self.check_session(session, &[call]);
        self.app.leave_session();
        assert_eq!(self.app.page(), "Tools", "the way back");
        assert_eq!(self.app.focused_name(), row, "the way back");
        self.back_to_the_page();
    }

    fn compactions(&mut self) {
        for (when, sizes, session, thread, before) in DOTS {
            self.step("Compactions", &format!("the dot of {sizes}"));
            let wanted = format!("{when}, {sizes}, {session}, {thread}");
            let mark = self.app.go_to_mark_named("compactions-over-time", "left", &wanted);
            self.app.activate_mark(&mark, false);
            let thread = format!("Thread: {thread}");
            self.check_session(session, &["Compaction", &thread, before]);
            self.app.leave_session();
            assert_eq!(self.app.page(), "Efficiency", "the way back");
            let focused = self.app.mark("compactions-over-time");
            assert_eq!(name(&focused), name(&mark), "the way back");
        }
    }

    /// The list says how many findings it is of.
    #[track_caller]
    fn check_count(&mut self, findings: usize) {
        let said = self.app.names_in("findings-of-rule", |name| {
            name.ends_with(" finding") || name.ends_with(" findings")
        });
        assert_eq!(said, [counted(findings as u64, "finding")]);
    }

    #[track_caller]
    fn links(&mut self) -> Vec<String> {
        self.app.names_in("findings", |name| name.contains(". "))
    }

    fn rules(&mut self) {
        let all = "All. Count: 8. Sessions: 7. Avoidable: at most $0.56 *. 1 without a price";
        self.step("All", "its row");
        let rows = self.app.names_in("rules", |name| name.contains(". Count: "));
        let expected = [all].into_iter().chain(RULES.iter().map(|rule| rule.row));
        assert_eq!(rows.len(), 7, "{rows:#?}");
        for (row, expected) in rows.iter().zip(expected) {
            assert!(row.starts_with(expected), "{row} isn't {expected}");
        }
        assert_eq!(self.links().len(), 8);
        self.check_count(8);
        assert_eq!(self.app.says(NOTE), NOTE);
        self.app.assert_numbers_are_read(&NUMBERS);

        for rule in &RULES {
            let (name, _) = rule.row.split_once(". ").unwrap();
            self.step(name, "its row");
            self.app.follow_row("rules", &format!("{name}. "));
            let links = self.links();
            assert_eq!(links.len(), rule.findings.len(), "{links:#?}");
            self.check_count(links.len());
            self.app.assert_numbers_are_read(&NUMBERS);
            for found in rule.findings {
                self.step(name, found.title);
                let start = format!("{}. {}. ", found.title, found.session);
                let link = links.iter().find(|link| link.starts_with(&start));
                let link = link.unwrap_or_else(|| panic!("no finding begins {start}: {links:#?}"));
                let amount = found.amount.map(|amount| format!("{amount}. ")).unwrap_or_default();
                let whole = format!("{start}{}. {amount}", found.detail);
                assert!(link.starts_with(&whole), "{link} doesn't begin {whole}");
                let followed = self.app.follow_row("findings", &start);
                self.check_session(found.session, found.selected);
                self.app.leave_session();
                assert_eq!(self.app.page(), "Efficiency", "the way back");
                assert_eq!(self.app.focused_name(), followed, "the way back");
            }
        }
        self.step("All", "its row again");
        self.app.follow_row("rules", "All. ");
        assert_eq!(self.links().len(), 8);
    }
}

pub async fn follow(hand: Hand, cx: &mut TestAppContext) {
    let mut visit = Visit::begin(hand, cx).await;
    visit.headlines();
    for day in &DAYS {
        visit.cache_hit_rate(day);
    }
    visit.compactions();
    for day in &DAYS {
        visit.failures(day);
    }
    visit.rules();
}
