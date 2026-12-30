//! Transcripts of made-up sessions, as Claude Code writes them.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use jiff::Timestamp as Moment;
use lustrum_model::Timestamp;

use crate::{
    error::Error,
    fixtures::{
        AGENT, Main, OpenSession, SESSION, Subagent, Writer, agent_metadata, async_agent, at, described_calls, title,
        tool_use, uuid,
    },
};

const SUBAGENTS: u32 = 30;
/// The last ones, which are still at work when the sessions go on. All others have finished.
const SUBAGENTS_AT_WORK: u32 = 2;
/// Of the calls of a session, one in so many is made by each subagent.
const SHARE_OF_A_SUBAGENT: u32 = 50;
const TIME_BETWEEN_CALLS: Timestamp = 4_000;
const TIME_BETWEEN_CALLS_OF_A_SUBAGENT: Timestamp = 2_500;
const LENGTH_OF_A_CALL: Timestamp = 1_000;

/// The main thread is one of them.
pub const THREADS_AT_WORK: u32 = 1 + SUBAGENTS_AT_WORK;
/// Of every reply that the fixtures write, and each has one call.
pub const TOKENS_OF_A_CALL: u64 = 12 + 340 + 5_600 + 78 + 900;

/// With fewer calls, a session can't start all of its subagents.
pub const FEWEST_CALLS: u32 = SUBAGENTS * 5;

struct Transcript {
    path: PathBuf,
    writer: Writer,
    session: String,
    agent: String,
    /// Part of every ID in it.
    mark: String,
    records: u32,
    calls: u32,
}

/// A session with a history, whose threads at work take turns when it goes on.
pub struct Session {
    pub id: String,
    pub began_at: Timestamp,
    at_work: Vec<Transcript>,
    /// The call that was made last and has no result yet, with the thread that made it.
    open: Option<(usize, String)>,
    next: usize,
}

/// What a session has written.
pub struct Written {
    pub call: String,
    pub is_result: bool,
}

impl Session {
    /// Ends its history at `now`.
    pub fn write(project: &Path, number: u32, calls: u32, now: Timestamp) -> Result<Self, Error> {
        let mark = |thread: u32| format!("{:08x}", 0xab00_0000 + number * 0x100 + thread);
        let id = SESSION.replace("5e550000", &mark(0));
        let folder = project.join(&id).join("subagents");
        fs::create_dir_all(&folder)?;
        let mut main = Transcript {
            path: project.join(format!("{id}.jsonl")),
            writer: Main,
            session: id.clone(),
            agent: String::new(),
            mark: mark(0),
            records: 0,
            calls: 0,
        };

        let calls_of_a_subagent = calls / SHARE_OF_A_SUBAGENT;
        let calls_of_main = calls - SUBAGENTS * calls_of_a_subagent;
        let calls_between_subagents = calls_of_main / SUBAGENTS;
        let began_at = now - i64::from(calls_of_main) * TIME_BETWEEN_CALLS;
        let mut at_work = Vec::new();
        let mut history = main.record(began_at, |writer, second| writer.prompt(second, "p1"));
        history += &main.record(began_at, |_, _| title(&format!("Pears {number}")));
        for call in 0..calls_of_main {
            let called_at = began_at + i64::from(call) * TIME_BETWEEN_CALLS;
            let subagent = call / calls_between_subagents;
            if call % calls_between_subagents > 0 || subagent >= SUBAGENTS {
                history += &main.call_with_result(called_at);
                continue;
            }
            let mark = mark(subagent + 1);
            let agent = format!("a{mark}{mark}");
            let mut transcript = Transcript {
                path: folder.join(format!("agent-{agent}.jsonl")),
                writer: Subagent,
                session: id.clone(),
                agent: agent.clone(),
                mark,
                records: 0,
                calls: 0,
            };
            let (line, spawning) = main.call(called_at, "Agent");
            history += &line;
            history += &main.record(called_at + 1, |writer, second| {
                writer.spawn_result(second, "p1", &spawning, &async_agent(&agent))
            });
            let metadata = agent_metadata().replace("toolu_spawn", &spawning);
            fs::write(transcript.path.with_extension("meta.json"), metadata)?;
            let is_at_work = subagent >= SUBAGENTS - SUBAGENTS_AT_WORK;
            let length = i64::from(calls_of_a_subagent) * TIME_BETWEEN_CALLS_OF_A_SUBAGENT;
            // One that is at work was so until now.
            let starts_at = if is_at_work { now - length } else { called_at };
            let starts_at = starts_at.max(called_at + 2);
            let work = transcript.work_of_a_subagent(starts_at, calls_of_a_subagent, is_at_work, now);
            fs::write(&transcript.path, work)?;
            if is_at_work {
                at_work.push(transcript);
            }
        }
        fs::write(&main.path, history)?;

        at_work.insert(0, main);
        Ok(Self {
            id,
            began_at,
            at_work,
            open: None,
            next: 0,
        })
    }

    /// The file that Claude Code keeps for the process that has it open.
    pub fn file_of(&self, process: u32) -> (String, String) {
        let open = OpenSession {
            process,
            session: &self.id,
            status: "busy",
            started_at: self.began_at,
            // Then this machine is assumed.
            domain: "",
        };
        (open.path(), open.json())
    }

    /// Writes one record, which is a call or the result of the one before. `before_writing` hears of it first.
    pub fn go_on(&mut self, now: Timestamp, before_writing: impl FnOnce(Written)) -> Result<(), Error> {
        let open = self.open.take();
        let is_result = open.is_some();
        let index = open.as_ref().map_or(self.next, |(thread, _)| *thread);
        let threads = self.at_work.len();
        let transcript = self
            .at_work
            .get_mut(index)
            .ok_or(Error::Unexpected("a session has nobody at work"))?;
        let (line, call) = match open {
            Some((_, call)) => (transcript.result(now, &call), call),
            None => transcript.call(now, "Bash"),
        };
        if is_result {
            self.next = (index + 1) % threads;
        } else {
            self.open = Some((index, call.clone()));
        }
        before_writing(Written { call, is_result });
        // Closed each time, because Windows doesn't say that a file has grown while it is open.
        let mut file = OpenOptions::new().append(true).open(&transcript.path)?;
        Ok(file.write_all(line.as_bytes())?)
    }
}

impl Transcript {
    fn work_of_a_subagent(&mut self, began_at: Timestamp, calls: u32, is_at_work: bool, now: Timestamp) -> String {
        let mut lines = self.record(began_at, |writer, second| writer.prompt(second, "p1"));
        for call in 0..calls {
            let called_at = began_at + i64::from(call) * TIME_BETWEEN_CALLS_OF_A_SUBAGENT;
            let called_at = called_at.min(now - LENGTH_OF_A_CALL);
            if is_at_work || call + 1 < calls {
                lines += &self.call_with_result(called_at);
                continue;
            }
            let (line, last) = self.call(called_at, "Bash");
            lines += &line;
            lines += &self.record(called_at + LENGTH_OF_A_CALL, |writer, second| {
                writer.last_result(second, "p1", &last)
            });
        }
        lines
    }

    fn call_with_result(&mut self, called_at: Timestamp) -> String {
        let (line, call) = self.call(called_at, "Bash");
        line + &self.result(called_at + LENGTH_OF_A_CALL, &call)
    }

    fn call(&mut self, called_at: Timestamp, tool: &str) -> (String, String) {
        let (message, call) = (
            format!("msg_{}_{}", self.mark, self.calls),
            format!("toolu_{}_{}", self.mark, self.calls),
        );
        self.calls += 1;
        let inputs = described_calls();
        let input = inputs.iter().find(|(name, _)| *name == tool);
        let block = tool_use(&call, tool, input.map_or("{}", |(_, input)| input));
        let line = self.record(called_at, |writer, second| writer.reply(second, &message, &block));
        (line, call)
    }

    fn result(&mut self, ended_at: Timestamp, call: &str) -> String {
        self.record(ended_at, |writer, second| writer.shell_result(second, "p1", call))
    }

    /// The fixtures play on a day of their own, so each gets a second of it that is replaced by the real time.
    fn record(&mut self, occurred_at: Timestamp, record: impl FnOnce(Writer, u32) -> String) -> String {
        let second = self.records;
        self.records += 1;
        let line = record(self.writer, second);
        let time = Moment::from_millisecond(occurred_at).unwrap_or_default();
        let uuids = uuid(0).replace("000000000000", "");
        let line = line.replace(&at(second), &format!("{time:.3}"));
        let line = line.replace(SESSION, &self.session).replace(AGENT, &self.agent);
        line.replace(&uuids, &uuids.replacen("00000000", &self.mark, 1)) + "\n"
    }
}
