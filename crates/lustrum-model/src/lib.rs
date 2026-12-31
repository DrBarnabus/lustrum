pub mod activity;
mod batch;
mod choices;
mod defect;
mod efficiency;
mod filter;
pub mod findings;
mod live;
mod named;
mod overview;
mod price;
mod report;
mod search;
mod session;
mod sessions;
mod source;
mod status;
mod tools;
mod totals;

pub use batch::{
    Batch, ClientRequest, Compaction, Location, Message, ModelCall, ModelCallKind, Outcome, Positions, Project,
    RecordedTotal, RecordedUsage, RequestPurpose, Session, SkipReason, Skipped, SkippedCount, StartedBy, Thread,
    ThreadId, ThreadKey, Tokens, Tool, ToolCall, ToolKind, ToolResult, ToolStart, Turn, TurnSpan,
};
pub use choices::{FilterOptions, WorktreeOption};
pub use defect::{Defect, Measure};
pub use efficiency::{
    Avoidable, Compactions, Efficiency, EfficiencyBucket, EfficiencyRequest, NamedSession, NamedSubagent, RuleFindings,
    SessionCompaction,
};
pub use filter::{DateRange, Filter, Hour, NotAnHour, Period, ProjectKey, ThreadKind, Weekday};
pub use findings::{Evidence, Finding, Involved, LONGEST_CALL_MS, Rule};
pub use live::{
    LiveEvent, LiveEventKind, LivePicture, LiveSession, LiveSessionUpdate, LiveState, LiveUpdate, PicturedSession,
    ThreadAtWork,
};
pub use overview::{
    ActivityHeatmap, BreakdownRow, BucketSize, ConcurrentSessions, CostBucket, CostSeries, CostStack, Overview,
    OverviewRequest, PreviousPeriod, SessionPeak, StackBy,
};
pub use price::{
    ListedPrice, LongContext, Price, PriceCheck, PriceCheckFailure, PriceCheckProblem, PriceOrigin, PricesRequest,
    TokenRates,
};
pub use report::{
    Dimension, Report, ReportRequest, ResultSizes, ToolReport, ToolRow, ToolTime, ToolTotals, UsageReport, UsageRow,
};
pub use search::{FindSessionsRequest, FoundSession};
pub use session::{
    CompactionDetail, ContextSize, SessionDetail, SessionRequest, ThreadDetail, TimeSpan, ToolCallDetail,
    TranscriptLocation, TurnDetail,
};
pub use sessions::{Direction, SessionColumn, SessionKey, SessionPage, SessionRow, SessionsRequest};
pub use source::{CLAUDE_CODE, Following, PollReason, Remaining, Source, SourceItem, SourceMode, SourceState};
pub use status::{
    ConfigurationProblem, ConfigurationProblemKind, ConfigurationStatus, ConfigurationWarning,
    ConfigurationWarningKind, FirstOf, MalformedLines, Place, PricesProblem, PricesStatus, ReindexRequest,
    ServiceFolders, ServiceStatus, SourceStatus, StoringFailure, StoringFailureReason, UnknownType, Unreadable,
    UnreadableError, UpdateCheckProblem, UpdateProblem, UpdateStatus, WaitingConfiguration, WaitingReason,
};
pub use tools::{
    CallList, DescriptorChoice, DescriptorOrder, DescriptorRow, ListedCall, ToolBucket, ToolDetail, ToolRequest,
    ToolSeries,
};
pub use totals::{Cost, Group, Totals, Usage, UsageSum};

/// Milliseconds since the Unix epoch, in UTC.
pub type Timestamp = i64;

fn share(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then(|| part as f64 / whole as f64)
}
