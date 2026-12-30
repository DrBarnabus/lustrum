//! The app while ten made-up sessions are busy, on top of the standard dataset.

use std::{
    collections::{BTreeMap, HashMap},
    io::{BufRead, BufReader},
    process::{ChildStdout, Command},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use jiff::Timestamp as Moment;
use lustrum_dataset::Spec;
use lustrum_model::{SourceMode, Timestamp};

use super::{
    Bench, Consent, Windows,
    measured::{Seen, SeenCall},
    report::REFRESH,
    source_in, with_service,
};
use crate::{
    error::Error,
    lustrumd::{Running, connect},
    machine,
    memory::ProcessorTimes,
    output::{TIMING_COLUMNS, Timings, print_table},
    running::{
        self,
        transcripts::{FEWEST_CALLS, Session, THREADS_AT_WORK, TOKENS_OF_A_CALL},
    },
};

/// In seconds. The threads of a session take turns, and each call takes two records.
const TIME_UNTIL_ALL_HAVE_WORKED: u32 = THREADS_AT_WORK * 2;
const TIME_TO_SETTLE: Duration = Duration::from_secs(3);
const TIME_BETWEEN_LOOKS_AT_PROCESSES: Duration = Duration::from_secs(5);
/// An overview of all time rests for some seconds between two answers.
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// Until an event of a watched source is on the page, and of a polled one.
const LIMIT: Duration = Duration::from_secs(1);
const LIMIT_IF_POLLED: Duration = Duration::from_secs(5);

/// How far ahead the service lets the clock of another computer be.
const MOST_AHEAD: Timestamp = 24 * 60 * 60 * 1_000;

/// How long the sessions are followed, in seconds.
const FOR_EVENTS: u32 = 60;
const FOR_PROCESSOR_TIME: u32 = 300;
const IN_A_TRIAL: u32 = 8;
const TO_PREPARE: u32 = 75;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Live,
    /// Of so many days, or of all time.
    Overview(Option<u16>),
}

impl Page {
    fn name(self) -> String {
        match self {
            Self::Live => "Live".to_owned(),
            Self::Overview(Some(days)) => format!("Overview, {days} days"),
            Self::Overview(None) => "Overview, all time".to_owned(),
        }
    }

    fn ask_for(self, command: &mut Command) {
        match self {
            Self::Live => command.arg("live"),
            Self::Overview(Some(days)) => command.args(["overview", "--days", &days.to_string()]),
            Self::Overview(None) => command.arg("overview"),
        };
    }
}

struct Measured {
    page: Page,
    /// Of events that change what the page shows.
    delays: Timings,
    /// Of the service, its worker and the app.
    processor_time: [Duration; 3],
    elapsed: Duration,
}

/// A record that a session wrote.
struct Written {
    call: SeenCall,
    /// How many calls all sessions have made by then.
    calls: u64,
    at: Duration,
}

pub fn run(windows: Windows, is_polled: bool, is_trial: bool, calls: u32, spec: Spec) -> Result<(), Error> {
    let earliest = Moment::from_millisecond(spec.end - MOST_AHEAD)?;
    if Moment::now() < earliest {
        return Err(Error::TooEarly(earliest));
    }
    let calls = calls.max(FEWEST_CALLS);
    let mut pages = if is_polled {
        vec![(Page::Live, FOR_EVENTS)]
    } else {
        vec![
            (Page::Live, FOR_PROCESSOR_TIME),
            (Page::Overview(Some(7)), FOR_EVENTS),
            (Page::Overview(Some(30)), FOR_EVENTS),
            (Page::Overview(None), FOR_PROCESSOR_TIME),
        ]
    };
    if is_trial {
        pages.iter_mut().for_each(|(_, seconds)| *seconds = IN_A_TRIAL);
    }
    let mode = if is_polled { SourceMode::Poll } else { SourceMode::Auto };
    let seconds = pages.iter().map(|(_, seconds)| seconds).sum::<u32>();
    let minutes = (seconds + TO_PREPARE).div_ceil(60);
    eprintln!("This takes about {minutes} min");
    let consent = Consent {
        windows: pages.len(),
        minutes,
    };
    with_service(windows, mode, consent, spec, |bench| {
        eprintln!("Importing the sessions");
        let since = SystemTime::now();
        let now = || spec.end + since.elapsed().map_or(0, |elapsed| elapsed.as_millis() as Timestamp);
        let source = source_in(&bench.home);
        let (mut sessions, _processes) = running::open_sessions(&source, calls, now())?;
        let service = bench.start_service()?;
        let client = connect(&bench.home)?;
        let told = running::follow(client.subscribe_to_live()?);
        running::wait_until_imported(&client, &told, 1, bench.interruption)?;
        // The dataset is from another day, so the service takes the sessions for those of a computer whose clock is wrong.
        // It knows how wrong once they have gone on, and then which subagents are still at work.
        let started = Instant::now();
        for (number, after) in running::turns(TIME_UNTIL_ALL_HAVE_WORKED) {
            thread::sleep((started + after).saturating_duration_since(Instant::now()));
            bench.interruption.check()?;
            if let Some(session) = sessions.get_mut(number) {
                session.go_on(now(), |_| {})?;
            }
        }
        running::wait_until_imported(&client, &told, THREADS_AT_WORK, bench.interruption)?;
        bench.wait_until_settled()?;
        drop((told, client));

        let mut all = Vec::new();
        for (page, seconds) in pages {
            eprintln!("{} for {seconds} s", page.name());
            let app = App::open(bench, page, since)?;
            all.push(app.measure(&mut sessions, service.id(), seconds, now, bench)?);
        }
        bench.stop(service)?;

        println!("# Desktop app with busy sessions\n");
        machine::describe(&format!(
            "{} events, seed {}, and {} made-up sessions of {calls} tool calls",
            spec.events,
            spec.seed,
            sessions.len()
        ))?;
        print(&all, windows, is_polled);
        Ok(())
    })
}

/// The app with a page open.
struct App {
    page: Page,
    process: Running,
    seen: Receiver<Seen>,
    so_far: OnPage,
}

impl App {
    /// Returns once the page is there and has settled.
    fn open(bench: &Bench<'_>, page: Page, since: SystemTime) -> Result<Self, Error> {
        let mut command = bench.end_to_end("follow");
        let since = since.duration_since(UNIX_EPOCH).unwrap_or_default();
        command.arg(since.as_micros().to_string());
        page.ask_for(&mut command);
        if bench.windows == Windows::Visible {
            command.arg("--visible");
        }
        let (process, output) = Running::with_output(&mut command)?;
        let mut app = Self {
            page,
            process,
            seen: read(output),
            so_far: OnPage::default(),
        };
        let started = Instant::now();
        while app.so_far.is_empty() {
            bench.interruption.check()?;
            if started.elapsed() > LONGEST_WAIT {
                return Err(Error::Unexpected("the page was not there in time"));
            }
            app.hear(TIME_TO_SETTLE)?;
        }
        app.hear(TIME_TO_SETTLE)?;
        app.so_far.begin();
        Ok(app)
    }

    /// Hears what is new on the page for that long.
    fn hear(&mut self, time: Duration) -> Result<(), Error> {
        let until = Instant::now() + time;
        loop {
            match self.seen.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(seen) => self.so_far.add(seen),
                Err(RecvTimeoutError::Timeout) => return Ok(()),
                Err(RecvTimeoutError::Disconnected) => return Err(Error::Unexpected("the app could not be measured")),
            }
        }
    }

    /// Has the sessions go on for that long, and waits until all of it is on the page.
    fn measure(
        mut self,
        sessions: &mut [Session],
        service: u32,
        seconds: u32,
        now: impl Fn() -> Timestamp,
        bench: &Bench<'_>,
    ) -> Result<Measured, Error> {
        let mut processes = ProcessorTimes::of(service, self.process.id())?;
        let mut written = Vec::new();
        let mut calls = 0;
        let before = processes.look()?;
        let started = Instant::now();
        let mut looked_at = started;
        for (number, after) in running::turns(seconds) {
            if looked_at.elapsed() > TIME_BETWEEN_LOOKS_AT_PROCESSES {
                processes.look()?;
                looked_at = Instant::now();
            }
            self.hear((started + after).saturating_duration_since(Instant::now()))?;
            bench.interruption.check()?;
            let Some(session) = sessions.get_mut(number) else {
                continue;
            };
            let id = session.id.clone();
            session.go_on(now(), |record| {
                calls += u64::from(!record.is_result);
                written.push(Written {
                    call: SeenCall {
                        session: id,
                        id: record.call,
                        is_over: record.is_result,
                    },
                    calls,
                    at: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default(),
                });
            })?;
        }
        let after = processes.look()?;
        let elapsed = started.elapsed();
        written.retain(|written| match self.page {
            Page::Live => self.so_far.listed.as_ref() == Some(&written.call.session),
            // It counts nothing of a result.
            Page::Overview(_) => !written.call.is_over,
        });

        let waiting_since = Instant::now();
        while !written.iter().all(|written| self.so_far.shown_at(written).is_some()) {
            bench.interruption.check()?;
            if waiting_since.elapsed() > LONGEST_WAIT {
                return Err(Error::Unexpected("some events were never on the page"));
            }
            self.hear(Duration::from_millis(100))?;
        }
        let delays = written.iter().filter_map(|written| {
            let delay = self.so_far.shown_at(written)?.checked_sub(written.at);
            Some(delay.ok_or(Error::Unexpected("an event was on the page before it was written")))
        });
        let mut processor_time = after;
        for (time, before) in processor_time.iter_mut().zip(before) {
            *time = time.saturating_sub(before);
        }
        Ok(Measured {
            page: self.page,
            delays: delays.collect::<Result<_, _>>()?,
            processor_time,
            elapsed,
        })
    }
}

/// Ends with the app.
fn read(output: ChildStdout) -> Receiver<Seen> {
    let (sender, seen) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Some(seen) = line.ok().and_then(|line| serde_json::from_str(&line).ok()) else {
                return;
            };
            if sender.send(seen).is_err() {
                return;
            }
        }
    });
    seen
}

/// When everything was on the page for the first time.
#[derive(Default)]
struct OnPage {
    /// The session whose calls the page lists.
    listed: Option<String>,
    calls: HashMap<(String, bool), Duration>,
    /// All tokens that were counted by then, by the time.
    tokens: BTreeMap<Duration, u64>,
    tokens_before: u64,
}

impl OnPage {
    fn is_empty(&self) -> bool {
        self.calls.is_empty() && self.tokens.is_empty()
    }

    fn add(&mut self, seen: Seen) {
        for call in seen.calls {
            self.listed.get_or_insert(call.session);
            if call.is_over {
                self.calls.entry((call.id.clone(), true)).or_insert(seen.at);
            }
            self.calls.entry((call.id, false)).or_insert(seen.at);
        }
        if let Some(tokens) = seen.tokens {
            self.tokens.insert(seen.at, tokens);
        }
    }

    /// Whatever is counted by now was there before anything is measured.
    fn begin(&mut self) {
        self.tokens_before = self.tokens.values().next_back().copied().unwrap_or_default();
    }

    /// The first frame that has the record. An overview only says how many tokens there are, so its first call is taken
    /// for there once those of one more are counted.
    fn shown_at(&self, written: &Written) -> Option<Duration> {
        if self.tokens.is_empty() {
            let call = (written.call.id.clone(), written.call.is_over);
            return self.calls.get(&call).copied();
        }
        let wanted = self.tokens_before + written.calls * TOKENS_OF_A_CALL;
        let (at, _) = self.tokens.iter().find(|(_, tokens)| **tokens >= wanted)?;
        Some(*at)
    }
}

fn print(all: &[Measured], windows: Windows, is_polled: bool) {
    let (added, about_frames) = match windows {
        Windows::Hidden => (
            REFRESH,
            "Every time has 16.7 ms on top, the longest wait for the next refresh of a screen with 60 Hz, which a \
             hidden window doesn't have.",
        ),
        Windows::Visible => (
            Duration::ZERO,
            "The windows showed, so nothing is added: a frame counts once it was handed to the system.",
        ),
    };
    println!("## New events\n");
    println!(
        "Times in ms, from just before a record is written until the frame that has it. Each session writes a call or \
         its result about once a second. {about_frames} On Live, only the chosen session's events count, because the \
         cards of the others don't show each call: until its row is there, or how long it took."
    );
    if is_polled {
        let polls = all.iter().map(|measured| measured.elapsed.as_secs() / 2).sum::<u64>();
        println!(
            "\nThe source is polled, and this only holds for files that changed in the last 10 minutes, which are looked \
             at every 2 s. Everything else is looked at every 30 s, so what a session does after it was idle for longer \
             can take up to 30 s to show. There were about {polls} polls, and the samples of one poll aren't independent.\n"
        );
    } else {
        println!(
            "\nThe source is watched. An overview only changes with a call, of any session. It rests between two answers \
             for four times as long as the last one took, which is part of its times. That of all time has no limit, \
             because its rest alone is longer.\n"
        );
    }
    let rows = all.iter().map(|measured| {
        let delays: Timings = measured.delays.iter().map(|delay| delay + added).collect();
        let limit = match measured.page {
            Page::Overview(None) => None,
            _ if is_polled => Some(LIMIT_IF_POLLED),
            _ => Some(LIMIT),
        };
        let of_limit = limit.map(|limit| [limit.as_millis().to_string(), delays.count_over(limit).to_string()]);
        [
            &[measured.page.name()][..],
            &delays.cells(),
            &of_limit.unwrap_or_default(),
        ]
        .concat()
    });
    print_table(
        1,
        &[&["Page"][..], &TIMING_COLUMNS, &["Limit", "Over it"]].concat(),
        rows,
    );

    println!("## Processor time\n");
    println!(
        "In percent of one core, while the sessions were busy and the page was open. The time of a worker counts from \
         one look every 5 s to the next, so up to 5 s are missed if one ends. {}\n",
        match windows {
            Windows::Hidden =>
                "The app draws a frame whenever something is new and at every full second, but never hands one to the \
                 graphics card. It also records elements for tests at every frame, which `lustrum-app` doesn't.",
            Windows::Visible =>
                "The windows showed, so handing frames to the graphics card is part of it. The app also records \
                 elements for tests at every frame, which `lustrum-app` doesn't.",
        }
    );
    let rows = all.iter().map(|measured| {
        let share = |time: Duration| format!("{:.1}", time.as_secs_f64() / measured.elapsed.as_secs_f64() * 100.0);
        let together = share(measured.processor_time.iter().sum());
        let seconds = format!("{:.0}", measured.elapsed.as_secs_f64());
        let names = [measured.page.name(), seconds];
        [&names[..], &measured.processor_time.map(share), &[together]].concat()
    });
    let header = ["Page", "Seconds", "`lustrumd`", "Its worker", "App", "Together"];
    print_table(1, &header, rows);
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    fn written(id: &str, is_over: bool, calls: u64) -> Written {
        Written {
            call: call(id, is_over),
            calls,
            at: MS(100),
        }
    }

    fn call(id: &str, is_over: bool) -> SeenCall {
        SeenCall {
            session: "session-1".to_owned(),
            id: id.to_owned(),
            is_over,
        }
    }

    #[test]
    fn a_call_and_its_result_are_each_there_with_the_first_frame_that_has_them() {
        let mut page = OnPage::default();
        for (at, is_over) in [(150, false), (400, true), (650, true)] {
            page.add(Seen {
                at: MS(at),
                calls: vec![call("toolu_1", is_over)],
                tokens: None,
            });
        }
        let shown_at = |id, is_over| page.shown_at(&written(id, is_over, 1));
        assert_eq!(shown_at("toolu_1", false), Some(MS(150)));
        assert_eq!(shown_at("toolu_1", true), Some(MS(400)));
        assert_eq!(shown_at("toolu_2", false), None);
    }

    #[test]
    fn an_overview_has_as_many_calls_as_their_tokens_say() {
        let mut page = OnPage::default();
        let mut count = |at, calls| {
            page.add(Seen {
                at: MS(at),
                calls: Vec::new(),
                tokens: Some(1_000 + calls * TOKENS_OF_A_CALL),
            });
            if calls == 0 {
                page.begin();
            }
        };
        count(10, 0);
        count(300, 1);
        count(900, 3);
        let shown_at = |calls| page.shown_at(&written("toolu_1", false, calls));
        assert_eq!(
            [1, 2, 3, 4].map(shown_at),
            [Some(300), Some(900), Some(900), None].map(|at| at.map(MS))
        );
    }
}
