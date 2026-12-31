use jiff::{Timestamp as Moment, ToSpan};
use lustrum_model::{
    CallList, DateRange, DescriptorChoice, DescriptorOrder, Dimension, Direction, EfficiencyRequest, Filter, Group,
    Hour, Overview, OverviewRequest, ProjectKey, ReportRequest, SessionColumn, SessionsRequest, StackBy, ThreadKind,
    Timestamp, ToolRequest, Weekday,
};
use lustrum_query::worker::Request;

use crate::{error::Error, events::EventsByDay};

pub const NO_RANGE: &str = "none";

pub const TIME_ZONE: &str = "Europe/London";

const DIMENSIONS: [(&str, Dimension); 7] = [
    ("report by day", Dimension::Day),
    ("report by project", Dimension::Project),
    ("report by branch", Dimension::Branch),
    ("report by model", Dimension::Model),
    ("report by tool", Dimension::Tool),
    ("report by skill", Dimension::Skill),
    ("report by subagent", Dimension::Subagent),
];

const SESSION_ORDERS: [(&str, SessionColumn); 3] = [
    ("sessions by start", SessionColumn::StartedAt),
    ("sessions by active time", SessionColumn::ActiveMs),
    ("sessions by tool calls", SessionColumn::ToolCalls),
];
const SESSIONS_ON_A_PAGE: u32 = 50;
/// Unless `--limit` says otherwise.
const ROWS_OF_A_COMMAND: u32 = 10;

/// Bash has the most calls in the dataset, and Read the most descriptors. The first two are what is asked first, and
/// the others sort and list by what has to be worked out for every descriptor or counted apart.
const SELECTED_TOOLS: [(&str, &str, DescriptorOrder, CallList); 4] = [
    ("tool Bash", "Bash", DescriptorOrder::Calls, CallList::Slowest),
    ("tool Read", "Read", DescriptorOrder::Calls, CallList::Slowest),
    (
        "tool Bash, failed, by failure rate",
        "Bash",
        DescriptorOrder::FailureRate,
        CallList::Failed,
    ),
    (
        "tool Read, largest results, by p95",
        "Read",
        DescriptorOrder::P95,
        CallList::LargestResults,
    ),
];

#[derive(Debug, Clone)]
pub struct Question {
    pub range: &'static str,
    pub name: &'static str,
    /// In the range, whatever filter the request has.
    pub events: u64,
    /// In the previous period, if the request reads it as well.
    pub events_before: Option<u64>,
    /// Asked one after the other, and timed together.
    pub requests: Vec<Request>,
    pub is_slow: bool,
}

pub fn catch_up(name: &'static str) -> Question {
    Question {
        range: NO_RANGE,
        name,
        events: 0,
        events_before: None,
        requests: vec![Request::CatchUp],
        is_slow: false,
    }
}

pub fn overview(dates: DateRange, now: Timestamp) -> Request {
    overview_of(Filter::new(TIME_ZONE, dates), now)
}

fn overview_of(filter: Filter, now: Timestamp) -> Request {
    Request::Overview(OverviewRequest {
        filter,
        stack_by: StackBy::Model,
        now,
    })
}

pub fn last_days(days: i32, now: Timestamp) -> Result<DateRange, Error> {
    let today = Moment::from_millisecond(now)?.in_tz(TIME_ZONE)?.date();
    Ok(DateRange {
        first: Some(today.checked_sub((days - 1).days())?),
        last: Some(today),
    })
}

/// The one with the most active time.
fn busiest_hour(everything: &Overview) -> Option<(Weekday, Hour)> {
    let rows = Weekday::ALL.iter().zip(&everything.activity.active_ms);
    let cells = rows.flat_map(|(&weekday, hours)| {
        let hours = (0..).map_while(|hour| Hour::try_from(hour).ok()).zip(hours);
        hours.map(move |(hour, active_ms)| (active_ms, weekday, hour))
    });
    let busiest = cells.max_by_key(|(active_ms, ..)| *active_ms);
    busiest.map(|(_, weekday, hour)| (weekday, hour))
}

/// What `lustrum report --by session` asks.
fn report_by_session(filter: &Filter) -> Vec<Request> {
    let sessions = SessionsRequest {
        filter: filter.clone(),
        sort_by: SessionColumn::Cost,
        direction: Direction::Descending,
        offset: 0,
        limit: ROWS_OF_A_COMMAND,
        with_totals: true,
    };
    vec![Request::Sessions(sessions)]
}

/// What `lustrum tool Bash` asks.
fn tool_bash(filter: &Filter) -> Vec<Request> {
    let tools = ReportRequest {
        filter: filter.clone(),
        by: Dimension::Tool,
    };
    let tool = ToolRequest {
        filter: filter.clone(),
        name: "Bash".to_owned(),
        descriptor: DescriptorChoice::Any,
        descriptors_by: DescriptorOrder::TotalTime,
        calls: CallList::Slowest,
    };
    vec![Request::Report(tools), Request::Tool(tool)]
}

/// `everything` is the answer to an overview of all time, which names the busiest project, model, subagent type and hour
/// of the week.
pub fn questions(now: Timestamp, events: &EventsByDay, everything: &Overview) -> Result<Vec<Question>, Error> {
    let project = everything.by_project.iter().find_map(|row| match &row.group {
        Group::Project(Some(project)) => Some(ProjectKey {
            root_path: project.root_path.clone(),
            host: project.host.clone(),
        }),
        _ => None,
    });
    let model = everything.by_model.iter().find_map(|row| match &row.group {
        Group::Model(Some(model)) => Some(model.clone()),
        _ => None,
    });
    let subagent_type = everything.by_subagent.iter().find_map(|row| match &row.group {
        Group::SubagentType(Some(name)) => Some(ThreadKind::SubagentType(Some(name.clone()))),
        _ => None,
    });
    let (Some(project), Some(model), Some(subagent_type), Some((weekday, hour))) =
        (project, model, subagent_type, busiest_hour(everything))
    else {
        return Err(Error::Unexpected(
            "the dataset has no project, model, subagent type or hour",
        ));
    };

    let busiest_week = events.busiest_week()?;
    let mut questions = vec![
        catch_up("catch up only"),
        Question {
            range: "busiest 7 days",
            name: "overview",
            events: events.within(busiest_week),
            events_before: events.before(busiest_week)?,
            requests: vec![overview(busiest_week, now)],
            is_slow: false,
        },
    ];
    for (range, dates, is_slow) in [
        ("7 days", last_days(7, now)?, false),
        ("30 days", last_days(30, now)?, false),
        ("all time", DateRange::default(), true),
    ] {
        let (events, events_before) = (events.within(dates), events.before(dates)?);
        let filter = Filter::new(TIME_ZONE, dates);
        let of_project = Filter {
            projects: vec![Some(project.clone())],
            ..filter.clone()
        };
        let of_model = Filter {
            models: vec![Some(model.clone())],
            ..filter.clone()
        };
        let of_hour = Filter {
            weekdays: vec![weekday],
            hours: vec![hour],
            ..filter.clone()
        };
        let of_subagent_type = Filter {
            threads: vec![subagent_type.clone()],
            ..filter.clone()
        };
        let question_of = |name, requests: Vec<Request>| Question {
            range,
            name,
            events,
            events_before: events_before.filter(|_| matches!(requests[..], [Request::Overview(_)])),
            requests,
            is_slow,
        };
        let question = |name, request| question_of(name, vec![request]);
        questions.extend([
            question_of("`lustrum report --by session`", report_by_session(&filter)),
            question_of("`lustrum tool Bash`", tool_bash(&filter)),
        ]);
        questions.extend([
            question("overview", overview_of(filter.clone(), now)),
            question("overview of one project", overview_of(of_project, now)),
            question("overview of one model", overview_of(of_model.clone(), now)),
            question("overview of one hour of one weekday", overview_of(of_hour, now)),
            question("overview of one subagent type", overview_of(of_subagent_type, now)),
        ]);
        questions.extend(DIMENSIONS.map(|(name, by)| {
            let filter = filter.clone();
            question(name, Request::Report(ReportRequest { filter, by }))
        }));
        questions.extend(SESSION_ORDERS.map(|(name, sort_by)| {
            let request = SessionsRequest {
                filter: filter.clone(),
                sort_by,
                direction: Direction::Descending,
                offset: 0,
                limit: SESSIONS_ON_A_PAGE,
                with_totals: false,
            };
            question(name, Request::Sessions(request))
        }));
        questions.extend(SELECTED_TOOLS.map(|(name, tool, descriptors_by, calls)| {
            let request = ToolRequest {
                filter: filter.clone(),
                name: tool.to_owned(),
                descriptor: DescriptorChoice::Any,
                descriptors_by,
                calls,
            };
            question(name, Request::Tool(request))
        }));
        questions.extend([
            question("efficiency", Request::Efficiency(EfficiencyRequest { filter })),
            question(
                "efficiency of one model",
                Request::Efficiency(EfficiencyRequest { filter: of_model }),
            ),
        ]);
    }
    Ok(questions)
}
