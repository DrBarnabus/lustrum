use std::{
    collections::VecDeque,
    io, mem,
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use lustrum_protocol::frame::{Frame, FrameError};
use lustrum_query::worker::{Answer, Failure, Refusal, Reply, Request};

use crate::{
    DataFolder,
    process::{Stage, Worker},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// How long a request waits for its answer, and how long a worker may take over one.
    pub answer: Duration,
    /// How long a new worker may take to bring the copy up to date or rebuild it. Doubled each time it isn't enough,
    /// so that a rebuild always finishes in the end.
    pub opening: Duration,
    /// How long a worker is kept with nothing to do.
    pub idle: Duration,
    /// How long a new worker waits for another process to let go of the copy.
    pub copy_wait: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            answer: Duration::from_secs(10),
            opening: Duration::from_mins(1),
            idle: Duration::from_mins(5),
            copy_wait: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RequestError {
    #[error("the analytics copy is still being prepared")]
    Preparing,
    #[error("the analytics worker took too long")]
    TimedOut,
    #[error("the analytics worker stopped unexpectedly")]
    Crashed,
    #[error("the analytics worker sent something that isn't a reply")]
    InvalidReply,
    #[error("the analytics worker could not be started: {0}")]
    NotStarted(io::ErrorKind),
    #[error(transparent)]
    Failed(Failure),
    #[error(transparent)]
    Refused(Refusal),
    #[error("the request is too large to send")]
    TooLarge,
    #[error("the analytics worker is no longer supervised")]
    Unsupervised,
}

impl RequestError {
    /// Whether the same request may succeed if it is made again.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Preparing | Self::TimedOut | Self::Crashed | Self::InvalidReply | Self::NotStarted(_) => true,
            Self::Failed(failure) => *failure != Failure::SqliteDatabase,
            Self::Refused(_) | Self::TooLarge | Self::Unsupervised => false,
        }
    }
}

/// Runs the analytics worker while there is something to ask it, and replaces it when it fails.
#[derive(Debug)]
pub struct Supervisor {
    events: Sender<Event>,
    answer_limit: Duration,
    thread: Option<JoinHandle<()>>,
}

impl Supervisor {
    /// `program` is started in [`WorkerMode`], once something is asked.
    pub fn start(program: PathBuf, folder: DataFolder, limits: Limits) -> io::Result<Self> {
        let (sender, events) = mpsc::channel();
        let supervision = Supervision {
            program,
            folder,
            limits,
            opening_limit: limits.opening,
            events: sender.clone(),
            waiting: VecDeque::new(),
            worker: None,
            workers_started: 0,
        };
        let thread = thread::Builder::new()
            .name("supervisor".to_owned())
            .spawn(move || supervision.run(&events))?;
        Ok(Self {
            events: sender,
            answer_limit: limits.answer,
            thread: Some(thread),
        })
    }

    /// Waits for the answer. Requests made at the same time are answered in turn.
    pub fn request(&self, request: &Request) -> Result<Answer, RequestError> {
        let request = Frame::new(request).map_err(|_| RequestError::TooLarge)?;
        let (sender, result) = mpsc::channel();
        let job = Job {
            request,
            deadline: Instant::now() + self.answer_limit,
            is_retry: false,
            result: sender,
        };
        self.events
            .send(Event::Asked(job))
            .map_err(|_| RequestError::Unsupervised)?;
        result.recv().unwrap_or(Err(RequestError::Unsupervised))
    }

    pub fn worker_id(&self) -> Option<u32> {
        let (sender, id) = mpsc::channel();
        self.events.send(Event::AskedForId(sender)).ok()?;
        id.recv().ok()?
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Debug)]
enum Event {
    Asked(Job),
    AskedForId(Sender<Option<u32>>),
    Said {
        worker: u64,
        reply: Result<Reply, FrameError>,
    },
    Stop,
}

#[derive(Debug)]
pub struct Job {
    pub request: Frame,
    deadline: Instant,
    is_retry: bool,
    result: Sender<Result<Answer, RequestError>>,
}

impl Job {
    fn finish(self, result: Result<Answer, RequestError>) {
        let _ = self.result.send(result);
    }
}

struct Supervision {
    program: PathBuf,
    folder: DataFolder,
    limits: Limits,
    opening_limit: Duration,
    events: Sender<Event>,
    waiting: VecDeque<Job>,
    worker: Option<Worker>,
    /// Also the number of the newest worker, which tells what it says from the last words of an older one.
    workers_started: u64,
}

impl Supervision {
    fn run(mut self, events: &Receiver<Event>) {
        loop {
            let event = match self.next_deadline() {
                Some(deadline) => events.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                None => events.recv().map_err(RecvTimeoutError::from),
            };
            match event {
                Ok(Event::Asked(job)) => self.waiting.push_back(job),
                Ok(Event::AskedForId(sender)) => {
                    let _ = sender.send(self.worker.as_ref().map(|worker| worker.id()));
                }
                Ok(Event::Said { worker, reply }) => self.hear(worker, reply),
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            }
            self.enforce_deadlines(Instant::now());
            self.hand_over();
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        let worker = self.worker.as_ref();
        [
            worker.map(|worker| worker.deadline),
            worker.and_then(|worker| match &worker.stage {
                Stage::Answering(job) => job.as_ref().map(|job| job.deadline),
                Stage::Opening | Stage::Idle => None,
            }),
            self.waiting.front().map(|job| job.deadline),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn hear(&mut self, from: u64, reply: Result<Reply, FrameError>) {
        if from != self.workers_started {
            return;
        }
        let Some(worker) = &mut self.worker else {
            return;
        };
        let error = match (&mut worker.stage, reply) {
            (Stage::Opening, Ok(Reply::Ready)) => {
                self.opening_limit = self.limits.opening;
                worker.rest(self.limits.idle);
                return;
            }
            (Stage::Answering(job), Ok(Reply::Answered { answer, .. })) => {
                let job = job.take();
                worker.rest(self.limits.idle);
                return finish(job, Ok(answer));
            }
            (Stage::Answering(job), Ok(Reply::Refused(refusal))) => {
                let job = job.take();
                worker.rest(self.limits.idle);
                return finish(job, Err(RequestError::Refused(refusal)));
            }
            (_, Ok(Reply::Failed(failure))) => RequestError::Failed(failure),
            (_, Err(FrameError::Truncated | FrameError::Io(_))) => RequestError::Crashed,
            (_, Ok(_) | Err(_)) => RequestError::InvalidReply,
        };
        self.give_up_on_worker(error);
    }

    fn enforce_deadlines(&mut self, now: Instant) {
        let is_opening = matches!(&self.worker, Some(worker) if matches!(worker.stage, Stage::Opening));
        while let Some(job) = self.waiting.pop_front_if(|job| job.deadline <= now) {
            job.finish(Err(if is_opening {
                RequestError::Preparing
            } else {
                RequestError::TimedOut
            }));
        }

        let Some(worker) = &mut self.worker else {
            return;
        };
        if let Stage::Answering(job) = &mut worker.stage {
            finish(job.take_if(|job| job.deadline <= now), Err(RequestError::TimedOut));
        }
        if worker.deadline <= now {
            match worker.stage {
                Stage::Idle => self.worker = None,
                Stage::Opening => {
                    self.opening_limit = self.opening_limit.saturating_mul(2);
                    self.give_up_on_worker(RequestError::TimedOut);
                }
                Stage::Answering(_) => self.give_up_on_worker(RequestError::TimedOut),
            }
        }
    }

    /// Ends a worker that can't be relied on any more. Whoever was waiting for it is told, unless their request is tried
    /// again.
    fn give_up_on_worker(&mut self, error: RequestError) {
        let Some(mut worker) = self.worker.take() else {
            return;
        };
        tracing::warn!("{error}");
        let stage = mem::replace(&mut worker.stage, Stage::Idle);
        drop(worker);
        match stage {
            Stage::Opening => self.fail_waiting(&error),
            // It may have been killed before the request reached it, so one more worker is tried.
            Stage::Answering(Some(mut job)) if error == RequestError::Crashed && !job.is_retry => {
                job.is_retry = true;
                self.waiting.push_front(job);
            }
            Stage::Answering(job) => finish(job, Err(error)),
            Stage::Idle => {}
        }
    }

    fn fail_waiting(&mut self, error: &RequestError) {
        for job in self.waiting.drain(..) {
            job.finish(Err(error.clone()));
        }
    }

    fn hand_over(&mut self) {
        if self.waiting.is_empty() {
            return;
        }
        if let Some(worker) = &mut self.worker
            && matches!(worker.stage, Stage::Idle)
            && worker.has_exited()
        {
            self.worker = None;
        }
        match &mut self.worker {
            Some(worker) if matches!(worker.stage, Stage::Idle) => {
                if let Some(job) = self.waiting.pop_front() {
                    worker.ask(job, self.limits.answer);
                }
            }
            Some(_) => {}
            None => match self.start_worker() {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    let error = RequestError::NotStarted(error.kind());
                    tracing::error!("{error}");
                    self.fail_waiting(&error);
                }
            },
        }
    }

    fn start_worker(&mut self) -> io::Result<Worker> {
        self.workers_started += 1;
        let (number, events) = (self.workers_started, self.events.clone());
        Worker::start(
            &self.program,
            &self.folder,
            self.limits.copy_wait,
            self.opening_limit,
            move |reply| {
                let _ = events.send(Event::Said { worker: number, reply });
            },
        )
    }
}

fn finish(job: Option<Job>, result: Result<Answer, RequestError>) {
    if let Some(job) = job {
        job.finish(result);
    }
}
