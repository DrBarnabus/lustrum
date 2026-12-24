use lustrum_store::Position;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Request {
    /// Applies everything committed so far, and says how far that is.
    CatchUp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Answer {
    CaughtUp(CopyPosition),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyPosition {
    pub write_run: Option<i64>,
    pub change_number: i64,
}

impl From<Position> for CopyPosition {
    fn from(position: Position) -> Self {
        Self {
            write_run: position.write_run,
            change_number: position.change_number,
        }
    }
}

/// Everything a worker says: `Ready` or `Failed` once it has opened the copy, then one reply to each request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    Ready,
    Answered(Answer),
    Refused(Refusal),
    /// The last thing a worker says before it exits.
    Failed(Failure),
}

/// Why a request will never be answered, though the worker can still answer others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[non_exhaustive]
pub enum Refusal {
    #[error("the answer is too large to send")]
    AnswerTooLarge,
}

/// Why a worker had to stop. A new one may well succeed, except where a SQLite database is in the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[non_exhaustive]
pub enum Failure {
    #[error("the analytics copy is still in use by another process")]
    CopyInUse,
    #[error("the analytics copy could not be used")]
    Copy,
    #[error("the main database could not be read")]
    Database,
    #[error("a SQLite database is where the analytics copy should be")]
    SqliteDatabase,
}
