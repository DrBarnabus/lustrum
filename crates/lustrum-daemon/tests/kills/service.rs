//! What `lustrumd` does while sessions are running: it commits batches, and keeps the analytics copy up to date.

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::Duration,
};

use clap::Parser;
use lustrum_daemon::{Claim, Daemon, Environment, Limits, Supervisor};
use lustrum_dataset::Spec;
use lustrum_protocol::frame::Frame;
use lustrum_query::worker::Request;
use serde::{Deserialize, Serialize};

use crate::{
    platform::keep_standard_output_from_children,
    reference::{batches, is_stored},
    support::WORKER_PROGRAM,
};

const LONG: Duration = Duration::from_hours(1);
const TIME_BETWEEN_LOOKS_FOR_A_NEW_WORKER: Duration = Duration::from_millis(2);

#[derive(Parser)]
pub struct Arguments {
    /// The last batch that is known to be committed.
    #[arg(long)]
    pub resume_after: u64,
    #[arg(long)]
    pub seed: u64,
    #[arg(long)]
    pub events: u64,
}

/// Said on standard output as it happens, so everything said before a kill is known after it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Event {
    Opening,
    Ready,
    Applying(u64),
    Committed(u64),
    WorkerStarted(u32),
    Asking,
    Answered { by: Option<u32> },
    Failed(String),
    Stopping,
}

fn log_to_standard_error() {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .log_internal_errors(false)
        .init();
}

fn say(event: &Event) {
    Frame::new(event).unwrap().write(&mut io::stdout().lock()).unwrap();
}

pub fn run(arguments: &Arguments) {
    keep_standard_output_from_children();
    log_to_standard_error();
    let must_stop = Arc::new(AtomicBool::new(false));
    let input_closed = Arc::clone(&must_stop);
    thread::spawn(move || {
        io::copy(&mut io::stdin(), &mut io::sink()).unwrap();
        input_closed.store(true, Ordering::Relaxed);
    });

    say(&Event::Opening);
    let claim = Claim::take(&Environment::read().unwrap()).unwrap();
    let mut daemon = Daemon::start(claim, WORKER_PROGRAM.into(), limits()).unwrap();
    let Daemon { analytics, store, .. } = &mut daemon;
    let analytics = &*analytics;
    let first = arguments.resume_after + 1;
    let mut numbered = (first..)
        .zip(batches(Spec::new(arguments.seed, arguments.events)).skip(arguments.resume_after as usize))
        .peekable();
    say(&Event::Ready);
    if let Some((number, _)) = numbered.next_if(|(_, batch)| is_stored(store, batch)) {
        say(&Event::Committed(number));
    }

    thread::scope(|scope| {
        let (committed, commits) = mpsc::channel();
        let catching_up = scope.spawn(move || catch_up_after_commits(&commits, analytics));
        scope.spawn(move || {
            let mut worker = None;
            while !catching_up.is_finished() {
                let current = analytics.worker_id();
                if let Some(id) = current.filter(|_| current != worker) {
                    say(&Event::WorkerStarted(id));
                    worker = current;
                }
                thread::sleep(TIME_BETWEEN_LOOKS_FOR_A_NEW_WORKER);
            }
        });
        for (number, batch) in numbered {
            if must_stop.load(Ordering::Relaxed) {
                break;
            }
            say(&Event::Applying(number));
            store.apply(&batch).unwrap();
            say(&Event::Committed(number));
            committed.send(()).unwrap();
        }
    });
    say(&Event::Stopping);
}

fn catch_up_after_commits(commits: &Receiver<()>, analytics: &Supervisor) {
    loop {
        say(&Event::Asking);
        match analytics.request(&Request::CatchUp) {
            Ok(_) => say(&Event::Answered {
                by: analytics.worker_id(),
            }),
            Err(error) if error.is_retryable() => {
                say(&Event::Failed(error.to_string()));
                continue;
            }
            Err(error) => panic!("{error}"),
        }
        if commits.recv().is_err() {
            return;
        }
        while commits.try_recv().is_ok() {}
    }
}

/// So long that nothing fails only because the machine is slow.
fn limits() -> Limits {
    Limits {
        answer: LONG,
        opening: LONG,
        unwanted: LONG,
        idle: LONG,
        copy_wait: Duration::from_mins(1),
    }
}
