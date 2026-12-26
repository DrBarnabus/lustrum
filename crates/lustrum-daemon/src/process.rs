use std::{
    io,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use lustrum_protocol::frame::{self, Frame, FrameError};
use lustrum_query::worker::Reply;

use crate::{DataFolder, WorkerMode, platform::without_console_window, supervisor::Job};

/// A running worker, which is killed when this is dropped. Its copy survives being cut short at any moment, so it is
/// never asked to finish.
#[derive(Debug)]
pub struct Worker {
    process: Child,
    requests: Sender<Frame>,
    pub stage: Stage,
    pub deadline: Instant,
}

#[derive(Debug)]
pub enum Stage {
    Opening,
    Idle,
    /// Without a job if it took too long for whoever asked.
    Answering(Option<Job>),
    /// Answering a job that was cancelled.
    Unwanted,
}

impl Worker {
    /// `hear` is called on another thread with everything the worker says, until it returns an error.
    pub fn start(
        program: &Path,
        folder: &DataFolder,
        copy_wait: Duration,
        opening_limit: Duration,
        hear: impl Fn(Result<Reply, FrameError>) + Send + 'static,
    ) -> io::Result<Self> {
        let mut process = without_console_window(&mut Command::new(program))
            .args(WorkerMode::arguments(folder, copy_wait))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let pipes = process.stdin.take().zip(process.stdout.take());
        let (sender, requests) = mpsc::channel();
        let worker = Self {
            process,
            requests: sender,
            stage: Stage::Opening,
            deadline: Instant::now() + opening_limit,
        };
        let (input, output) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
        thread::Builder::new().name("worker".to_owned()).spawn(move || {
            if let Err(error) = converse(input, output, &requests, &hear) {
                hear(Err(error));
            }
        })?;
        Ok(worker)
    }

    pub fn id(&self) -> u32 {
        self.process.id()
    }

    pub fn ask(&mut self, job: Job, limit: Duration) {
        // If the worker has gone, `hear` has been told or is about to be.
        let _ = self.requests.send(job.request.clone());
        self.stage = Stage::Answering(Some(job));
        self.deadline = Instant::now() + limit;
    }

    pub fn rest(&mut self, limit: Duration) {
        self.stage = Stage::Idle;
        self.deadline = Instant::now() + limit;
    }

    pub fn has_exited(&mut self) -> bool {
        !matches!(self.process.try_wait(), Ok(None))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Both directions share one thread, so that a worker that stops reading can't block anything else.
fn converse(
    mut input: ChildStdin,
    mut output: ChildStdout,
    requests: &Receiver<Frame>,
    hear: &impl Fn(Result<Reply, FrameError>),
) -> Result<(), FrameError> {
    loop {
        hear(Ok(frame::read(&mut output)?.ok_or(FrameError::Truncated)?));
        let Ok(request) = requests.recv() else {
            return Ok(());
        };
        request.write(&mut input)?;
    }
}
