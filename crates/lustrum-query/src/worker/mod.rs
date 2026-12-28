mod message;
#[cfg(test)]
mod tests;

use std::{
    error::Error,
    io::{self, Read, Write},
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use lustrum_protocol::frame::{self, Frame, FrameError};
use lustrum_store::{OpenError, ReadOnlyStore};
use serde::Serialize;

use crate::{QueryError, RebuildReason, Replica, ReplicaError};
pub use message::{Answer, CopyPosition, Failure, Refusal, Reply, Request};

const TIME_BETWEEN_TRIES: Duration = Duration::from_millis(20);

#[derive(Debug, Clone)]
pub struct Files {
    pub database: PathBuf,
    pub copy: PathBuf,
    /// How long to wait for another process to let go of the copy.
    pub copy_wait: Duration,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorkerError {
    #[error(transparent)]
    Database(#[from] OpenError),
    #[error(transparent)]
    Copy(#[from] ReplicaError),
    #[error("the worker could not start reading requests")]
    Input(#[source] io::Error),
    #[error("a reply could not be sent")]
    Output(#[source] FrameError),
}

impl WorkerError {
    /// The underlying cause, unless it could quote something that is stored.
    fn loggable_cause(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Copy(ReplicaError::Store(error)) => Some(error),
            Self::Copy(ReplicaError::DuckDb(error)) => Some(error),
            Self::Copy(ReplicaError::File(error)) | Self::Input(error) => Some(error),
            Self::Output(error) => Some(error),
            Self::Copy(_) | Self::Database(_) => None,
        }
    }

    fn failure(&self) -> Option<Failure> {
        match self {
            Self::Database(_) | Self::Copy(ReplicaError::Store(_)) => Some(Failure::Database),
            Self::Copy(ReplicaError::SqliteDatabase) => Some(Failure::SqliteDatabase),
            Self::Copy(ReplicaError::InUse) => Some(Failure::CopyInUse),
            Self::Copy(_) => Some(Failure::Copy),
            Self::Input(_) | Self::Output(_) => None,
        }
    }
}

/// Opens the copy, then answers one request at a time until the input ends or the copy can't be used any more.
/// Whatever stops it is logged here.
///
/// `on_input_end` is called on another thread as soon as the input closes or stops making sense, even in the middle of
/// a request. It should end the process, because nothing else can cut a long query or rebuild short.
pub fn serve(
    files: &Files,
    input: impl Read + Send + 'static,
    mut output: impl Write,
    on_input_end: impl FnOnce(Result<(), FrameError>) + Send + 'static,
) -> Result<(), WorkerError> {
    let (sender, requests) = mpsc::channel();
    thread::Builder::new()
        .name("requests".to_owned())
        .spawn(move || on_input_end(read_requests(input, &sender)))
        .map_err(WorkerError::Input)
        .inspect_err(log)?;

    let result = answer_all(files, &requests, &mut output);
    if let Err(error) = &result {
        // Before the failure is sent, because whoever hears it may end this process at once.
        log(error);
        if let Some(failure) = error.failure() {
            send(&mut output, &Reply::Failed(failure)).inspect_err(log)?;
        }
    }
    result
}

fn log(error: &WorkerError) {
    tracing::error!(cause = error.loggable_cause(), "{error}");
}

fn read_requests(mut input: impl Read, requests: &Sender<Request>) -> Result<(), FrameError> {
    while let Some(request) = frame::read(&mut input)? {
        if requests.send(request).is_err() {
            break;
        }
    }
    Ok(())
}

fn answer_all(files: &Files, requests: &Receiver<Request>, output: &mut impl Write) -> Result<(), WorkerError> {
    let mut store = ReadOnlyStore::open(&files.database)?;
    let mut replica = open_copy(files, &mut store)?;
    send(output, &Reply::Ready)?;
    for request in requests {
        let reply = answer(&request, &mut replica, &mut store)?;
        send(output, &reply)?;
    }
    Ok(())
}

fn answer(request: &Request, replica: &mut Replica, store: &mut ReadOnlyStore) -> Result<Reply, ReplicaError> {
    let answer = match request {
        Request::CatchUp => Ok(Answer::CaughtUp(caught_up(replica, store)?.position().into())),
        Request::Overview(request) => caught_up(replica, store)?
            .overview(request)
            .map(|overview| Answer::Overview(Box::new(overview))),
        Request::Report(request) => caught_up(replica, store)?.report(request).map(Answer::Report),
        Request::Sessions(request) => caught_up(replica, store)?.sessions(request).map(Answer::Sessions),
        Request::Tools(request) => caught_up(replica, store)?
            .tools(request)
            .map(|tools| Answer::Tools(Box::new(tools))),
        Request::Efficiency(request) => {
            let main_database = replica.catch_up(store)?;
            replica.efficiency(request, main_database).map(Answer::Efficiency)
        }
    };
    Ok(match answer {
        Ok(answer) => Reply::Answered {
            answer,
            changed_at: replica.changed_at(),
        },
        Err(error) => Reply::Refused(refusal(error)?),
    })
}

/// Lets go of the main database at once, because SQLite's log can only grow while somebody still reads an older state.
fn caught_up<'a>(replica: &'a mut Replica, store: &mut ReadOnlyStore) -> Result<&'a Replica, ReplicaError> {
    drop(replica.catch_up(store)?);
    Ok(replica)
}

fn refusal(error: QueryError) -> Result<Refusal, ReplicaError> {
    match error {
        QueryError::UnknownTimeZone(_) => Ok(Refusal::UnknownTimeZone),
        QueryError::DatesOutOfOrder(_) => Ok(Refusal::DatesOutOfOrder),
        QueryError::PeriodTooLong => Ok(Refusal::PeriodTooLong),
        QueryError::DateOutOfRange(_) => Ok(Refusal::DateOutOfRange),
        QueryError::GroupNotFound => {
            tracing::error!("{error}");
            Ok(Refusal::GroupNotFound)
        }
        QueryError::TotalTooLarge => Ok(Refusal::TotalTooLarge),
        QueryError::OutOfStep => Err(ReplicaError::OutOfStep),
        QueryError::Store(error) => Err(ReplicaError::Store(error)),
        QueryError::DuckDb(error) => Err(ReplicaError::DuckDb(error)),
    }
}

fn open_copy(files: &Files, store: &mut ReadOnlyStore) -> Result<Replica, ReplicaError> {
    let started = Instant::now();
    let opened = loop {
        match Replica::open(&files.copy, store) {
            Err(ReplicaError::InUse) if started.elapsed() < files.copy_wait => thread::sleep(TIME_BETWEEN_TRIES),
            result => break result?,
        }
    };
    if let Some(reason) = &opened.rebuilt {
        tracing::info!(reason = name(reason), "the analytics copy was rebuilt");
    }
    Ok(opened.replica)
}

fn name(reason: &RebuildReason) -> &'static str {
    match reason {
        RebuildReason::Missing => "missing",
        RebuildReason::Damaged(_) => "damaged",
        RebuildReason::MarkedAsDamaged => "marked as damaged",
        RebuildReason::Unfinished => "unfinished",
        RebuildReason::OtherLayout => "other layout",
        RebuildReason::OtherSchemaVersion => "other schema version",
        RebuildReason::OtherHistory => "other history",
        RebuildReason::Drifted(_) => "drifted",
    }
}

fn send(output: &mut impl Write, reply: &impl Serialize) -> Result<(), WorkerError> {
    let frame = match Frame::new(reply) {
        Err(FrameError::TooLarge) => Frame::new(&Reply::Refused(Refusal::AnswerTooLarge)),
        frame => frame,
    };
    frame
        .and_then(|frame| Ok(frame.write(output)?))
        .map_err(WorkerError::Output)
}
