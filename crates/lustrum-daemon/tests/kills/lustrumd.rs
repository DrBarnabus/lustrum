use std::{
    io::{BufRead, BufReader},
    process::{Child, ChildStdin, ExitStatus, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use lustrum_daemon::RequestError;
use lustrum_dataset::Spec;
use lustrum_protocol::frame;

use crate::{
    platform::Process,
    service::Event,
    support::{Home, isolated},
};

/// Only reached if something never happens.
pub const PATIENCE: Duration = Duration::from_mins(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writing {
    Loading,
    Opening,
    Applying,
    BetweenBatches,
    Stopping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Analysing {
    NoWorker,
    Opening,
    CatchingUp,
    Idle,
}

pub struct Lustrumd {
    process: Child,
    input: Option<ChildStdin>,
    events: Receiver<Event>,
    /// Workers write to it too, so it ends once they have all gone.
    log_lines: Receiver<String>,
    log: Vec<String>,
    pub writing: Writing,
    pub committed: u64,
    pub answers: u32,
    worker: Option<(u32, Option<Process>)>,
    is_asking: bool,
    answered_by: Option<u32>,
    killed_worker: Option<u32>,
    /// Only once, because the worker was killed before it had opened the copy.
    may_fail: bool,
}

impl Lustrumd {
    pub fn start(home: &Home, spec: Spec, resume_after: u64) -> Self {
        let mut process = isolated(std::env::current_exe().unwrap())
            .args(["--resume-after", &resume_after.to_string()])
            .args(["--seed", &spec.seed.to_string()])
            .args(["--events", &spec.events.to_string()])
            .env("LUSTRUM_HOME", home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = process.stdout.take().unwrap();
        let (sender, events) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(event)) = frame::read(&mut output) {
                if sender.send(event).is_err() {
                    return;
                }
            }
        });
        let errors = BufReader::new(process.stderr.take().unwrap());
        let (lines, log_lines) = mpsc::channel();
        thread::spawn(move || {
            for line in errors.lines().map_while(Result::ok) {
                if lines.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            input: process.stdin.take(),
            process,
            events,
            log_lines,
            log: Vec::new(),
            writing: Writing::Loading,
            committed: resume_after,
            answers: 0,
            worker: None,
            is_asking: false,
            answered_by: None,
            killed_worker: None,
            may_fail: false,
        }
    }

    pub fn analysing(&self) -> Analysing {
        match &self.worker {
            None => Analysing::NoWorker,
            Some((id, _)) if self.answered_by != Some(*id) => Analysing::Opening,
            Some(_) if self.is_asking => Analysing::CatchingUp,
            Some(_) => Analysing::Idle,
        }
    }

    fn note(&mut self, event: &Event) {
        match event {
            Event::Opening => self.writing = Writing::Opening,
            Event::Ready => self.writing = Writing::BetweenBatches,
            Event::Applying(number) => {
                assert_eq!(*number, self.committed + 1);
                self.writing = Writing::Applying;
            }
            Event::Committed(number) => {
                assert_eq!(*number, self.committed + 1);
                self.committed = *number;
                self.writing = Writing::BetweenBatches;
            }
            Event::WorkerStarted(id) => {
                let previous = self.worker.as_ref().map(|(previous, _)| *previous);
                assert_eq!(previous, self.killed_worker, "a worker went without being killed");
                self.worker = Some((*id, Process::find_child(*id, self.process.id())));
            }
            Event::Asking => self.is_asking = true,
            Event::Answered { by } => {
                self.is_asking = false;
                self.answered_by = *by;
                self.answers += 1;
                self.may_fail = false;
            }
            Event::Failed(error) => {
                assert!(self.may_fail && error.contains("stopped unexpectedly"), "{error}");
                self.may_fail = false;
                self.is_asking = false;
            }
            Event::Stopping => self.writing = Writing::Stopping,
        }
    }

    pub fn listen(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.note(&event);
        }
    }

    /// `None` once it has gone.
    fn next(&mut self) -> Option<Event> {
        match self.events.recv_timeout(PATIENCE) {
            Ok(event) => {
                self.note(&event);
                Some(event)
            }
            Err(RecvTimeoutError::Disconnected) => None,
            Err(RecvTimeoutError::Timeout) => panic!("lustrumd has said nothing for {PATIENCE:?}"),
        }
    }

    #[track_caller]
    pub fn wait_for(&mut self, mut is_awaited: impl FnMut(&Self, &Event) -> bool) {
        loop {
            let event = self.next().expect("lustrumd stopped by itself");
            if is_awaited(self, &event) {
                return;
            }
        }
    }

    pub fn close_input(&mut self) {
        self.input = None;
    }

    /// Returns whether it hadn't finished by itself. Its worker may still be running.
    pub fn kill(&mut self) -> bool {
        if let Some(status) = self.process.try_wait().unwrap() {
            assert!(status.success(), "lustrumd stopped by itself: {status}");
        }
        self.listen();
        let had_lost_worker = self.worker.is_some() && !self.is_worker_running();
        let _ = self.process.kill();
        let was_running = !self.process.wait().unwrap().success();
        while self.next().is_some() {}
        assert!(
            !had_lost_worker || self.writing == Writing::Stopping,
            "a worker went without being killed"
        );
        was_running
    }

    pub fn stop(&mut self) -> ExitStatus {
        self.close_input();
        while self.next().is_some() {}
        self.wait_for_workers_to_go();
        self.process.wait().unwrap()
    }

    pub fn is_worker_running(&self) -> bool {
        matches!(&self.worker, Some((_, Some(worker))) if !worker.has_gone_within(Duration::ZERO))
    }

    pub fn wait_for_workers_to_go(&mut self) {
        if let Some((id, Some(worker))) = &self.worker {
            assert!(worker.has_gone_within(PATIENCE), "worker {id} outlived its lustrumd");
        }
        loop {
            match self.log_lines.recv_timeout(PATIENCE) {
                Ok(line) => self.log.push(line),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => panic!("a worker that wasn't reported outlived its lustrumd"),
            }
        }
    }

    /// Returns what the worker was doing just before. Only [`Self::was_still`] can tell whether it was really cut short.
    pub fn kill_worker(&mut self) -> Analysing {
        self.listen();
        let Some((id, Some(worker))) = &self.worker else {
            return Analysing::NoWorker;
        };
        let doing = self.analysing();
        assert!(worker.kill(), "worker {id} had already gone");
        assert!(worker.has_gone_within(PATIENCE), "worker {id} survived");
        self.killed_worker = Some(*id);
        self.may_fail = doing == Analysing::Opening;
        doing
    }

    /// The killed worker was idle if it had already answered, though that wasn't known yet when it was killed.
    pub fn was_still(&mut self, doing: Analysing) -> Analysing {
        if !matches!(doing, Analysing::Opening | Analysing::CatchingUp) {
            return doing;
        }
        loop {
            match self.next().expect("lustrumd stopped with its worker") {
                Event::Answered { by } if by == self.killed_worker => return Analysing::Idle,
                Event::Answered { .. } | Event::Failed(_) => return doing,
                _ => {}
            }
        }
    }

    /// A worker can open the copy before `lustrumd` says that it has started.
    pub fn wait_for_worker(&mut self) {
        while self.worker.is_none() {
            self.next().expect("lustrumd stopped by itself");
        }
    }

    pub fn wait_for_new_worker_to_answer(&mut self) {
        while self.answered_by.is_none() || self.answered_by == self.killed_worker {
            self.next().expect("lustrumd stopped by itself");
        }
    }

    /// The reasons that its workers logged, once they have all gone.
    pub fn rebuilds(&self) -> impl Iterator<Item = &str> {
        self.log.iter().filter_map(|line| rebuild_reason(line))
    }

    /// Why the worker after the killed one rebuilt the copy, once both have gone.
    pub fn rebuild_after_crash(&self) -> Option<&str> {
        // The supervisor logs it before it starts the next worker, unless the killed one was idle and so had already
        // opened the copy.
        let crash = RequestError::Crashed.to_string();
        self.log
            .iter()
            .skip_while(|line| !line.contains(&crash))
            .find_map(|line| rebuild_reason(line))
    }
}

pub fn rebuild_reason(line: &str) -> Option<&str> {
    let (_, reason) = line.split_once("was rebuilt reason=\"")?;
    Some(reason.trim_end_matches('"'))
}

impl Drop for Lustrumd {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        if thread::panicking() {
            self.log.extend(self.log_lines.try_iter());
            for line in &self.log {
                eprintln!("lustrumd: {line}");
            }
        }
    }
}

/// For what `lustrumd` doesn't say.
#[track_caller]
pub fn wait_closely(what: &str, mut happens: impl FnMut() -> bool) {
    let started = Instant::now();
    while !happens() {
        assert!(started.elapsed() < PATIENCE, "still waiting: {what}");
        thread::sleep(Duration::from_micros(500));
    }
}
