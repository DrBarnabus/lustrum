use lustrum_model::{
    Efficiency, EfficiencyRequest, Overview, OverviewRequest, Report, ReportRequest, SessionPage, SessionsRequest,
    Timestamp, ToolDetail, ToolRequest,
};
use lustrum_store::Position;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Request {
    /// Says how far the copy has come. Like every other request, it first applies everything committed so far.
    CatchUp,
    Overview(OverviewRequest),
    Report(ReportRequest),
    Sessions(SessionsRequest),
    Tool(ToolRequest),
    Efficiency(EfficiencyRequest),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Answer {
    CaughtUp(CopyPosition),
    Overview(Box<Overview>),
    Report(Report),
    Sessions(SessionPage),
    Tool(Box<ToolDetail>),
    Efficiency(Efficiency),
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
    Answered {
        answer: Answer,
        /// When the latest change that the answer includes was stored, or `None` if nothing ever was.
        changed_at: Option<Timestamp>,
    },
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
    #[error("there is no such time zone")]
    UnknownTimeZone,
    #[error("the first date is after the last")]
    DatesOutOfOrder,
    #[error("the dates cover too many years")]
    PeriodTooLong,
    #[error("a date is too far in the past or future")]
    DateOutOfRange,
    #[error("a group could not be found for something that was used or done")]
    GroupNotFound,
    #[error("a total is too large")]
    TotalTooLarge,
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
