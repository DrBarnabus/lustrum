use std::{
    collections::VecDeque,
    fmt, io, mem,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use lustrum_model::Timestamp;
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
    /// How long a worker may go on with an answer that nobody waits for any more, once something else is asked.
    pub unwanted: Duration,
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
            // Everyday requests finish within it. For any other, a new worker is ready sooner.
            unwanted: Duration::from_millis(150),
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
    asker: Asker,
    thread: Option<JoinHandle<()>>,
}

/// Asks the worker of a [`Supervisor`], for as long as that exists.
#[derive(Debug, Clone)]
pub struct Asker {
    pub events: Sender<Event>,
    pub answer_limit: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    pub answer: Answer,
    /// When the latest change that the answer includes was stored, or `None` if nothing ever was.
    pub changed_at: Option<Timestamp>,
}

pub type Outcome = Result<Answered, RequestError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobId(u64);

impl JobId {
    pub fn new() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Relaxed))
    }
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
            waiting: Queue::default(),
            worker: None,
            workers_started: 0,
        };
        let thread = thread::Builder::new()
            .name("supervisor".to_owned())
            .spawn(move || supervision.run(&events))?;
        Ok(Self {
            asker: Asker {
                events: sender,
                answer_limit: limits.answer,
            },
            thread: Some(thread),
        })
    }

    /// Waits for the answer. Requests made at the same time are answered in turn.
    pub fn request(&self, request: &Request) -> Result<Answer, RequestError> {
        let (sender, outcome) = mpsc::channel();
        self.asker.ask(JobId::new(), None, request, move |outcome| {
            let _ = sender.send(outcome);
        });
        let outcome = outcome.recv().unwrap_or(Err(RequestError::Unsupervised));
        outcome.map(|answered| answered.answer)
    }

    pub(crate) fn asker(&self) -> Asker {
        self.asker.clone()
    }

    pub fn worker_id(&self) -> Option<u32> {
        let (sender, id) = mpsc::channel();
        self.asker.events.send(Event::AskedForId(sender)).ok()?;
        id.recv().ok()?
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        let _ = self.asker.events.send(Event::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Asker {
    /// `tell` is called once, on any thread. While others wait as well, clients that ask a lot get no more turns than
    /// those that ask little.
    pub fn ask(&self, id: JobId, client: Option<u64>, request: &Request, tell: impl FnOnce(Outcome) + Send + 'static) {
        let listener = Listener(Some(Box::new(tell)));
        let Ok(request) = Frame::new(request) else {
            return listener.tell(Err(RequestError::TooLarge));
        };
        let _ = self.events.send(Event::Asked(Job {
            id,
            client,
            request,
            deadline: Instant::now() + self.answer_limit,
            turn: 0,
            is_retry: false,
            listener,
        }));
    }

    /// Nobody waits for the answer any more.
    pub fn cancel(&self, id: JobId) {
        let _ = self.events.send(Event::Cancelled(id));
    }
}

#[derive(Debug)]
pub enum Event {
    Asked(Job),
    Cancelled(JobId),
    AskedForId(Sender<Option<u32>>),
    Said {
        worker: u64,
        reply: Result<Reply, FrameError>,
    },
    Stop,
}

#[derive(Debug)]
pub struct Job {
    pub id: JobId,
    client: Option<u64>,
    pub request: Frame,
    deadline: Instant,
    turn: u64,
    is_retry: bool,
    listener: Listener,
}

impl Job {
    pub fn finish(self, outcome: Outcome) {
        self.listener.tell(outcome);
    }
}

/// Is always told something, even if the job is lost because the supervisor stops.
struct Listener(Option<Box<dyn FnOnce(Outcome) + Send>>);

impl Listener {
    fn tell(mut self, outcome: Outcome) {
        if let Some(tell) = self.0.take() {
            tell(outcome);
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(tell) = self.0.take() {
            tell(Err(RequestError::Unsupervised));
        }
    }
}

impl fmt::Debug for Listener {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Listener").finish_non_exhaustive()
    }
}

/// Gives each client one turn after another, however many of its jobs are waiting.
#[derive(Default)]
struct Queue {
    /// In the order they were asked, and so of their deadlines. Only one whose worker crashed is back at the front, and
    /// can delay by a little how soon another one is told that it took too long.
    jobs: VecDeque<Job>,
    /// That of the last job that was taken.
    turn: u64,
}

impl Queue {
    fn add(&mut self, mut job: Job) {
        let of_client = self.jobs.iter().filter(|other| other.client == job.client);
        // Never the current turn, because the client may have had it already.
        job.turn = of_client.map(|other| other.turn).fold(self.turn, u64::max) + 1;
        self.jobs.push_back(job);
    }

    fn next(&mut self) -> Option<Job> {
        let (index, _) = self.jobs.iter().enumerate().min_by_key(|(_, job)| job.turn)?;
        let job = self.jobs.remove(index)?;
        self.turn = job.turn;
        Some(job)
    }
}

struct Supervision {
    program: PathBuf,
    folder: DataFolder,
    limits: Limits,
    opening_limit: Duration,
    events: Sender<Event>,
    waiting: Queue,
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
                Ok(Event::Asked(job)) => self.waiting.add(job),
                Ok(Event::Cancelled(id)) => self.cancel(id),
                Ok(Event::AskedForId(sender)) => {
                    let _ = sender.send(self.worker.as_ref().map(|worker| worker.id()));
                }
                Ok(Event::Said { worker, reply }) => self.hear(worker, reply),
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            }
            let now = Instant::now();
            self.hurry(now);
            self.enforce_deadlines(now);
            self.hand_over();
        }
    }

    fn cancel(&mut self, id: JobId) {
        self.waiting.jobs.retain(|job| job.id != id);
        if let Some(worker) = &mut self.worker
            && matches!(&worker.stage, Stage::Answering(Some(job)) if job.id == id)
        {
            worker.stage = Stage::Unwanted;
        }
    }

    fn hurry(&mut self, now: Instant) {
        if let Some(worker) = &mut self.worker
            && matches!(worker.stage, Stage::Unwanted)
            && !self.waiting.jobs.is_empty()
        {
            worker.deadline = worker.deadline.min(now + self.limits.unwanted);
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        let worker = self.worker.as_ref();
        [
            worker.map(|worker| worker.deadline),
            worker.and_then(|worker| match &worker.stage {
                Stage::Answering(job) => job.as_ref().map(|job| job.deadline),
                Stage::Opening | Stage::Idle | Stage::Unwanted => None,
            }),
            self.waiting.jobs.front().map(|job| job.deadline),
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
            (Stage::Answering(job), Ok(Reply::Answered { answer, changed_at })) => {
                let job = job.take();
                worker.rest(self.limits.idle);
                return finish(job, Ok(Answered { answer, changed_at }));
            }
            (Stage::Answering(job), Ok(Reply::Refused(refusal))) => {
                let job = job.take();
                worker.rest(self.limits.idle);
                return finish(job, Err(RequestError::Refused(refusal)));
            }
            (Stage::Unwanted, Ok(Reply::Answered { .. } | Reply::Refused(_))) => {
                worker.rest(self.limits.idle);
                return;
            }
            (_, Ok(Reply::Failed(failure))) => RequestError::Failed(failure),
            (_, Err(FrameError::Truncated | FrameError::Io(_))) => RequestError::Crashed,
            (_, Ok(_) | Err(_)) => RequestError::InvalidReply,
        };
        self.give_up_on_worker(error);
    }

    fn enforce_deadlines(&mut self, now: Instant) {
        let is_opening = matches!(&self.worker, Some(worker) if matches!(worker.stage, Stage::Opening));
        while let Some(job) = self.waiting.jobs.pop_front_if(|job| job.deadline <= now) {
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
                Stage::Unwanted => {
                    tracing::debug!("the analytics worker was stopped, because nobody waits for its answer any more");
                    self.worker = None;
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
                self.waiting.jobs.push_front(job);
            }
            Stage::Answering(job) => finish(job, Err(error)),
            Stage::Idle | Stage::Unwanted => {}
        }
    }

    fn fail_waiting(&mut self, error: &RequestError) {
        for job in self.waiting.jobs.drain(..) {
            job.finish(Err(error.clone()));
        }
    }

    fn hand_over(&mut self) {
        if self.waiting.jobs.is_empty() {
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
                if let Some(job) = self.waiting.next() {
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

fn finish(job: Option<Job>, outcome: Outcome) {
    if let Some(job) = job {
        job.finish(outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(queue: &mut Queue, client: u64) {
        let (events, asked) = mpsc::channel();
        let asker = Asker {
            events,
            answer_limit: Duration::from_secs(1),
        };
        asker.ask(JobId::new(), Some(client), &Request::CatchUp, |_| {});
        let Event::Asked(job) = asked.recv().unwrap() else {
            unreachable!()
        };
        queue.add(job);
    }

    fn next(queue: &mut Queue) -> u64 {
        queue.next().and_then(|job| job.client).unwrap()
    }

    #[test]
    fn a_client_that_asks_a_lot_leaves_turns_to_the_others() {
        let mut queue = Queue::default();
        for client in [1, 1, 1, 1, 2, 2, 3] {
            add(&mut queue, client);
        }

        assert_eq!([(); 4].map(|()| next(&mut queue)), [1, 2, 3, 1]);
        add(&mut queue, 4);
        assert_eq!([(); 4].map(|()| next(&mut queue)), [2, 1, 4, 1]);
        assert!(queue.next().is_none());
    }

    #[test]
    fn every_client_gets_its_share_however_many_there_are() {
        const EACH: usize = 100;
        for others in 1..10 {
            let mut queue = Queue::default();
            for client in [0, 0, 0, 0].into_iter().chain(1..=others) {
                add(&mut queue, client);
            }
            let mut turns = vec![0_usize; others as usize + 1];

            // Each asks again as soon as it is answered.
            for _ in 0..turns.len() * EACH {
                let client = next(&mut queue);
                turns[client as usize] += 1;
                add(&mut queue, client);
            }

            assert!(turns.iter().all(|turns| turns.abs_diff(EACH) <= 1), "{turns:?}");
        }
    }

    #[test]
    fn a_client_that_waits_is_not_overtaken_by_ever_new_ones() {
        let mut queue = Queue::default();
        for client in [0, 0, 1] {
            add(&mut queue, client);
        }

        let taken = (2..10).map(|new| {
            let client = next(&mut queue);
            add(&mut queue, new);
            client
        });

        assert_eq!(taken.filter(|client| *client == 0).count(), 2);
    }
}
