use lustrum_model::{
    Efficiency, EfficiencyRequest, FilterOptions, FindSessionsRequest, FoundSession, ListedPrice, LiveUpdate, Overview,
    OverviewRequest, PricesRequest, Project, ReindexRequest, Report, ReportRequest, ServiceStatus, SessionDetail,
    SessionPage, SessionRequest, SessionsRequest, Timestamp, ToolDetail, ToolRequest,
};
use serde::{Deserialize, Serialize};

/// Far lower than for answers, because the service holds the requests of all its clients at once.
pub const MAX_REQUEST_BYTES: u32 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientMessage {
    /// Chosen by the client, which must not use it again while it can still get answers to it.
    pub id: u64,
    /// Ends whatever was last asked in the same slot of the same connection, unless it has been answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    pub request: Request,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// Answered at once, whatever else the service is doing.
    #[serde(rename = "status")]
    Status,
    #[serde(rename = "overview")]
    Overview(OverviewRequest),
    #[serde(rename = "report")]
    Report(ReportRequest),
    #[serde(rename = "sessions")]
    Sessions(SessionsRequest),
    /// Answered without the analytics, so also while they are being prepared.
    #[serde(rename = "session")]
    Session(SessionRequest),
    /// One tool. The table of all of them is a report by tool.
    #[serde(rename = "tool")]
    Tool(ToolRequest),
    /// The prices in use and those that are known to start later. Answered without the analytics, but refused with
    /// [`RequestError::Preparing`] until this start's prices are stored. A client asks again after a moment, because no
    /// change need be told of when that ends.
    #[serde(rename = "prices")]
    Prices(PricesRequest),
    /// Every project that a session belongs to, in a stable order. Answered without the analytics.
    #[serde(rename = "projects")]
    Projects,
    /// What a filter can choose from, apart from the projects and sources. Answered without the analytics, but by looking
    /// at every model call, so it isn't meant to be asked at every change.
    #[serde(rename = "filter.options")]
    FilterOptions,
    /// Sessions by their titles, the latest first. Answered without the analytics.
    #[serde(rename = "sessions.find")]
    FindSessions(FindSessionsRequest),
    #[serde(rename = "efficiency")]
    Efficiency(EfficiencyRequest),
    /// Answered at once, and then with [`ServiceMessage::Changed`] whenever stored data has changed, an import begins or ends,
    /// or anything in the status changes. The exception is how much of a source is `remaining`, so a client that shows it
    /// has to ask from time to time. A connection has one subscription, and a new one ends the last.
    #[serde(rename = "changes.subscribe")]
    SubscribeToChanges,
    /// Answered with [`ServiceMessage::Live`], first with every session that is running, and then whenever anything in them
    /// changes, but at most four times a second. Those that a source has open are only known shortly after the service has
    /// started. A connection has one of these subscriptions as well, and a new one ends the last.
    #[serde(rename = "live.subscribe")]
    SubscribeToLive,
    /// Answered as soon as it is accepted. The status shows how it is getting on. If one is still running, this one follows
    /// it, together with any others that wait. It is forgotten if the service stops before it has ended.
    #[serde(rename = "admin.reindex")]
    Reindex(ReindexRequest),
    /// Has newer prices looked for in LiteLLM's public list, which is downloaded. Answered as soon as that has begun, or if
    /// it already had, and the status then shows how it went.
    #[serde(rename = "admin.update_prices")]
    UpdatePrices,
    /// Answered with [`ServiceMessage::Stopping`]. The connection ends once the service has released its locks.
    #[serde(rename = "admin.stop")]
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceMessage {
    Answer {
        id: u64,
        freshness: Freshness,
        answer: Answer,
    },
    /// The freshness is the same as before if only the status has news.
    Changed {
        id: u64,
        freshness: Freshness,
    },
    /// The first one has every running session, and each later one everything that has changed since the one before.
    ///
    /// Sessions are read one by one, so nothing is said of how fresh the data is, nor whether an import is under way.
    Live {
        id: u64,
        update: LiveUpdate,
    },
    Error {
        /// `None` if it can't be told what was asked. The connection then closes.
        id: Option<u64>,
        error: RequestError,
    },
    Stopping {
        id: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Status(Box<ServiceStatus>),
    Overview(Box<Overview>),
    Report(Report),
    Sessions(SessionPage),
    Session(Box<SessionDetail>),
    Tool(Box<ToolDetail>),
    Efficiency(Efficiency),
    Prices(Vec<ListedPrice>),
    Projects(Vec<Project>),
    FoundSessions(Vec<FoundSession>),
    FilterOptions(FilterOptions),
    Subscribed,
    Reindexing,
    UpdatingPrices,
}

/// How recent the data is that a message is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Freshness {
    /// When the latest change that is included was stored, or `None` if nothing ever was. The clock can be set back, so
    /// another time means other data, but not that it is newer. The same time means the same data.
    pub changed_at: Option<Timestamp>,
    /// Whether some of what the sources had when the service reached them was still to be stored, so that numbers can be
    /// too low. What can't be read doesn't count, and only the status shows it. A subscriber to changes is told when that
    /// ends.
    pub is_importing: bool,
}

/// Why a request wasn't answered. None of these quote anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum RequestError {
    #[error("a newer request took its place")]
    Superseded,
    #[error("the service is stopping")]
    Stopping,
    #[error("the service doesn't understand the request")]
    NotUnderstood,
    #[error("the request is too large")]
    RequestTooLarge,
    #[error("what the answer needs is still being prepared")]
    Preparing,
    #[error("the answer took too long")]
    TimedOut,
    #[error("the analytics failed")]
    AnalyticsFailed,
    #[error("another program's database is where the analytics keep theirs")]
    AnalyticsBlocked,
    #[error("the answer is too large to send")]
    AnswerTooLarge,
    #[error("there is no such source")]
    UnknownSource,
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
    #[error("there is no such session")]
    UnknownSession,
    #[error("there is no such session in what could be read so far")]
    SessionNotReadYet,
    #[error("the database could not be read")]
    DatabaseFailed,
    #[error("no thread could be started to answer with")]
    OutOfThreads,
}

impl RequestError {
    /// Whether the same request may succeed if it is made again.
    pub fn is_retryable(self) -> bool {
        match self {
            Self::Stopping
            | Self::Preparing
            | Self::TimedOut
            | Self::AnalyticsFailed
            | Self::SessionNotReadYet
            | Self::DatabaseFailed
            | Self::OutOfThreads => true,
            Self::Superseded
            | Self::NotUnderstood
            | Self::RequestTooLarge
            | Self::AnalyticsBlocked
            | Self::AnswerTooLarge
            | Self::UnknownSource
            | Self::UnknownTimeZone
            | Self::DatesOutOfOrder
            | Self::PeriodTooLong
            | Self::DateOutOfRange
            | Self::GroupNotFound
            | Self::TotalTooLarge
            | Self::UnknownSession => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{
        BucketSize, ConfigurationProblemKind, ConfigurationWarningKind, DateRange, Dimension, Direction, Filter,
        Following, Group, LiveEventKind, LiveState, Measure, PollReason, PriceCheckProblem, PriceOrigin, ProjectKey,
        Rule, SessionColumn, SourceMode, SourceState, StackBy, StoringFailureReason, ThreadId, ThreadKind, ToolKind,
        UnreadableError, UpdateCheckProblem, WaitingReason, Weekday,
    };

    use super::*;
    use crate::{PROTOCOL_VERSION, frame::Frame};

    const EXAMPLES: &str = include_str!("examples.jsonl");

    /// If this fails, a message has changed. From the first release on, that needs a new version as well as a new
    /// example, because an older program would misunderstand it.
    #[test]
    fn messages_are_as_in_the_examples_of_this_version() {
        assert_eq!(PROTOCOL_VERSION, 7);
        for example in EXAMPLES.lines() {
            let again = match serde_json::from_str::<ClientMessage>(example) {
                Ok(message) => serde_json::to_string(&message),
                Err(_) => serde_json::to_string(&serde_json::from_str::<ServiceMessage>(example).expect(example)),
            };
            assert_eq!(again.unwrap(), example);
        }
    }

    #[test]
    fn a_request_has_room_for_a_filter_with_a_thousand_projects() {
        let mut filter = Filter::new("Europe/London", DateRange::default());
        let project = |number| ProjectKey {
            root_path: format!("/home/sam/projects/clients/orchard/{number}"),
            host: None,
        };
        filter.projects = (0..1_000).map(|number| Some(project(number))).collect();
        let request = Request::Report(ReportRequest {
            filter,
            by: Dimension::Day,
        });
        let (id, slot) = (1, None);

        assert!(Frame::within(MAX_REQUEST_BYTES, &ClientMessage { id, slot, request }).is_ok());
    }

    #[test]
    fn every_kind_of_message_has_an_example() {
        // None of these compiles with a new kind, which then needs an example.
        let _ = |request| match request {
            Request::Status
            | Request::Overview(_)
            | Request::Report(_)
            | Request::Sessions(_)
            | Request::Session(_)
            | Request::Tool(_)
            | Request::Efficiency(_)
            | Request::Prices(_)
            | Request::Projects
            | Request::FindSessions(_)
            | Request::FilterOptions
            | Request::SubscribeToChanges
            | Request::SubscribeToLive
            | Request::Reindex(_)
            | Request::UpdatePrices
            | Request::Stop => {}
        };
        let _ = |message| match message {
            ServiceMessage::Answer { .. }
            | ServiceMessage::Changed { .. }
            | ServiceMessage::Live { .. }
            | ServiceMessage::Error { .. }
            | ServiceMessage::Stopping { .. } => {}
        };
        let _ = |answer| match answer {
            Answer::Status(_)
            | Answer::Overview(_)
            | Answer::Report(Report::Usage(_) | Report::Tools(_))
            | Answer::Sessions(_)
            | Answer::Session(_)
            | Answer::Tool(_)
            | Answer::Efficiency(_)
            | Answer::Prices(_)
            | Answer::Projects(_)
            | Answer::FoundSessions(_)
            | Answer::FilterOptions(_)
            | Answer::Subscribed
            | Answer::Reindexing
            | Answer::UpdatingPrices => {}
        };
        let _ = |group| match group {
            Group::Day(_)
            | Group::Project(_)
            | Group::Branch { .. }
            | Group::Model(_)
            | Group::Skill(_)
            | Group::MainThread
            | Group::SubagentType(_) => {}
        };
        let _ = |event| match event {
            LiveEventKind::Turn(_)
            | LiveEventKind::ToolCall(_)
            | LiveEventKind::Compaction(_)
            | LiveEventKind::SubagentStarted { .. }
            | LiveEventKind::SubagentEnded { .. } => {}
        };
        let _ = |error| match error {
            RequestError::Superseded
            | RequestError::Stopping
            | RequestError::NotUnderstood
            | RequestError::RequestTooLarge
            | RequestError::Preparing
            | RequestError::TimedOut
            | RequestError::AnalyticsFailed
            | RequestError::AnalyticsBlocked
            | RequestError::AnswerTooLarge
            | RequestError::UnknownSource
            | RequestError::UnknownTimeZone
            | RequestError::DatesOutOfOrder
            | RequestError::PeriodTooLong
            | RequestError::DateOutOfRange
            | RequestError::GroupNotFound
            | RequestError::TotalTooLarge
            | RequestError::UnknownSession
            | RequestError::SessionNotReadYet
            | RequestError::DatabaseFailed
            | RequestError::OutOfThreads => {}
        };
        let _ = |by, stack_by, size| match (by, stack_by, size) {
            (
                Dimension::Day
                | Dimension::Project
                | Dimension::Branch
                | Dimension::Model
                | Dimension::Tool
                | Dimension::Skill
                | Dimension::Subagent,
                StackBy::Model | StackBy::Project,
                BucketSize::Hour | BucketSize::Day | BucketSize::Week | BucketSize::Month,
            ) => {}
        };
        let _ = |direction, thread| match (direction, thread) {
            (Direction::Ascending | Direction::Descending, ThreadId::Main | ThreadId::Subagent(_)) => {}
        };
        let _ = |threads| match threads {
            ThreadKind::MainThread | ThreadKind::SubagentType(Some(_) | None) => {}
        };
        let _ = |following| match following {
            Following::Watching
            | Following::Polling(
                PollReason::Configured
                | PollReason::RemoteFileSystem
                | PollReason::CannotWatch
                | PollReason::MissedChange,
            ) => {}
        };
        for origin in PriceOrigin::ALL {
            assert!(
                EXAMPLES.contains(&format!(r#""origin":"{}""#, origin.name())),
                "{origin:?}"
            );
        }
        let weekdays = serde_json::to_string(Weekday::ALL).unwrap();
        assert!(EXAMPLES.contains(&format!(r#""weekdays":{weekdays}"#)));
        for column in SessionColumn::ALL {
            let name = serde_json::to_string(column).unwrap();
            assert!(EXAMPLES.contains(&format!(r#""sort_by":{name}"#)), "{column:?}");
        }
        for kind in ToolKind::ALL {
            assert!(EXAMPLES.contains(&format!(r#""kind":"{}""#, kind.name())), "{kind:?}");
        }
        for rule in Rule::ALL {
            assert!(
                EXAMPLES.contains(&format!(r#""evidence":{{"{}":"#, rule.name())),
                "{rule:?}"
            );
        }
        for mode in SourceMode::ALL {
            assert!(EXAMPLES.contains(&format!(r#""mode":"{}""#, mode.name())), "{mode:?}");
        }
        for reason in StoringFailureReason::ALL {
            assert!(
                EXAMPLES.contains(&format!(r#""reason":"{}""#, reason.name())),
                "{reason:?}"
            );
        }
        for kind in ConfigurationProblemKind::ALL {
            assert!(EXAMPLES.contains(&format!(r#""kind":"{}""#, kind.name())), "{kind:?}");
        }
        for kind in ConfigurationWarningKind::ALL {
            assert!(EXAMPLES.contains(&format!(r#""kind":"{}""#, kind.name())), "{kind:?}");
        }
        for problem in PriceCheckProblem::ALL {
            let example = format!(r#""problem":{{"at":1798297230000,"kind":"{}""#, problem.name());
            assert!(EXAMPLES.contains(&example), "{problem:?}");
        }
        for problem in UpdateCheckProblem::ALL {
            let example = format!(
                r#""checked_at":1798297230000,"problem":{{"at":1798300830000,"kind":"{}""#,
                problem.name()
            );
            assert!(EXAMPLES.contains(&example), "{problem:?}");
        }
        for reason in WaitingReason::ALL {
            assert!(
                EXAMPLES.contains(&format!(r#""reason":"{}""#, reason.name())),
                "{reason:?}"
            );
        }
        for error in UnreadableError::ALL {
            assert!(
                EXAMPLES.contains(&format!(r#""error":"{}""#, error.name())),
                "{error:?}"
            );
        }
        for measure in Measure::ALL {
            let name = serde_json::to_string(&measure).unwrap();
            assert!(EXAMPLES.contains(&format!(r#""measure":{name}"#)), "{measure:?}");
        }
        for state in LiveState::ALL {
            assert!(
                EXAMPLES.contains(&format!(r#""state":"{}""#, state.name())),
                "{state:?}"
            );
        }
        for state in SourceState::ALL {
            assert!(
                EXAMPLES.contains(&format!(r#""state":"{}""#, state.name())),
                "{state:?}"
            );
        }
    }
}
