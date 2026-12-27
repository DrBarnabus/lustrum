//! Made-up sessions that keep changing on disk, as if Claude Code were running.

use std::{collections::BTreeSet, iter, mem, ops::Range};

use crate::{
    fixtures::{
        AGENT, CONTENT, Main, SESSION, Subagent, Writer, agent_metadata, compaction_sent, cost_state, request_aborted,
        request_answer, request_prompt, request_sent, shell_input, text, title, tool_use, turn_duration, usage,
    },
    random::Random,
    support::Claude,
};

/// The fixtures play within one hour.
const MOST_TURNS: u32 = 700;
/// With more events than are told of a running session.
const TURNS_OF_THE_FIRST: u32 = 110;
const SECONDS_IN_A_TURN: u32 = 5;
/// What every mark starts with, and nothing else in the fixtures.
pub const MARK_START: &str = "ab0";
pub const MARK_LENGTH: usize = 8;
const FIRST_MARK: u32 = 0xab00_0000;
/// How many marks each folder has for itself.
const MARKS_IN_A_FOLDER: u32 = 0x1_0000;
/// What follows the first group in the ID of every record.
const UUID_END: &str = "-0000-4000-8000-";

struct Transcript {
    path: String,
    /// `None` for the log of what the client asked for itself.
    writer: Option<Writer>,
    session: String,
    agent: String,
    /// Part of every ID in the file, and different each time that the file is replaced.
    mark: String,
    turns: u32,
    /// What is still missing from the last line.
    rest: String,
}

struct Session {
    main: Transcript,
    client_requests: Option<Transcript>,
    subagents: Vec<Transcript>,
    /// Metadata that hasn't been written yet.
    late_metadata: Option<(String, String)>,
}

pub struct Sessions {
    pub claude: Claude,
    random: Random,
    /// The first one always stays as it is, apart from growing.
    sessions: Vec<Session>,
    /// What only files that no longer exist could tell mentions one of these.
    pub vanished: BTreeSet<String>,
    /// The marks of each session that was deleted, starting with its own.
    pub deleted: Vec<Vec<String>>,
    /// Those that have been given out.
    marks: Range<u32>,
    pub changes: u32,
}

impl Sessions {
    /// Every folder that is collected into one database needs another number.
    pub fn new(claude: Claude, folder: u32, random: Random, count: u32, turns: u32) -> Self {
        let first_mark = FIRST_MARK + folder * MARKS_IN_A_FOLDER;
        let mut sessions = Self {
            claude,
            random,
            sessions: Vec::new(),
            vanished: BTreeSet::new(),
            deleted: Vec::new(),
            marks: first_mark..first_mark,
            changes: 0,
        };
        for number in 0..count {
            sessions.add_session(if number == 0 { TURNS_OF_THE_FIRST } else { turns });
            if number % 3 == 0 {
                sessions.add_subagent(number as usize, turns);
            }
            if number % 2 == 0 {
                sessions.add_client_requests(number as usize, turns);
            }
        }
        sessions
    }

    /// Whether it is, or was, in this folder.
    pub fn has_given(&self, mark: &str) -> bool {
        u32::from_str_radix(mark, 16).is_ok_and(|mark| self.marks.contains(&mark))
    }

    pub fn files(&self) -> usize {
        let files = |session: &Session| 1 + session.client_requests.iter().len() + session.subagents.len();
        self.sessions.iter().map(files).sum()
    }

    pub fn first(&self) -> String {
        self.sessions[0].main.session.clone()
    }

    pub fn any(&mut self) -> String {
        let session = self.random.below(self.sessions.len() as u64) as usize;
        self.sessions[session].main.session.clone()
    }

    /// Does nothing if the session was deleted.
    pub fn go_on(&mut self, session: &str, turns: u32) {
        let mut sessions = self.sessions.iter_mut().map(|session| &mut session.main);
        if let Some(main) = sessions.find(|main| main.session == session && main.turns < MOST_TURNS) {
            let new = mem::take(&mut main.rest) + &main.next_turns(turns);
            self.claude.append(&main.path, new);
            self.changes += 1;
        }
    }

    pub fn change(&mut self) {
        self.changes += 1;
        let session = self.random.below(self.sessions.len() as u64) as usize;
        let is_first = session == 0;
        match self.random.below(100) {
            0..10 => self.add_session(3),
            10..17 => self.add_subagent(session, 3),
            17..20 => self.add_client_requests(session, 3),
            20..30 => self.replace(session),
            30..36 if !is_first => self.delete(session),
            _ => self.grow(session),
        }
    }

    /// Completes every line and writes what is still missing.
    pub fn settle(&mut self) {
        for session in &mut self.sessions {
            for transcript in session.transcripts() {
                self.claude.append(&transcript.path, mem::take(&mut transcript.rest));
            }
            if let Some((path, metadata)) = session.late_metadata.take() {
                self.claude.write(&path, metadata);
            }
        }
    }

    fn mark(&mut self) -> String {
        let mark = format!("{:08x}", self.marks.end);
        self.marks.end += 1;
        mark
    }

    fn add_session(&mut self, turns: u32) {
        let session = SESSION.replace(&SESSION[..MARK_LENGTH], &self.mark());
        let mut main = Transcript {
            path: format!("projects/C--dev-orchard/{session}.jsonl"),
            writer: Some(Main),
            session,
            agent: String::new(),
            mark: self.mark(),
            turns: 0,
            rest: String::new(),
        };
        self.claude.write(&main.path.clone(), main.next_turns(turns));
        self.sessions.push(Session {
            main,
            client_requests: None,
            subagents: Vec::new(),
            late_metadata: None,
        });
    }

    /// Does nothing if the session has some already.
    fn add_client_requests(&mut self, session: usize, turns: u32) {
        let mark = self.mark();
        let session = &mut self.sessions[session];
        if session.client_requests.is_some() {
            return;
        }
        let folder = session.main.path.replace(".jsonl", "/subagents/model-calls");
        let mut log = Transcript {
            path: format!("{folder}/calls.jsonl.record"),
            writer: None,
            session: session.main.session.clone(),
            // The subagent that some of its compactions belong to.
            agent: format!("a{mark}{mark}"),
            mark,
            turns: 0,
            rest: String::new(),
        };
        self.claude.write(&log.path.clone(), log.next_turns(turns));
        session.client_requests = Some(log);
    }

    fn add_subagent(&mut self, session: usize, turns: u32) {
        let mark = self.mark();
        let session = &mut self.sessions[session];
        let folder = session.main.path.replace(".jsonl", "/subagents");
        let agent = format!("a{mark}{mark}");
        let mut subagent = Transcript {
            path: format!("{folder}/agent-{agent}.jsonl"),
            writer: Some(Subagent),
            session: session.main.session.clone(),
            agent,
            mark,
            turns: 0,
            rest: String::new(),
        };
        let call = format!("toolu_{}", subagent.agent);
        let spawning = session.main.spawn(&call);
        self.claude.append(&session.main.path, spawning);
        self.claude.write(&subagent.path.clone(), subagent.next_turns(turns));
        let metadata = (
            subagent.path.replace(".jsonl", ".meta.json"),
            agent_metadata().replace("toolu_spawn", &call),
        );
        if let Some((path, metadata)) = session.late_metadata.replace(metadata) {
            self.claude.write(&path, metadata);
        }
        session.subagents.push(subagent);
    }

    fn grow(&mut self, session: usize) {
        let which = self.random.below(4) as usize;
        let session = &mut self.sessions[session];
        let mut transcripts: Vec<_> = session.transcripts().collect();
        let which = which % transcripts.len();
        let transcript = &mut transcripts[which];
        if transcript.turns >= MOST_TURNS {
            return;
        }
        let mut new = mem::take(&mut transcript.rest) + &transcript.next_turns(1);
        // Often in the middle of a line, or even of a character.
        let cut = new.len() - self.random.below(400).min(new.len() as u64 - 1) as usize;
        let cut = new.floor_char_boundary(cut);
        transcript.rest = new.split_off(cut);
        self.claude.append(&transcript.path, new);
    }

    /// Leaves the main thread of a session with subagents alone, because it names them.
    fn replace(&mut self, session: usize) {
        let mark = self.mark();
        let turns = 1 + self.random.below(40) as u32;
        let is_first = session == 0;
        let picks_requests = self.random.below(2) == 0;
        let session = &mut self.sessions[session];
        let transcript = match (&mut session.client_requests, session.subagents.last_mut()) {
            (Some(log), _) if picks_requests => log,
            (_, Some(subagent)) => subagent,
            _ if is_first => return,
            _ => &mut session.main,
        };
        self.vanished.insert(mem::replace(&mut transcript.mark, mark));
        transcript.turns = 0;
        transcript.rest.clear();
        let new = transcript.next_turns(turns);
        self.claude.write(&transcript.path, new);
    }

    fn delete(&mut self, session: usize) {
        let mut session = self.sessions.swap_remove(session);
        let folder = session.main.path.replace(".jsonl", "");
        self.claude.remove(&session.main.path);
        if session.client_requests.is_some() || !session.subagents.is_empty() {
            self.claude.remove(&folder);
        }
        let id = session.main.session[..MARK_LENGTH].to_owned();
        let marks = session.transcripts().map(|transcript| transcript.mark.clone());
        let marks: Vec<_> = iter::once(id).chain(marks).collect();
        self.vanished.extend(marks.iter().cloned());
        self.deleted.push(marks);
    }
}

impl Session {
    fn transcripts(&mut self) -> impl Iterator<Item = &mut Transcript> {
        let logs = iter::once(&mut self.main).chain(&mut self.client_requests);
        logs.chain(&mut self.subagents)
    }
}

impl Transcript {
    fn next_turns(&mut self, count: u32) -> String {
        (0..count).map(|_| self.next_turn()).collect()
    }

    fn next_turn(&mut self) -> String {
        let (mark, turn) = (&self.mark, self.turns);
        self.turns += 1;
        let second = turn * SECONDS_IN_A_TURN;
        let Some(writer) = self.writer else {
            return self.written(&next_client_request(mark, turn, second));
        };
        let prompt = format!("prompt_{mark}_{turn}");
        let message = format!("msg_{mark}_{turn}");
        let call = format!("toolu_{mark}_{turn}");
        let mut lines = vec![
            writer.prompt(second, &prompt),
            writer.reply(second + 1, &message, &text()),
            writer.reply(second + 2, &message, &tool_use(&call, "Bash", &shell_input())),
            writer.shell_result(second + 3, &prompt, &call),
        ];
        match turn % 10 {
            1 => lines.push(unknown_record()),
            5 => lines.push(cut_off(&writer.prompt(second + 4, &prompt))),
            _ => {}
        }
        if writer == Main {
            lines.push(turn_duration(second + 4, 3_000));
            match turn % 10 {
                2 => lines.push(title(&format!("Pears {mark} {turn}"))),
                4 => lines.push(cost_state().replace("-9\"", &format!("-{mark}\""))),
                6 => lines.push(writer.compaction(second + 4)),
                _ => {}
            }
        }
        self.written(&lines)
    }

    /// Only for a main thread.
    fn spawn(&mut self, call: &str) -> String {
        let second = self.turns * SECONDS_IN_A_TURN;
        self.turns += 1;
        let prompt = format!("prompt_{}_{call}", self.mark);
        let message = format!("msg_{}_{call}", self.mark);
        let lines = [
            Main.prompt(second, &prompt),
            Main.reply(second + 1, &message, &tool_use(call, "Agent", &shell_input())),
        ];
        mem::take(&mut self.rest) + &self.written(&lines)
    }

    fn written(&self, lines: &[String]) -> String {
        let mark = format!("{}{UUID_END}", self.mark);
        lines
            .iter()
            .map(|line| {
                let line = line.replace(SESSION, &self.session).replace(AGENT, &self.agent);
                line.replace(&format!("00000000{UUID_END}"), &mark) + "\n"
            })
            .collect()
    }
}

/// Of a type that the parser doesn't know, so it is skipped and counted.
fn unknown_record() -> String {
    format!(r#"{{"type":"fruit-basket","content":"{CONTENT}"}}"#)
}

/// As if the client had been killed while it wrote the line, and had carried on in a new one.
fn cut_off(line: &str) -> String {
    line[..line.floor_char_boundary(line.len() / 2)].to_owned()
}

/// Each is answered or aborted only after the next one has started.
fn next_client_request(mark: &str, turn: u32, second: u32) -> Vec<String> {
    let source = |turn: u32| ["compact", "WebFetch", "WebSearch"][turn as usize % 3];
    let sent = match turn % 6 {
        0 => compaction_sent(second, &[None]),
        _ => request_sent(second, source(turn)),
    };
    let mut lines = vec![
        sent,
        request_prompt(second + 1, second, &format!("prompt_{mark}_{turn}")),
    ];
    if let Some(turn) = turn.checked_sub(1) {
        let prompt = turn * SECONDS_IN_A_TURN + 1;
        let request = format!("req_{mark}_{turn}");
        lines.push(match turn % 8 {
            5 => request_aborted(second + 2, prompt, source(turn)),
            _ => {
                let usage = usage(12, 340, 5_600, 78, 900, 150);
                request_answer(second + 2, prompt, source(turn), &request, &usage)
            }
        });
    }
    lines
}
