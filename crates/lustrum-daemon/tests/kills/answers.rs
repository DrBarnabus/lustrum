//! Whether what the clients were told is right for something that was really stored.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::{self, Display, Formatter},
    path::Path,
};

use lustrum_model::{
    DateRange, DescriptorChoice, Filter, Report, SessionDetail, SessionRequest, Timestamp, Tokens, ToolReport, Usage,
    UsageReport,
};
use lustrum_protocol::{Answer, Request};
use lustrum_query::{Opened, RebuildReason, Replica};
use lustrum_store::ReadOnlyStore;
use rusqlite::{Connection, OpenFlags};

use crate::{
    clients::{ASKERS, Answered, Call, Problem, Said, TIME_ZONE, ToldOfRunning, UNKNOWN_SESSION, UNKNOWN_SESSION_NAME},
    comparison::assert_same_facts,
    copy,
    report::add_all,
    support::Home,
};

/// How soon a client must hear that its service has gone.
const TIME_TO_HEAR: Timestamp = 60_000;
/// How many answers are worked out again after each kill.
const MOST_COMPARED: usize = 6;
const STATES_KEPT: usize = 3;
/// How much of what the clients said about their connections is told after a failure.
const LAST_WORDS: usize = 10;
/// How many kinds of requests get an answer.
const ANSWERED_REQUESTS: usize = 11;

/// Every call in the made-up sessions uses this much.
const TOKENS_OF_A_CALL: Tokens = Tokens {
    input: 12,
    output: 340,
    thinking: Some(150),
    cache_read: 5_600,
    cache_write_5m: 78,
    cache_write_1h: 900,
};

/// How much a database holds. None of it ever gets less.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Amounts {
    calls: u64,
    sessions: u64,
    tool_calls: u64,
    compactions: u64,
    calls_of_tool: BTreeMap<String, u64>,
    calls_of_session: BTreeMap<String, u64>,
}

impl Amounts {
    fn of(database: &Path) -> Self {
        let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let count = |query: &str| -> u64 {
            let count: i64 = connection.query_row(query, [], |row| row.get(0)).unwrap();
            count as u64
        };
        let mut of_sessions = connection
            .prepare(
                "SELECT session.external_id, count(*) FROM model_call
                 JOIN message ON message.id = message_id JOIN thread ON thread.id = thread_id
                 JOIN session ON session.id = session_id
                 WHERE NOT withdrawn GROUP BY session.id",
            )
            .unwrap();
        let of_sessions = of_sessions.query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)));
        let mut of_tools = connection
            .prepare(
                "SELECT tool.name, count(*) FROM tool_call JOIN tool ON tool.id = tool_id
                 WHERE message_id IS NOT NULL GROUP BY tool.id",
            )
            .unwrap();
        let of_tools = of_tools.query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)));
        Self {
            calls: count("SELECT count(*) FROM model_call WHERE NOT withdrawn"),
            sessions: count(
                "SELECT count(DISTINCT session_id) FROM message JOIN thread ON thread.id = message.thread_id",
            ),
            tool_calls: count("SELECT count(*) FROM tool_call WHERE message_id IS NOT NULL"),
            compactions: count("SELECT count(*) FROM compaction"),
            calls_of_tool: of_tools.unwrap().map(Result::unwrap).collect(),
            calls_of_session: of_sessions.unwrap().map(Result::unwrap).collect(),
        }
    }
}

/// What a kill left, in files that nobody else uses.
pub struct State {
    /// When no `lustrumd` was running any more.
    at: Timestamp,
    amounts: Amounts,
    pub needed_rebuild: bool,
    changed_at: Option<Timestamp>,
    replica: Replica,
    store: ReadOnlyStore,
    // Removed once everything in it has been closed.
    _home: Home,
}

impl State {
    /// Also makes sure that the copy can be brought up to date, and then has exactly what the database has.
    pub fn of(home: Home, at: Timestamp) -> Self {
        let (database, analytics) = (home.data().database(), home.data().copy());
        let lacked_headers = copy::lacks_headers(&home.data());
        let mut store = ReadOnlyStore::open(&database).unwrap();
        let Opened { replica, rebuilt } = Replica::open(&analytics, &mut store).unwrap();
        drop(replica);
        let is_expected = match &rebuilt {
            None | Some(RebuildReason::Missing | RebuildReason::Unfinished) => true,
            Some(RebuildReason::Damaged(_)) => lacked_headers,
            Some(_) => false,
        };
        assert!(is_expected, "the copy had to be built again: {rebuilt:?}");
        assert_same_facts(&Connection::open(&database).unwrap(), &copy::open(&analytics));
        let Opened { replica, .. } = Replica::open(&analytics, &mut store).unwrap();
        Self {
            at,
            amounts: Amounts::of(&database),
            needed_rebuild: rebuilt.is_some(),
            changed_at: replica.changed_at(),
            replica,
            store,
            _home: home,
        }
    }

    /// `None` for the status, which isn't about what is stored.
    fn answer(&mut self, request: &Request) -> Option<Answer> {
        let replica = &self.replica;
        Some(match request {
            Request::Overview(request) => Answer::Overview(Box::new(replica.overview(request).unwrap())),
            Request::Report(request) => Answer::Report(replica.report(request).unwrap()),
            Request::Sessions(request) => Answer::Sessions(replica.sessions(request).unwrap()),
            Request::Tool(request) => Answer::Tool(Box::new(replica.tool(request).unwrap())),
            Request::Efficiency(request) => {
                let snapshot = self.store.snapshot().unwrap();
                Answer::Efficiency(replica.efficiency(request, snapshot).unwrap())
            }
            Request::Session(SessionRequest { id, agent_type, .. }) => {
                let snapshot = self.store.snapshot().unwrap();
                let id = snapshot.find_session(id, agent_type.as_deref()).unwrap()?;
                Answer::Session(Box::new(snapshot.session(id).unwrap()))
            }
            Request::Prices(request) => Answer::Prices(self.store.snapshot().unwrap().prices(request.now).unwrap()),
            Request::Projects => Answer::Projects(self.store.snapshot().unwrap().projects().unwrap()),
            Request::FilterOptions => Answer::FilterOptions(self.store.snapshot().unwrap().filter_options().unwrap()),
            Request::FindSessions(request) => {
                Answer::FoundSessions(self.store.snapshot().unwrap().find_sessions(request).unwrap())
            }
            _ => return None,
        })
    }
}

/// Something that lasted from one moment to another.
pub type Period = (Timestamp, Timestamp);

#[derive(Default)]
pub struct Answers {
    states: VecDeque<State>,
    waiting: Vec<Answered>,
    /// When each client asked what it last had an answer to.
    last_asked: [Timestamp; ASKERS],
    /// What wasn't looked at yet.
    pub told_of_running: Vec<ToldOfRunning>,
    /// When a `lustrumd` was killed or stopped.
    pub ends: Vec<Period>,
    /// What a call can cost in nano-dollars, by every configuration so far.
    pub costs: BTreeSet<Option<u64>>,
    /// When `config.toml` couldn't be understood.
    pub unfinished_files: Vec<Period>,
    /// About their connections, the latest last.
    pub last_words: VecDeque<Said>,
    pub tally: Tally,
}

#[derive(Default)]
pub struct Tally {
    connections: u32,
    lost_connections: u32,
    pub failed_starts: u32,
    pub stops: u32,
    unreachable: u32,
    superseded: u32,
    notices: u32,
    answers: BTreeMap<String, u32>,
    compared: u32,
}

impl Tally {
    pub fn add(&mut self, more: Self) {
        self.connections += more.connections;
        self.lost_connections += more.lost_connections;
        self.failed_starts += more.failed_starts;
        self.stops += more.stops;
        self.unreachable += more.unreachable;
        self.superseded += more.superseded;
        self.notices += more.notices;
        add_all(&mut self.answers, more.answers);
        self.compared += more.compared;
    }

    pub fn has_everything(&self) -> bool {
        self.answers.len() == ANSWERED_REQUESTS
            && [
                self.lost_connections,
                self.failed_starts,
                self.superseded,
                self.notices,
                self.compared,
            ]
            .iter()
            .all(|times| *times > 0)
    }
}

impl Display for Tally {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        let answers = self.answers.values().sum::<u32>();
        writeln!(
            formatter,
            "clients connected {} times, and {} of the connections were lost. {} starts failed, and {} times nothing \
             could be reached in time",
            self.connections, self.lost_connections, self.failed_starts, self.unreachable
        )?;
        writeln!(
            formatter,
            "{answers} answers, of which {} were worked out again from the same state. {} requests were replaced by \
             newer ones, and {} notices of changes were followed by an answer with the change",
            self.compared, self.superseded, self.notices
        )?;
        let answers = self.answers.iter().map(|(request, times)| format!("{request} {times}"));
        write!(formatter, "  {}", answers.collect::<Vec<_>>().join(", "))
    }
}

impl Answers {
    /// For another database, about which no client has said anything yet.
    pub fn start_over(&mut self) {
        self.states.clear();
        self.waiting.clear();
        self.ends.clear();
        self.unfinished_files.clear();
        self.last_words.clear();
    }

    /// To be told as soon as nobody can have heard anything about a later state.
    pub fn add_state(&mut self, state: State) {
        self.states.push_back(state);
        while self.states.len() > STATES_KEPT {
            self.states.pop_front();
        }
    }

    /// Checks nothing, so it can also be used after a failure.
    pub fn keep_last_words(&mut self, said: &Said) {
        let is_about_connection = match said {
            Said::Connected(_) | Said::Stopped => true,
            Said::Failed { problem, .. } => !matches!(
                problem,
                Problem::Superseded | Problem::UnknownSession | Problem::Preparing
            ),
            Said::Answered(_) | Said::ToldOfChange | Said::ToldOfRunning(_) => false,
        };
        if is_about_connection {
            self.last_words.push_back(said.clone());
            let surplus = self.last_words.len().saturating_sub(LAST_WORDS);
            self.last_words.drain(..surplus);
        }
    }

    pub fn hear(&mut self, said: impl Iterator<Item = Said>) {
        for said in said {
            self.keep_last_words(&said);
            match said {
                Said::Connected(_) => self.tally.connections += 1,
                Said::ToldOfChange => self.tally.notices += 1,
                Said::ToldOfRunning(told) => self.told_of_running.push(told),
                Said::Stopped => self.tally.stops += 1,
                Said::Answered(answered) => {
                    self.last_asked[answered.asker] = answered.call.began;
                    *self.tally.answers.entry(answered.call.what.clone()).or_default() += 1;
                    self.waiting.push(*answered);
                }
                Said::Failed {
                    call,
                    last_success,
                    problem,
                } => self.check_problem(&call, last_success, &problem),
            }
        }
    }

    /// Whether every client has had an answer to something that it asked later than that.
    pub fn have_come_since(&self, time: Timestamp) -> Result<(), String> {
        match self.last_asked.iter().position(|asked| *asked <= time) {
            Some(asker) => Err(format!("client {asker} has had no answer to anything since {time}")),
            None => Ok(()),
        }
    }

    fn check_problem(&mut self, call: &Call, last_success: Timestamp, problem: &Problem) {
        let is_about_the_start = matches!(problem, Problem::StartFailed | Problem::NotReached(_));
        let unfinished_files = self.unfinished_files.iter().filter(|_| is_about_the_start);
        let end = self
            .ends
            .iter()
            .chain(unfinished_files)
            .rev()
            .find(|(began, ended)| *began <= call.ended && *ended >= last_success);
        let tally = match problem {
            Problem::ConnectionLost | Problem::Stopping => &mut self.tally.lost_connections,
            Problem::StartFailed => &mut self.tally.failed_starts,
            Problem::NotReached(_) => &mut self.tally.unreachable,
            Problem::Superseded => {
                self.tally.superseded += 1;
                return;
            }
            Problem::UnknownSession => {
                assert!(
                    call.what == UNKNOWN_SESSION_NAME,
                    "a stored session isn't found: {call:?}"
                );
                return;
            }
            Problem::Preparing => {
                assert!(call.what == "prices", "only prices are refused for a while: {call:?}");
                return;
            }
            Problem::Other(error) => panic!("a client was told {error:?}: {call:?}"),
        };
        *tally += 1;
        let Some((_, ended)) = end else {
            panic!("nothing had ended lustrumd, but a client got {problem:?}: {call:?}, connected at {last_success}");
        };
        assert!(
            *problem != Problem::ConnectionLost || call.ended - ended <= TIME_TO_HEAR,
            "a client heard too late that lustrumd had gone at {ended}: {call:?}"
        );
    }

    /// Checks every answer from before the latest state.
    pub fn check(&mut self) {
        let Some(latest) = self.states.back().map(|state| state.at) else {
            return;
        };
        let answers: Vec<_> = self
            .waiting
            .extract_if(.., |answered| answered.call.ended <= latest)
            .collect();
        for answered in &answers {
            self.check_amounts(answered);
        }
        let mut compared = 0;
        for answered in &answers {
            let has_same = |state: &&mut State| state.changed_at == answered.freshness.changed_at;
            let Some(state) = self.states.iter_mut().rev().find(has_same) else {
                continue;
            };
            if compared == MOST_COMPARED {
                break;
            }
            if let Some(expected) = state.answer(&answered.request) {
                let answer = without_sync(answered.answer.clone());
                assert!(
                    answer == expected,
                    "a wrong answer to {:?}\n{answer:?}\ninstead of\n{expected:?}",
                    answered.request
                );
                compared += 1;
            }
        }
        self.tally.compared += compared as u32;
    }

    /// A client must find at least what was stored before it asked, and nothing that a kill took back.
    fn check_amounts(&self, answered: &Answered) {
        let Answered {
            call, request, answer, ..
        } = answered;
        let before = self.states.iter().rev().find(|state| state.at < call.began);
        let after = self.states.iter().find(|state| state.at >= call.ended);
        for (what, amount, of) in amounts_in(request, answer) {
            let least = before.map_or(0, |state| of(&state.amounts));
            let most = after.map_or(u64::MAX, |state| of(&state.amounts));
            assert!(
                (least..=most).contains(&amount),
                "{amount} {what} instead of {least} to {most} in the answer to {request:?}: {call:?}"
            );
        }
        for usage in usages_in(answer) {
            self.check_usage(usage, answered);
        }
        if let (Request::Session(request), Answer::Session(session)) = (request, answer) {
            assert_ne!(request.id, UNKNOWN_SESSION);
            assert_eq!(request.id, session.summary.session.id);
        }
        if let Answer::Status(status) = answer {
            assert_eq!(status.storing_failure, None);
        }
    }

    /// A call has all of its tokens or isn't there at all, and all calls have been priced alike.
    fn check_usage(&self, usage: &Usage, answered: &Answered) {
        let calls = calls_in(&usage.tokens);
        assert!(calls.is_some(), "a part of a call in {answered:?}");
        let calls = calls.unwrap_or_default();
        let is_priced = |cost: &Option<u64>| usage.cost.nanodollars == cost.map(|cost| cost * calls);
        assert!(
            calls == 0 || self.costs.iter().any(is_priced),
            "{calls} calls can't cost {:?}, but one of {:?} each",
            usage.cost,
            self.costs
        );
    }
}

fn calls_in(tokens: &Tokens) -> Option<u64> {
    let calls = tokens.input / TOKENS_OF_A_CALL.input;
    let expected = Tokens {
        input: TOKENS_OF_A_CALL.input * calls,
        output: TOKENS_OF_A_CALL.output * calls,
        thinking: tokens.thinking.and(TOKENS_OF_A_CALL.thinking).map(|each| each * calls),
        cache_read: TOKENS_OF_A_CALL.cache_read * calls,
        cache_write_5m: TOKENS_OF_A_CALL.cache_write_5m * calls,
        cache_write_1h: TOKENS_OF_A_CALL.cache_write_1h * calls,
    };
    (*tokens == expected).then_some(calls)
}

fn without_sync(answer: Answer) -> Answer {
    match answer {
        Answer::Session(session) => Answer::Session(Box::new(SessionDetail {
            is_synced: None,
            ..*session
        })),
        answer => answer,
    }
}

type Amount = (&'static str, u64, Box<dyn Fn(&Amounts) -> u64>);

/// Those that can be compared with everything that is stored.
fn amounts_in(request: &Request, answer: &Answer) -> Vec<Amount> {
    let calls = |tokens: &Tokens| tokens.input / TOKENS_OF_A_CALL.input;
    let has_everything = |filter: &Filter| *filter == Filter::new(TIME_ZONE, DateRange::default());
    let of_tools = |report: &ToolReport| -> Vec<Amount> {
        vec![("tool calls", report.total.calls, Box::new(|stored| stored.tool_calls))]
    };
    match (request, answer) {
        (Request::Overview(request), Answer::Overview(overview)) if has_everything(&request.filter) => vec![
            (
                "calls",
                calls(&overview.totals.usage.tokens),
                Box::new(|stored| stored.calls),
            ),
            ("sessions", overview.totals.sessions, Box::new(|stored| stored.sessions)),
        ],
        (Request::Report(request), Answer::Report(report)) if has_everything(&request.filter) => match report {
            Report::Usage(UsageReport { total, .. }) => vec![
                ("calls", calls(&total.usage.tokens), Box::new(|stored| stored.calls)),
                ("sessions", total.sessions, Box::new(|stored| stored.sessions)),
            ],
            Report::Tools(report) => of_tools(report),
        },
        (Request::Sessions(request), Answer::Sessions(page)) if has_everything(&request.filter) => {
            vec![("sessions", page.total, Box::new(|stored| stored.sessions))]
        }
        (Request::Tool(request), Answer::Tool(tool))
            if has_everything(&request.filter) && request.descriptor == DescriptorChoice::Any =>
        {
            let name = request.name.clone();
            vec![(
                "calls of the tool",
                tool.totals.calls,
                Box::new(move |stored| stored.calls_of_tool.get(&name).copied().unwrap_or(0)),
            )]
        }
        (Request::Efficiency(request), Answer::Efficiency(efficiency)) if has_everything(&request.filter) => {
            let buckets = || efficiency.buckets.iter();
            vec![
                (
                    "calls",
                    buckets().map(|bucket| calls(&bucket.tokens)).sum(),
                    Box::new(|stored| stored.calls),
                ),
                (
                    "compactions",
                    buckets().map(|bucket| bucket.compactions).sum(),
                    Box::new(|stored| stored.compactions),
                ),
            ]
        }
        (Request::Session(request), Answer::Session(session)) => {
            let id = request.id.clone();
            vec![(
                "calls of the session",
                calls(&session.summary.usage.tokens),
                Box::new(move |stored| stored.calls_of_session.get(&id).copied().unwrap_or(0)),
            )]
        }
        _ => Vec::new(),
    }
}

fn usages_in(answer: &Answer) -> Vec<&Usage> {
    match answer {
        Answer::Overview(overview) => {
            let rows = [&overview.by_project, &overview.by_model, &overview.by_subagent];
            let rows = rows.into_iter().flatten().map(|row| &row.usage);
            rows.chain([&overview.totals.usage]).collect()
        }
        Answer::Report(Report::Usage(report)) => {
            let rows = report.rows.iter().map(|row| &row.totals.usage);
            rows.chain([&report.total.usage]).collect()
        }
        Answer::Sessions(page) => page.rows.iter().map(|row| &row.usage).collect(),
        Answer::Session(session) => {
            let threads = session.threads.iter().map(|thread| &thread.usage);
            threads.chain([&session.summary.usage]).collect()
        }
        _ => Vec::new(),
    }
}
