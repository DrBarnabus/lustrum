//! Every number of the page of tools, followed to the calls that it is of, and each of those to its session.

use jiff::tz::TimeZone;
use lustrum_format::{counted, duration, percentage, size};
use lustrum_model::{Outcome, ToolKind};

use gpui_kit::TestAppContext;

use crate::{
    analytics::Analytics,
    app::{App, Hand},
    records::{self, Call, Made, Msg, SECOND, call, said},
};

const DAYS: [(&str, &str); 3] = [
    ("2026-12-22", "Tuesday 22 December"),
    ("2026-12-23", "Wednesday 23 December"),
    ("2026-12-29", "Tuesday 29 December so far"),
];
const LISTS: [List; 4] = [List::Slowest, List::Failed, List::Denied, List::Largest];

fn made() -> Vec<Made> {
    let bash = |descriptor, seconds, bytes| call("Bash", ToolKind::Shell, descriptor, seconds, bytes);
    let read = |file, seconds, bytes| call("Read", ToolKind::FileRead, file, seconds, bytes);
    let mcp = |seconds, bytes| Call {
        server: Some("orchard"),
        descriptor: None,
        ..call("mcp__orchard__pick", ToolKind::Mcp, "", seconds, bytes)
    };
    let pear = "/home/sam/orchard/src/pear.rs";
    let apple = "/home/sam/orchard/src/apple.rs";
    let failed = Outcome::Failed;
    let unfinished = Call {
        ended: None,
        ..mcp(0, 0)
    };
    vec![
        Made::new(
            "build",
            vec![
                said("2026-12-22T09:00Z").calling(bash("cargo", 30, 4_000)),
                said("2026-12-22T09:05Z").calling(bash("cargo", 90, 6_000).outcome(failed).exact()),
                said("2026-12-22T09:10Z").calling(bash("git", 5, 100)),
                said("2026-12-22T09:15Z").calling(read(pear, 2, 1_000)),
            ],
        ),
        Made::new(
            "tidy",
            vec![
                said("2026-12-23T09:00Z").calling(bash("cargo", 50, 8_000).exact()),
                said("2026-12-23T09:05Z").calling(bash("git", 1, 0).denied()),
                said("2026-12-23T09:10Z").by("reviewer").calling(read(apple, 4, 3_000)),
                said("2026-12-23T09:15Z").calling(call("Agent", ToolKind::Subagent, "reviewer", 70, 5_000)),
                said("2026-12-23T09:20Z").calling(mcp(40, 900)),
            ],
        ),
        Made::new(
            "ship",
            vec![
                said("2026-12-29T09:00Z").calling(bash("cargo", 20, 200).outcome(failed)),
                said("2026-12-29T09:05Z").calling(bash("git", 10, 300)),
                said("2026-12-29T09:10Z").calling(call("WebFetch", ToolKind::Web, "example.org", 3, 700)),
                said("2026-12-29T09:15Z").calling(read(pear, 1, 500).outcome(failed)),
                said("2026-12-29T09:20Z").calling(unfinished),
            ],
        ),
    ]
}

/// A call of the history, with where it is.
#[derive(Clone)]
struct Of {
    session: &'static str,
    msg: Msg,
    call: Call,
}

impl Of {
    fn started(&self) -> i64 {
        self.msg.at + 10 * SECOND
    }

    fn clock(&self, at: i64, pattern: &str) -> String {
        let at = jiff::Timestamp::from_millisecond(at).unwrap();
        at.to_zoned_datetime(TimeZone::UTC).strftime(pattern).to_string()
    }

    fn milliseconds(&self) -> u64 {
        self.call.ended.map_or(0, |ended| ended.seconds * 1000)
    }

    fn outcome(&self) -> Option<Outcome> {
        self.call.ended.map(|ended| ended.outcome)
    }

    fn bytes(&self) -> u64 {
        self.call.ended.and_then(|ended| ended.bytes).unwrap_or(0)
    }

    fn has_run(&self) -> bool {
        matches!(self.outcome(), Some(Outcome::Succeeded | Outcome::Failed))
    }

    /// How its row begins.
    fn row(&self) -> String {
        format!("{}. ", self.clock(self.started(), "%-d %b, %H:%M"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum List {
    Slowest,
    Failed,
    Denied,
    Largest,
}

impl List {
    fn name(self) -> &'static str {
        match self {
            Self::Slowest => "Slowest",
            Self::Failed => "Failed",
            Self::Denied => "Denied",
            Self::Largest => "Largest results",
        }
    }

    fn of(self, calls: &[Of]) -> Vec<Of> {
        let mut listed: Vec<_> = calls
            .iter()
            .filter(|one| match self {
                Self::Slowest | Self::Largest => one.has_run(),
                Self::Failed => one.outcome() == Some(Outcome::Failed),
                Self::Denied => one.outcome() == Some(Outcome::Denied),
            })
            .cloned()
            .collect();
        match self {
            Self::Slowest => listed.sort_by_key(|one| std::cmp::Reverse(one.milliseconds())),
            Self::Largest => listed.sort_by_key(|one| std::cmp::Reverse(one.bytes())),
            Self::Failed | Self::Denied => listed.sort_by_key(|one| std::cmp::Reverse(one.started())),
        }
        listed
    }
}

/// What a tool is, as the table has it.
struct Row {
    tool: &'static str,
    title: &'static str,
    row: &'static str,
    totals: &'static str,
    exact: &'static str,
    descriptors: &'static [(&'static str, &'static str, &'static str)],
}

const NOT_TIMED: &str = "No call was timed exactly";

/// Worked out by hand, in the order of the table: the most called first.
const TOOLS: [Row; 5] = [
    Row {
        tool: "Bash",
        title: "Bash",
        row: "Bash. Calls: 7. Failure rate: 33.3%. p50: 20.0s. p95: 1m 30s. Total time: 3m 25s. Results: 19 KB",
        totals: "7 calls, 2 failed, 1 denied",
        exact: "Of 2 calls that were timed exactly: p50 50.0s, p95 1m 30s",
        descriptors: &[
            (
                "cargo",
                "cargo. Calls: 4. Failure rate: 50.0%. p50: 30.0s. p95: 1m 30s. Total time: 3m 10s",
                "4 calls, 2 failed",
            ),
            (
                "git",
                "git. Calls: 3. Failure rate: 0.0%. p50: 5.00s. p95: 10.0s. Total time: 15.0s",
                "3 calls, 1 denied",
            ),
        ],
    },
    Row {
        tool: "Read",
        title: "Read",
        row: "Read. Calls: 3. Failure rate: 33.3%. p50: 2.00s. p95: 4.00s. Total time: 7.00s. Results: 4.5 KB",
        totals: "3 calls, 1 failed",
        exact: NOT_TIMED,
        descriptors: &[
            (
                "/home/sam/orchard/src/apple.rs",
                "apple.rs, /home/sam/orchard/src. Calls: 1. Failure rate: 0.0%. p50: 4.00s. p95: 4.00s. Total time: \
                 4.00s",
                "1 call",
            ),
            (
                "/home/sam/orchard/src/pear.rs",
                "pear.rs, /home/sam/orchard/src. Calls: 2. Failure rate: 50.0%. p50: 1.00s. p95: 2.00s. Total time: \
                 3.00s",
                "2 calls, 1 failed",
            ),
        ],
    },
    Row {
        tool: "mcp__orchard__pick",
        title: "pick, orchard",
        row: "pick, orchard. Calls: 2. Failure rate: 0.0%. p50: 40.0s. p95: 40.0s. Total time: 40.0s. Results: 900 B",
        totals: "2 calls, 1 not finished",
        exact: NOT_TIMED,
        descriptors: &[],
    },
    Row {
        tool: "Agent",
        title: "Agent",
        row: "Agent. Calls: 1. Failure rate: 0.0%. p50: 1m 10s. p95: 1m 10s. Total time: 1m 10s. Results: 5.0 KB",
        totals: "1 call",
        exact: NOT_TIMED,
        descriptors: &[(
            "reviewer",
            "reviewer. Calls: 1. Failure rate: 0.0%. p50: 1m 10s. p95: 1m 10s. Total time: 1m 10s",
            "1 call",
        )],
    },
    Row {
        tool: "WebFetch",
        title: "WebFetch",
        row: "WebFetch. Calls: 1. Failure rate: 0.0%. p50: 3.00s. p95: 3.00s. Total time: 3.00s. Results: 700 B",
        totals: "1 call",
        exact: NOT_TIMED,
        descriptors: &[(
            "example.org",
            "example.org. Calls: 1. Failure rate: 0.0%. p50: 3.00s. p95: 3.00s. Total time: 3.00s",
            "1 call",
        )],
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
        let mut app = App::open(&analytics, hand, cx).await;
        app.make_room();
        app.go_to("Tools");
        Self { app, made }
    }

    fn calls(&self, tool: &str) -> Vec<Of> {
        let calls = self.made.iter().flat_map(|made| {
            made.messages.iter().filter_map(move |msg| {
                let call = msg.call.clone()?;
                Some(Of {
                    session: made.session,
                    msg: msg.clone(),
                    call,
                })
            })
        });
        calls.filter(|one| one.call.tool == tool).collect()
    }

    fn step(&mut self, number: &str, step: &str) {
        self.app.step = format!("Tools, {number}, {step}");
    }

    /// The rows of the list, which have to be those calls, in that order. Returns their names.
    fn check_list(&mut self, list: List, calls: &[Of]) -> Vec<String> {
        self.app.switch_to("which-calls", list.name());
        let wanted = list.of(calls);
        let rows = self.app.names_in("calls", |name| name.contains(". Session: "));
        assert_eq!(rows.len(), wanted.len(), "{}: {rows:#?}", list.name());
        for (row, one) in rows.iter().zip(&wanted) {
            assert!(row.starts_with(&one.row()), "{row} isn't {}", one.row());
            assert!(row.contains(&format!(". Session: {}", one.session)), "{row}");
            let part = match list {
                List::Slowest | List::Failed => {
                    let mark = if one.call.exact { "" } else { "*" };
                    format!(". Time: {}{mark}", duration(one.milliseconds()))
                }
                List::Largest => format!(". Result: {}", size(one.bytes())),
                List::Denied => String::new(),
            };
            assert!(row.contains(&part), "{part} isn't in {row}");
        }
        rows
    }

    /// From a row of the list to the call in its session, and back to the row.
    #[track_caller]
    fn follow_call(&mut self, one: &Of) {
        let start = one.row();
        let row = self.app.follow_row("calls", &start);
        assert_eq!(self.app.page(), "Session", "{row}");
        assert_eq!(self.app.says("title"), one.session, "{row}");
        let selected = self.app.says("selected");
        let title = match one.call.descriptor {
            Some(descriptor) => format!("{}, {descriptor}. ", one.call.tool),
            None => format!("{}. ", one.call.tool),
        };
        assert!(selected.starts_with(&title), "{title} isn't in {selected}");
        let thread = one.msg.subagent.unwrap_or("Main thread");
        let started = one.clock(one.started(), "%H:%M:%S");
        let took = match one.outcome() {
            Some(Outcome::Denied) => "Never ran".to_owned(),
            _ if one.call.exact => duration(one.milliseconds()),
            _ => format!("{}, may include waiting", duration(one.milliseconds())),
        };
        let mut parts = vec![
            format!("Thread: {thread}. "),
            format!("Started: {started}"),
            format!("Took: {took}"),
        ];
        match one.outcome() {
            Some(Outcome::Failed) => parts.push("Outcome: Failed".to_owned()),
            Some(Outcome::Denied) => parts.push("Outcome: Denied".to_owned()),
            _ => parts.push(format!("Result: {}", size(one.bytes()))),
        }
        for part in parts {
            assert!(selected.contains(&part), "{part} isn't in {selected}");
        }
        self.app.leave_session();
        assert_eq!(self.app.page(), "Tools", "{row}");
        assert_eq!(self.app.focused_name(), row, "the way back");
    }

    /// Every list of those calls, and the way from the first of each to its session. Returns what the lists add up to.
    fn check_lists(&mut self, number: &str, calls: &[Of]) -> Vec<Vec<Of>> {
        let lists = LISTS.map(|list| {
            self.step(number, list.name());
            self.check_list(list, calls);
            let listed = list.of(calls);
            if let Some(first) = listed.first() {
                self.follow_call(first);
            }
            listed
        });
        lists.to_vec()
    }

    /// The numbers of the row are what its lists add up to.
    fn check_sums(row: &str, calls: &[Of], lists: &[Vec<Of>]) {
        let [slowest, failed, denied, largest] = lists else {
            panic!("there are four lists");
        };
        let unfinished = calls.iter().filter(|one| one.outcome().is_none()).count();
        let all = slowest.len() + denied.len() + unfinished;
        let time = slowest.iter().map(Of::milliseconds).sum();
        let bytes = largest.iter().map(Of::bytes).sum();
        let rate = failed.len() as f64 / slowest.len() as f64;
        for part in [
            format!(". Calls: {all}. "),
            format!(". Failure rate: {}. ", percentage(Some(rate))),
            format!(". Total time: {}", duration(time)),
            format!(". Results: {}", size(bytes)),
        ] {
            assert!(row.contains(&part), "the lists don't add up to {part} in {row}");
        }
    }

    fn table(&mut self) -> Vec<String> {
        self.app.names_in("by-tool", |name| name.contains(". Calls: "))
    }

    fn tool(&mut self, wanted: &Row) {
        self.step(wanted.title, "the row in the table");
        self.app.follow_row("by-tool", &format!("{}. ", wanted.title));
        assert_eq!(self.app.says("totals"), wanted.totals);
        assert_eq!(self.app.says("exact-times"), wanted.exact);
        let calls = self.calls(wanted.tool);
        assert_eq!(wanted.totals.split(' ').next(), Some(calls.len().to_string().as_str()));
        let lists = self.check_lists(wanted.title, &calls);
        Self::check_sums(wanted.row, &calls, &lists);

        let descriptors = self.app.names_in("descriptors", |name| name.contains(". Calls: "));
        let expected: Vec<_> = wanted.descriptors.iter().map(|(_, row, _)| *row).collect();
        assert_eq!(descriptors, expected, "{}", wanted.title);
        for (descriptor, row, totals) in wanted.descriptors {
            self.descriptor(wanted, descriptor, row, totals);
        }
    }

    fn descriptor(&mut self, tool: &Row, descriptor: &str, row: &str, totals: &str) {
        let number = format!("{} of {descriptor}", tool.title);
        self.step(&number, "the row of the descriptor");
        let (short, _) = row.split_once(". ").unwrap();
        self.app.follow_row("descriptors", &format!("{short}. "));
        let short = short.split(", ").next().unwrap();
        assert_eq!(self.app.says("descriptor-name"), short);
        assert_eq!(self.app.says("totals"), totals);
        let summary = self.app.says("calls-over-time");
        assert!(
            summary.starts_with(&format!("Calls of {short}")) || summary.contains(&format!("({short})")),
            "{summary}"
        );
        let calls: Vec<_> = self.calls(tool.tool);
        let calls: Vec<_> = calls
            .into_iter()
            .filter(|one| one.call.descriptor == Some(descriptor))
            .collect();
        assert!(totals.starts_with(&calls.len().to_string()), "{totals}");
        let slowest = List::Slowest.of(&calls);
        self.check_list(List::Slowest, &calls);
        let time = slowest.iter().map(Of::milliseconds).sum();
        assert!(row.ends_with(&format!("Total time: {}", duration(time))), "{row}");
        self.follow_call(&slowest[0]);
        self.step(&number, "the name of the tool leads back");
        self.app.activate("tool-name");
        assert_eq!(self.app.says("totals"), tool.totals);
    }

    /// Each day of the trend narrows the page to that day, whose calls are then listed.
    fn trends(&mut self) {
        let bash = &TOOLS[0];
        self.step("Bash", "the row in the table");
        self.app.follow_row("by-tool", "Bash. ");
        let marks = [
            (
                "calls-over-time",
                "Calls",
                ["3 calls, 1 failed", "2 calls", "2 calls, 1 failed"],
            ),
            (
                "p95-over-time",
                "p95 time",
                [
                    "95% of 3 calls took at most 1m 30s",
                    "1 call took 50.0s",
                    "95% of 2 calls took at most 20.0s",
                ],
            ),
        ];
        let mut all = 0;
        for (chart, which, words) in marks {
            self.step("Bash", "the switch of the trend");
            self.app.switch_to("trend-of", which);
            for ((date, day), words) in DAYS.into_iter().zip(words) {
                self.step(&format!("Bash, {day}"), chart);
                let mark = self.app.go_to_mark(chart, "left", &format!("{day}, {words}"));
                self.app.activate_mark(&mark, chart == "calls-over-time");
                assert_eq!(self.app.page(), "Tools");
                let calls = self.calls("Bash");
                let calls: Vec<_> = calls
                    .into_iter()
                    .filter(|one| one.clock(one.msg.at, "%F") == date)
                    .collect();
                all += calls.len();
                let totals = self.app.says("totals");
                assert!(totals.starts_with(&counted(calls.len() as u64, "call")), "{totals}");
                self.check_list(List::Slowest, &calls);
                self.follow_call(&List::Slowest.of(&calls)[0]);
                self.app.change_filter(|chosen| *chosen = Default::default());
                assert_eq!(self.app.says("totals"), bash.totals);
            }
        }
        assert_eq!(all, 2 * 7, "the days add up to all calls");
        self.app.switch_to("trend-of", "Calls");
    }
}

pub async fn follow(hand: Hand, cx: &mut TestAppContext) {
    let mut visit = Visit::begin(hand, cx).await;
    visit.step("the table", "its rows");
    let expected: Vec<_> = TOOLS.iter().map(|tool| tool.row).collect();
    assert_eq!(visit.table(), expected);
    for tool in &TOOLS {
        visit.tool(tool);
    }
    visit.trends();
}
