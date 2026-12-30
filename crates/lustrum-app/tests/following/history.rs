//! A made-up history in which it is known by hand what belongs to a number.

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use lustrum_model::{
    Batch, Location, Message, ModelCall, ModelCallKind, Outcome, Positions, Price, Project, ProjectKey, Session,
    SessionKey, Source, SourceMode, SourceState, Thread, ThreadId, ThreadKey, TokenRates, Tokens, Tool, ToolCall,
    ToolKind, ToolResult, ToolStart, Turn,
};

const AGENT: &str = "claude-code";
const LONDON: &str = "Europe/London";
const UNPRICED: &str = "model-new";
const SOURCE: &str = "home";
const CENT: u64 = 10_000_000;
const MILLION: u64 = 1_000_000;
const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;

/// A message, with the call that it made if it made one.
///
/// Each of a session has twice the input of the one before. So a sum of input tokens says which of them are in it.
#[derive(Debug, Clone)]
pub struct Said {
    pub session: String,
    pub project: Option<String>,
    /// `None` for the main thread, and otherwise the type of the subagent, which needn't be known.
    pub subagent: Option<Option<String>>,
    pub at: i64,
    pub branch: Option<String>,
    pub model: Option<String>,
    /// Each costs a cent if the model has a price.
    pub input: u64,
    /// These cost nothing.
    pub cache_read: u64,
    pub call: Option<Call>,
}

#[derive(Debug, Clone)]
pub struct Call {
    pub file: String,
    pub started_at: i64,
    pub ended_at: i64,
}

impl Said {
    pub fn local(&self) -> DateTime {
        let zone = TimeZone::get(LONDON).unwrap();
        zone.to_datetime(Timestamp::from_millisecond(self.at).unwrap())
    }

    pub fn is_on(&self, day: &str) -> bool {
        self.local().date() == day.parse().unwrap()
    }

    pub fn has_price(&self) -> bool {
        self.model.as_deref().is_some_and(|model| model != UNPRICED)
    }

    pub fn tokens(&self) -> u64 {
        self.input + self.cache_read
    }

    pub fn nanodollars(&self) -> u64 {
        if self.has_price() { self.input * CENT } else { 0 }
    }

    fn thread(&self) -> ThreadKey {
        ThreadKey {
            session: self.session.clone(),
            thread: match &self.subagent {
                None => ThreadId::Main,
                Some(kind) => ThreadId::Subagent(format!("agent-{}", kind.as_deref().unwrap_or("x"))),
            },
        }
    }
}

struct Writer {
    session: String,
    project: Option<String>,
    /// The input of the next message.
    input: u64,
    said: Vec<Said>,
}

impl Writer {
    fn new(session: &str, project: Option<&str>, input: u64) -> Self {
        Self {
            session: session.to_owned(),
            project: project.map(str::to_owned),
            input,
            said: Vec::new(),
        }
    }

    /// On `main`, by the main thread, with a call of a minute.
    fn say(mut self, at: &str, model: &str, change: impl FnOnce(&mut Said)) -> Self {
        let at = at.parse::<Timestamp>().unwrap().as_millisecond();
        let mut said = Said {
            session: self.session.clone(),
            project: self.project.clone(),
            subagent: None,
            at,
            branch: Some("main".to_owned()),
            model: Some(model.to_owned()),
            input: self.input,
            cache_read: self.input * if model == "model-1" { 3 } else { 9 },
            call: Some(Call {
                file: format!("src/{}_{}.rs", self.session, self.said.len()),
                started_at: at + 10 * SECOND,
                ended_at: at + 10 * SECOND + MINUTE,
            }),
        };
        change(&mut said);
        self.input *= 2;
        self.said.push(said);
        self
    }
}

fn none(_: &mut Said) {}

/// Nine sessions of a day, each with a project, a model and a type of subagent of its own.
fn small<'a>(day: &'a str, prefix: &'a str) -> impl Iterator<Item = Writer> + 'a {
    (1_u64..10).map(move |number| {
        let at = |minute: u64| format!("{day}T{:02}:{:02}Z", 8 + number / 4, 10 + number % 4 * 10 + minute);
        let model = format!("model-{number}");
        let project = format!("cove-{number}");
        Writer::new(&format!("{prefix}small-{number}"), Some(&project), 20 - number)
            .say(&at(0), &model, none)
            .say(&at(4), &model, |said| {
                said.subagent = Some(Some(format!("type-{number}")));
            })
    })
}

/// A session with nine branches, and then with none that is known.
fn branches(day: &str, session: &str, project: &str, model: &str) -> Writer {
    (0_u64..10).fold(Writer::new(session, Some(project), 1), |writer, number| {
        writer.say(&format!("{day}T10:{:02}Z", number * 5), model, |said| {
            said.branch = (number < 9).then(|| format!("branch-{number}"));
        })
    })
}

fn not_known(day: &str, session: &str, input: u64) -> Writer {
    Writer::new(session, None, input)
        .say(&format!("{day}T10:00Z"), "model-2", |said| said.model = None)
        .say(&format!("{day}T10:05Z"), UNPRICED, |said| said.branch = None)
        .say(&format!("{day}T10:10Z"), "model-3", |said| said.subagent = Some(None))
}

/// Everything is in UTC here, which London is an hour ahead of until 25 October 2026.
pub fn history() -> Vec<Said> {
    let lantern = |session, input| Writer::new(session, Some("lantern"), input);
    let in_period = [
        branches("2026-12-28", "branches", "tidewater", "model-1"),
        lantern("before-the-period", 3)
            .say("2026-11-29T23:50Z", "model-2", none)
            .say("2026-11-30T00:05Z", "model-2", none),
        lantern("over-midnight", 5)
            .say("2026-12-27T23:50Z", "model-2", none)
            .say("2026-12-28T00:10Z", "model-2", none),
        not_known("2026-12-26", "not-known", 5),
        lantern("without-a-price", 12).say("2026-12-24T12:00Z", UNPRICED, none),
        lantern("only-talk", 11).say("2026-12-26T12:00Z", "model-4", |said| said.call = None),
        // At work for the whole hour from 15:00, in which no message starts.
        lantern("long-build", 13)
            .say("2026-12-22T14:50Z", "model-2", |said| {
                if let Some(call) = &mut said.call {
                    call.ended_at = call.started_at + 75 * MINUTE;
                }
            })
            .say("2026-12-22T16:06Z", "model-2", none),
    ];
    // Each has something in common with what is followed, so that a filter which forgets a condition lets it through.
    let decoys = [
        lantern("other-hours-and-weekdays", 7)
            .say("2026-12-18T01:10Z", "model-2", none)
            .say("2026-12-19T15:30Z", "model-2", none)
            .say("2026-12-20T10:00Z", "model-2", none)
            .say("2026-12-21T23:30Z", "model-2", none)
            .say("2026-12-23T15:30Z", "model-2", none),
        branches("2026-12-17", "same-branches", "lantern", "model-2"),
        branches("2026-11-10", "earlier-branches", "tidewater", "model-1"),
        not_known("2026-11-10", "earlier-not-known", 5),
        not_known("2026-12-27", "later-not-known", 1),
        lantern("earlier-in-october", 23).say("2026-10-20T00:10Z", "model-2", none),
    ];
    let at_once = [
        // Half a minute after another session began, and long after both had ended.
        lantern("beside-another", 14).say("2026-12-23T15:30:30Z", "model-2", none),
        lantern("later-that-day", 15).say("2026-12-23T17:00Z", "model-2", none),
    ];
    let clocks_change = [
        lantern("before-the-clocks-change", 17).say("2026-10-25T00:30Z", "model-2", none),
        lantern("after-the-clocks-change", 19)
            .say("2026-10-25T01:30Z", "model-2", none)
            .say("2026-10-25T02:10Z", "model-2", none),
    ];
    let small = small("2026-12-29", "").chain(small("2026-11-10", "earlier-"));
    let writers = small.chain(in_period).chain(decoys).chain(at_once).chain(clocks_change);
    writers.flat_map(|writer| writer.said).collect()
}

pub fn session_key(session: &str) -> SessionKey {
    SessionKey {
        agent_type: AGENT.to_owned(),
        id: session.to_owned(),
    }
}

pub fn project_key(name: &str) -> ProjectKey {
    ProjectKey {
        root_path: project(name).root_path,
        host: None,
    }
}

pub fn project(name: &str) -> Project {
    Project {
        root_path: format!("/home/sam/{name}"),
        host: None,
        display_name: name.to_owned(),
    }
}

pub fn source() -> Source {
    Source {
        name: SOURCE.to_owned(),
        path: "/home/sam/.claude".to_owned(),
        agent_type: AGENT.to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Online,
    }
}

pub fn price(model: &str, rates: TokenRates) -> Price {
    Price {
        model: model.to_owned(),
        starts_at: 0,
        rates,
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: Default::default(),
        inference_region_multipliers: Default::default(),
    }
}

pub fn prices(history: &[Said]) -> Vec<Price> {
    let mut models: Vec<_> = history.iter().filter(|said| said.has_price()).collect();
    models.sort_by_key(|said| &said.model);
    models.dedup_by_key(|said| &said.model);
    let rates = TokenRates {
        input: CENT * MILLION,
        output: 0,
        cache_read: Some(0),
        cache_write_5m: None,
        cache_write_1h: None,
    };
    models
        .into_iter()
        .map(|said| price(said.model.as_deref().unwrap(), rates))
        .collect()
}

/// What a collector makes of the transcripts of each session.
pub fn batches(history: &[Said]) -> Vec<Batch> {
    history
        .chunk_by(|one, other| one.session == other.session)
        .map(batch)
        .collect()
}

/// Of a session of its own, with one turn that began with it.
pub fn batch_of(session: &str, project: Option<Project>, messages: u64, [first, last]: [i64; 2]) -> Batch {
    Batch {
        source: SOURCE.to_owned(),
        item: session.to_owned(),
        parser_version: 1,
        checkpoint: vec![1],
        sessions: vec![Session {
            id: session.to_owned(),
            holds_main_thread: true,
            last_position: messages,
            first_event_at: Some(first),
            last_event_at: Some(last),
            project,
            guessed_project: None,
            start_directory: None,
            entrypoint: Some("cli".to_owned()),
            title: Some(session.to_owned()),
            client_version: Some("2.1.354".to_owned()),
        }],
        turns: vec![Turn {
            thread: ThreadKey {
                session: session.to_owned(),
                thread: ThreadId::Main,
            },
            id: turn_of(session),
            started_at: Some(first),
            started_by: None,
        }],
        ..Batch::default()
    }
}

fn turn_of(session: &str) -> String {
    format!("{session}-turn")
}

pub fn location(directory: String, branch: Option<String>) -> Location {
    Location {
        host: None,
        directory,
        branch,
        worktree: None,
        guessed_worktree: None,
    }
}

/// A message of a session, with its one model call and the tool calls that it made.
pub fn message_of(
    thread: ThreadKey,
    position: u64,
    at: i64,
    location: Location,
    model: Option<String>,
    tokens: Tokens,
    tool_calls: Vec<ToolCall>,
) -> Message {
    Message {
        id: format!("{}-{position}", thread.session),
        positions: Positions {
            first: position,
            last: position,
        },
        occurred_at: at,
        ended_at: at + 10 * SECOND,
        turn: (thread.thread == ThreadId::Main).then(|| turn_of(&thread.session)),
        thread,
        location: Some(location),
        stop_reason: None,
        skill: None,
        effort: None,
        context_tokens: Some(tokens.input + tokens.cache_read + tokens.cache_write_5m),
        model_calls: vec![ModelCall {
            kind: ModelCallKind::Message,
            model,
            speed: None,
            inference_region: None,
            web_searches: 0,
            tokens,
        }],
        tool_calls,
    }
}

fn batch(said: &[Said]) -> Batch {
    let first = &said[0];
    let subagents = said.iter().filter(|said| said.subagent.is_some());
    let last_event_at = said
        .iter()
        .map(|said| said.call.as_ref().map_or(said.at, |call| call.ended_at));
    let calls = said.iter().filter_map(|said| said.call.as_ref());
    let span = [first.at, last_event_at.max().unwrap()];
    let project = first.project.as_deref().map(project);
    Batch {
        threads: subagents
            .map(|said| Thread {
                key: said.thread(),
                subagent_type: said.subagent.clone().flatten(),
                model: None,
                effort: None,
                depth: Some(1),
                parent: Some(ThreadId::Main),
                spawning_tool_call: None,
            })
            .collect(),
        messages: said.iter().zip(0..).map(|(said, at)| message(said, at)).collect(),
        tool_starts: calls
            .clone()
            .map(|call| ToolStart {
                tool_call: call.file.clone(),
                started_at: call.started_at,
            })
            .collect(),
        tool_results: calls
            .map(|call| ToolResult {
                tool_call: call.file.clone(),
                ended_at: call.ended_at,
                outcome: Outcome::Succeeded,
                result_bytes: Some(2_000),
            })
            .collect(),
        ..batch_of(&first.session, project, said.len() as u64, span)
    }
}

fn message(said: &Said, position: u64) -> Message {
    let directory = said
        .project
        .as_deref()
        .map_or("/tmp".to_owned(), |name| project(name).root_path);
    let tokens = Tokens {
        input: said.input,
        cache_read: said.cache_read,
        ..Tokens::default()
    };
    let calls = said.call.iter().map(|call| tool_call(call, position)).collect();
    let (branch, model) = (said.branch.clone(), said.model.clone());
    message_of(
        said.thread(),
        position,
        said.at,
        location(directory, branch),
        model,
        tokens,
        calls,
    )
}

fn tool_call(call: &Call, position: u64) -> ToolCall {
    ToolCall {
        id: call.file.clone(),
        position,
        called_at: call.started_at,
        tool: Tool {
            name: "Read".to_owned(),
            kind: ToolKind::FileRead,
            mcp_server: None,
        },
        descriptor: Some(call.file.clone()),
        input_bytes: Some(80),
    }
}
