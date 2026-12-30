use std::{sync::Arc, time::Duration};

use jiff::Timestamp;
use lustrum_model::{
    Efficiency, EfficiencyRequest, Filter, FilterOptions, FindSessionsRequest, FoundSession, Overview, OverviewRequest,
    Project, Report, ReportRequest, ServiceStatus, SessionDetail, SessionPage, SessionRequest, SessionsRequest,
    StackBy, ToolDetail, ToolRequest,
};
use lustrum_protocol::{FromAnswer, Request};

/// What a [`Panel`](super::Panel) asks. Two that are equal have the same answer, unless the data has changed.
pub trait Question: Clone + PartialEq + 'static {
    type Answer: FromAnswer + 'static;

    const RENEWAL: Renewal = Renewal::WhenDataChanges;

    /// Whether the service has the answer in memory, so that one which doesn't give it at once isn't well.
    const IS_IN_MEMORY: bool = false;

    fn request(&self, now: Timestamp) -> Request;

    /// When to ask again although nobody tells of a change.
    fn asks_again_after(_: &Self::Answer) -> Option<Duration> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renewal {
    WhenDataChanges,
    /// Also when only the status of the service has news.
    WhenAnythingChanges,
    /// Only by [`Panel::ask_again`](super::Panel::ask_again).
    WhenTold,
}

/// An [`OverviewRequest`] whose present moment is that of asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskOverview {
    pub filter: Filter,
    pub stack_by: StackBy,
}

impl Question for AskOverview {
    type Answer = Overview;

    fn request(&self, now: Timestamp) -> Request {
        Request::Overview(OverviewRequest {
            filter: self.filter.clone(),
            stack_by: self.stack_by,
            now: now.as_millisecond(),
        })
    }
}

impl Question for ReportRequest {
    type Answer = Report;

    fn request(&self, _: Timestamp) -> Request {
        Request::Report(self.clone())
    }
}

impl Question for ToolRequest {
    type Answer = ToolDetail;

    fn request(&self, _: Timestamp) -> Request {
        Request::Tool(self.clone())
    }
}

impl Question for EfficiencyRequest {
    type Answer = Efficiency;

    fn request(&self, _: Timestamp) -> Request {
        Request::Efficiency(self.clone())
    }
}

impl Question for SessionsRequest {
    type Answer = SessionPage;

    fn request(&self, _: Timestamp) -> Request {
        Request::Sessions(self.clone())
    }
}

impl Question for SessionRequest {
    type Answer = Arc<SessionDetail>;

    fn request(&self, _: Timestamp) -> Request {
        Request::Session(self.clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskProjects;

impl Question for AskProjects {
    type Answer = Vec<Project>;

    const RENEWAL: Renewal = Renewal::WhenTold;

    fn request(&self, _: Timestamp) -> Request {
        Request::Projects
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskFilterOptions;

impl Question for AskFilterOptions {
    type Answer = FilterOptions;

    const RENEWAL: Renewal = Renewal::WhenTold;

    fn request(&self, _: Timestamp) -> Request {
        Request::FilterOptions
    }
}

impl Question for FindSessionsRequest {
    type Answer = Vec<FoundSession>;

    const RENEWAL: Renewal = Renewal::WhenTold;

    fn request(&self, _: Timestamp) -> Request {
        Request::FindSessions(self.clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskStatus;

impl Question for AskStatus {
    type Answer = ServiceStatus;

    const RENEWAL: Renewal = Renewal::WhenAnythingChanges;

    const IS_IN_MEMORY: bool = true;

    fn request(&self, _: Timestamp) -> Request {
        Request::Status
    }

    /// The service doesn't tell how an import gets on.
    fn asks_again_after(status: &ServiceStatus) -> Option<Duration> {
        let is_importing = status.sources.iter().any(|source| {
            let remaining = source.remaining.unwrap_or_default();
            source.up_to_date_since.is_none() && remaining.files > 0
        });
        is_importing.then_some(Duration::from_secs(1))
    }
}
