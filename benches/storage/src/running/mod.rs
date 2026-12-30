//! How soon a client hears of what happens in running sessions, from the real `lustrumd` and made-up transcripts.

pub mod transcripts;

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::Path,
    process::Command,
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use jiff::Timestamp as Moment;
use lustrum_model::{
    CLAUDE_CODE, LiveEventKind, LivePicture, LiveUpdate, Source, SourceMode, SourceState, Timestamp, ToolCallDetail,
};
use lustrum_protocol::{Client, Live, stop_service};

use crate::{
    Programs,
    dataset::Scratch,
    error::Error,
    interruption::Interruption,
    lustrumd::{Running, configuration, connect, state_folder, stop_service_left_in},
    machine,
    memory::processor_time_of,
    output::{TIMING_COLUMNS, Timings, print_table},
};
use transcripts::{FEWEST_CALLS, Session, THREADS_AT_WORK};

pub const HOLD_MODE: &str = "hold-session";

const SESSIONS: u32 = 10;
/// Each session writes once a second, and they take turns.
const TIME_BETWEEN_RECORDS: Duration = Duration::from_millis(1_000 / SESSIONS as u64);
const TIME_BETWEEN_LOOKS: Duration = Duration::from_millis(100);
const TIME_TO_SETTLE: Duration = Duration::from_secs(5);
const LONGEST_WAIT: Duration = Duration::from_mins(2);
const LATE: Duration = Duration::from_secs(1);

/// What a client was told, and when.
pub type Told = Receiver<(Instant, LiveUpdate)>;

struct Measured {
    calls: Timings,
    results: Timings,
    /// Of the service, while the sessions went on.
    processor_time: Duration,
    elapsed: Duration,
}

/// Stands in for a process of Claude Code, until whoever started it has gone.
pub fn hold_session() -> Result<(), Error> {
    io::copy(&mut io::stdin(), &mut io::sink())?;
    Ok(())
}

pub fn run(programs: &Programs, seconds: u32, calls: u32) -> Result<(), Error> {
    let calls = calls.max(FEWEST_CALLS);
    let interruption = Interruption::by_signal()?;
    let folder = programs.files().join("running");
    let home = folder.join("home");
    stop_service_left_in(&home)?;
    let _scratch = Scratch::new(folder)?;
    let measured = measure(&programs.lustrumd(), &home, seconds, calls, &interruption)
        // `lustrumd` is told to stop as well, so that may be noticed first.
        .map_err(|error| interruption.check().err().unwrap_or(error))?;
    println!("# Running sessions\n");
    machine::describe(&format!("{SESSIONS} made-up sessions of {calls} tool calls"))?;
    print(&measured);
    Ok(())
}

fn measure(
    program: &Path,
    home: &Path,
    seconds: u32,
    calls: u32,
    interruption: &Interruption,
) -> Result<Measured, Error> {
    eprintln!("Writing the sessions");
    let claude = home.join("claude");
    let (mut sessions, _processes) = open_sessions(&claude, calls, now())?;
    let source = Source {
        name: "made-up".to_owned(),
        path: claude.to_string_lossy().into_owned(),
        agent_type: CLAUDE_CODE.to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Offline,
    };
    fs::write(home.join("config.toml"), configuration(&source)?)?;

    eprintln!("Waiting until they are imported");
    let service = Running::lustrumd(program, home)?;
    let client = connect(home)?;
    let told = follow(client.subscribe_to_live()?);
    wait_until_imported(&client, &told, THREADS_AT_WORK, interruption)?;

    eprintln!("Following them for {seconds} s");
    let measured = follow_as_they_go_on(&mut sessions, &told, service.id(), seconds, interruption)?;
    stop_service(&state_folder(home)?)?;
    Ok(measured)
}

/// Writes sessions whose history ends at `now`, and returns them with the processes that have them open.
pub fn open_sessions(claude: &Path, calls: u32, now: Timestamp) -> Result<(Vec<Session>, Vec<Running>), Error> {
    let project = claude.join("projects").join("C--dev-orchard");
    fs::create_dir_all(claude.join("sessions"))?;
    let mut sessions = Vec::new();
    let mut processes = Vec::new();
    for number in 0..SESSIONS {
        let session = Session::write(&project, number, calls, now)?;
        let process = Running::until_its_input_ends(Command::new(env::current_exe()?).arg(HOLD_MODE))?;
        let (path, json) = session.file_of(process.id());
        fs::write(claude.join(path), json)?;
        sessions.push(session);
        processes.push(process);
    }
    Ok((sessions, processes))
}

pub fn follow(live: Live) -> Told {
    let (sender, told) = mpsc::channel();
    // Ends with the connection.
    thread::spawn(move || {
        while let Ok(update) = live.next() {
            if sender.send((Instant::now(), update)).is_err() {
                return;
            }
        }
    });
    told
}

/// Until every session has at least so many threads at work, and nothing has changed for some seconds.
pub fn wait_until_imported(
    client: &Client,
    told: &Told,
    threads: u32,
    interruption: &Interruption,
) -> Result<(), Error> {
    let started = Instant::now();
    let mut picture = LivePicture::default();
    let mut quiet_since = started;
    loop {
        interruption.check()?;
        if started.elapsed() > LONGEST_WAIT {
            return Err(Error::Unexpected("the sessions were not imported in two minutes"));
        }
        if let Some((at, update)) = next(told, TIME_BETWEEN_LOOKS)? {
            picture.apply(update);
            quiet_since = at;
        }
        let mut at_work = picture.sessions.values().map(|session| session.summary.at_work.total);
        let is_complete =
            picture.sessions.len() == SESSIONS as usize && at_work.all(|total| total >= u64::from(threads));
        if is_complete && quiet_since.elapsed() >= TIME_TO_SETTLE && !client.status()?.wait()?.freshness.is_importing {
            return Ok(());
        }
    }
}

fn follow_as_they_go_on(
    sessions: &mut [Session],
    told: &Told,
    service: u32,
    seconds: u32,
    interruption: &Interruption,
) -> Result<Measured, Error> {
    let mut unheard = Unheard::default();
    let processor_time = processor_time_of(service)?;
    let started = Instant::now();
    for (number, after) in turns(seconds) {
        let due = started + after;
        while let Some(left) = due
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
        {
            if let Some((at, update)) = next(told, left)? {
                unheard.hear(at, &update);
            }
        }
        interruption.check()?;
        let Some(session) = sessions.get_mut(number) else {
            continue;
        };
        session.go_on(now(), |written| {
            let of_kind = if written.is_result {
                &mut unheard.results
            } else {
                &mut unheard.calls
            };
            of_kind.waiting.insert(written.call, Instant::now());
        })?;
    }
    let last_at = Instant::now();
    while !unheard.is_empty() {
        interruption.check()?;
        if last_at.elapsed() > LONGEST_WAIT {
            return Err(Error::Unexpected("the client never heard of some events"));
        }
        if let Some((at, update)) = next(told, TIME_BETWEEN_LOOKS)? {
            unheard.hear(at, &update);
        }
    }
    Ok(Measured {
        elapsed: started.elapsed(),
        processor_time: processor_time_of(service)?.saturating_sub(processor_time),
        calls: unheard.calls.heard,
        results: unheard.results.heard,
    })
}

/// Which session writes next, and how long after the beginning.
pub fn turns(seconds: u32) -> impl Iterator<Item = (usize, Duration)> {
    (0..seconds * SESSIONS).map(|turn| ((turn % SESSIONS) as usize, TIME_BETWEEN_RECORDS * turn))
}

/// `None` if nothing is told in that time.
fn next(told: &Told, time: Duration) -> Result<Option<(Instant, LiveUpdate)>, Error> {
    match told.recv_timeout(time) {
        Ok(told) => Ok(Some(told)),
        Err(RecvTimeoutError::Timeout) => Ok(None),
        Err(RecvTimeoutError::Disconnected) => Err(Error::Unexpected("the service has closed the connection")),
    }
}

/// What was written and the client hasn't been told of yet, and how long the rest took.
#[derive(Default)]
struct Unheard {
    calls: OfKind,
    results: OfKind,
}

#[derive(Default)]
struct OfKind {
    /// By the ID of the call, with the time just before it was written.
    waiting: BTreeMap<String, Instant>,
    heard: Timings,
}

impl Unheard {
    fn is_empty(&self) -> bool {
        self.calls.waiting.is_empty() && self.results.waiting.is_empty()
    }

    fn hear(&mut self, at: Instant, update: &LiveUpdate) {
        for call in calls_in(update) {
            self.calls.hear(at, &call.id);
            if call.ended_at.is_some() {
                self.results.hear(at, &call.id);
            }
        }
    }
}

impl OfKind {
    fn hear(&mut self, at: Instant, call: &str) {
        if let Some(written_at) = self.waiting.remove(call) {
            self.heard.add(at.duration_since(written_at));
        }
    }
}

fn calls_in(update: &LiveUpdate) -> impl Iterator<Item = &ToolCallDetail> {
    let events = update.sessions.iter().flat_map(|session| &session.events);
    events.filter_map(|event| match &event.event {
        LiveEventKind::ToolCall(call) => Some(call),
        _ => None,
    })
}

fn now() -> Timestamp {
    Moment::now().as_millisecond()
}

fn print(measured: &Measured) {
    println!(
        "Times in ms, from just before a record is written until a client that is subscribed has it. Each session has a \
         main thread and two subagents at work, and writes a call or its result about once a second. The source is \
         watched, and nothing else is asked.\n"
    );
    let mut all = measured.calls.clone();
    all.extend(measured.results.clone());
    let rows = [
        ("Calls that began", &measured.calls),
        ("Calls that ended", &measured.results),
        ("Both", &all),
    ];
    let rows = rows.map(|(name, times)| [&[name.to_owned()][..], &times.cells()].concat());
    print_table(1, &[&["Event"][..], &TIMING_COLUMNS].concat(), rows);
    println!(
        "{} of {} took more than {} s. `lustrumd`, without its worker, used {:.1}% of one core \
         meanwhile.\n",
        all.count_over(LATE),
        all.count(),
        LATE.as_secs(),
        measured.processor_time.as_secs_f64() / measured.elapsed.as_secs_f64() * 100.0
    );
}

#[cfg(test)]
mod tests {
    use lustrum_model::{FirstOf, LiveEvent, LiveSession, LiveSessionUpdate, SessionKey, ThreadId};

    use super::*;

    fn told(ended_at: Option<Timestamp>) -> LiveUpdate {
        let call = ToolCallDetail {
            id: "toolu_1".to_owned(),
            tool: "Bash".to_owned(),
            descriptor: None,
            started_at: 1,
            has_exact_start: false,
            ended_at,
            outcome: None,
            input_bytes: None,
            result_bytes: None,
        };
        let summary = LiveSession {
            session: SessionKey {
                agent_type: CLAUDE_CODE.to_owned(),
                id: "session-1".to_owned(),
            },
            sources: Vec::new(),
            state: None,
            title: None,
            project: None,
            started_at: None,
            model: None,
            cost: None,
            context_tokens: None,
            active_subagents: 0,
            at_work: FirstOf::default(),
        };
        LiveUpdate {
            sessions: vec![LiveSessionUpdate {
                summary,
                events: vec![LiveEvent {
                    thread: ThreadId::Main,
                    subagent_type: None,
                    event: LiveEventKind::ToolCall(call),
                }],
                replaces_events: false,
            }],
            ended: Vec::new(),
        }
    }

    #[test]
    fn a_call_and_its_result_are_heard_of_once_each_even_if_they_come_together() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let written = || {
            let mut unheard = Unheard::default();
            unheard.calls.waiting.insert("toolu_1".to_owned(), start);
            unheard.results.waiting.insert("toolu_1".to_owned(), after(100));
            unheard
        };
        let longest = |of: &OfKind| (of.heard.count(), of.heard.percentile(100).as_millis());

        let mut one_by_one = written();
        one_by_one.hear(after(50), &told(None));
        assert!(!one_by_one.is_empty());
        one_by_one.hear(after(300), &told(Some(2)));
        assert_eq!(longest(&one_by_one.calls), (1, 50));
        assert_eq!(longest(&one_by_one.results), (1, 200));

        let mut together = written();
        together.hear(after(300), &told(Some(2)));
        assert!(together.is_empty());
        assert_eq!(longest(&together.calls), (1, 300));
        together.hear(after(400), &told(Some(2)));
        assert_eq!(longest(&together.results), (1, 200));
    }
}
