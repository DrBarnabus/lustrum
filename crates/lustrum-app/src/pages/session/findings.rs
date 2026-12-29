use jiff::tz::TimeZone;
use lustrum_format::{count, duration, exact_count, money, one_line, size};
use lustrum_model::{Evidence, Finding, LONGEST_CALL_MS, SessionDetail, ThreadId, ToolKind};

use crate::timeline::{clock, thread_name};

pub struct Words {
    pub title: String,
    pub detail: String,
    /// The whole of what the title shortens to a file name.
    pub path: Option<String>,
}

pub fn words(finding: &Finding, session: &SessionDetail, zone: &TimeZone) -> Words {
    let when = when(finding, session, zone);
    let place = finding.thread.as_ref().map(|thread| name_of(thread, session));
    let here = match &place {
        Some(place) => format!("{place}, {when}"),
        None => when,
    };
    let mut path = None;
    let (title, mut detail) = match &finding.evidence {
        Evidence::RepeatedFailure {
            tool,
            descriptor,
            failures,
        } => {
            let times = exact_count(*failures);
            let title = match telling(tool, descriptor.as_deref()) {
                Some(descriptor) if is_shell(session, tool) => format!("{descriptor} failed {times} times in a row"),
                Some(descriptor) => {
                    let short = shortened(session, tool, descriptor, &mut path);
                    format!("{tool} of {short} failed {times} times in a row")
                }
                None => format!("{} failed {times} times", unnamed(session, tool, descriptor.as_deref())),
            };
            (title, here)
        }
        Evidence::OversizedResult {
            tool,
            results: 1,
            largest_bytes,
            ..
        } => (format!("{tool} returned a result of {}", size(*largest_bytes)), here),
        Evidence::OversizedResult {
            tool,
            results,
            largest_bytes,
            total_bytes,
        } => (
            format!(
                "{} large results of {tool}, {} in all",
                exact_count(*results),
                size(*total_bytes)
            ),
            format!("{here}, the largest {}", size(*largest_bytes)),
        ),
        Evidence::RepeatedRead {
            path: read,
            reads,
            result_bytes,
        } => (
            format!("{} was read {} times", file_name(read), exact_count(*reads)),
            format!("{here}, {} each", size(*result_bytes)),
        ),
        Evidence::LowCacheHit { messages, .. } => {
            (format!("Low cache hit rate in {}", number(*messages, "message")), here)
        }
        Evidence::ContextPressure {
            compactions,
            in_subagents,
            largest_tokens_before,
        } => {
            let mut title = number(*compactions, "compaction");
            if *in_subagents > 0 {
                title = format!("{title}, {} in subagents", exact_count(*in_subagents));
            }
            let detail = largest_tokens_before.map_or_else(
                || "No context size is known".to_owned(),
                |tokens| format!("The largest context before one was {}", count(tokens)),
            );
            (title, detail)
        }
        Evidence::SlowTool {
            tool,
            descriptor,
            calls,
            longest_ms,
            ..
        } => {
            let call = match telling(tool, descriptor.as_deref()) {
                Some(descriptor) if is_shell(session, tool) => format!(" of {descriptor}"),
                Some(descriptor) => {
                    let short = shortened(session, tool, descriptor, &mut path);
                    format!(" of {tool} ({short})")
                }
                None => format!(" of {}", unnamed(session, tool, descriptor.as_deref())),
            };
            let title = format!(
                "{}{call} took over {} minutes",
                number(*calls, "call"),
                LONGEST_CALL_MS / 60_000
            );
            let longest = duration(*longest_ms);
            let detail = if *calls == 1 {
                format!("{here}, {longest}")
            } else {
                format!("{here}, the longest {longest}")
            };
            (title, detail)
        }
    };
    let cost = match (finding.avoidable_nanodollars, &finding.evidence) {
        (Some(cost), _) => Some(format!("At most {} avoidable", money(cost))),
        (None, Evidence::LowCacheHit { .. }) => Some("What could have been saved isn't known".to_owned()),
        (None, _) => None,
    };
    if let Some(cost) = cost {
        detail = format!("{detail}. {cost}");
    }
    if let Evidence::RepeatedRead { path: read, .. } = &finding.evidence {
        path = Some(read.clone());
    }
    let line = |text: String| one_line(&text).into_owned();
    Words {
        title: line(title),
        detail: line(detail),
        path: path.map(line),
    }
}

/// The descriptor, if it says more than the tool's name does.
fn telling<'a>(tool: &str, descriptor: Option<&'a str>) -> Option<&'a str> {
    descriptor.filter(|descriptor| *descriptor != tool)
}

fn kind_of(session: &SessionDetail, tool: &str) -> Option<ToolKind> {
    let row = session.tools.iter().find(|row| row.tool.name == tool)?;
    Some(row.tool.kind)
}

fn is_shell(session: &SessionDetail, tool: &str) -> bool {
    kind_of(session, tool) == Some(ToolKind::Shell)
}

/// Splits at both separators, because a session of another machine can be read.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path)
}

/// Files by their name, with the path kept for the hover text.
fn shortened<'a>(session: &SessionDetail, tool: &str, descriptor: &'a str, path: &mut Option<String>) -> &'a str {
    match kind_of(session, tool) {
        Some(ToolKind::FileRead | ToolKind::FileEdit) => {
            *path = Some(descriptor.to_owned());
            file_name(descriptor)
        }
        _ => descriptor,
    }
}

/// A shell command whose program isn't certain has the name of the shell as its descriptor.
fn unnamed(session: &SessionDetail, tool: &str, descriptor: Option<&str>) -> String {
    match descriptor {
        Some(_) if is_shell(session, tool) => format!("{tool} (command not known)"),
        _ => tool.to_owned(),
    }
}

fn number(count: u64, what: &str) -> String {
    let ending = if count == 1 { "" } else { "s" };
    format!("{} {what}{ending}", exact_count(count))
}

fn name_of(thread: &ThreadId, session: &SessionDetail) -> String {
    let detail = session.threads.iter().find(|detail| detail.thread == *thread);
    detail.map_or_else(|| "Subagent".to_owned(), |detail| thread_name(detail).into_owned())
}

/// With the day, if the session has several.
fn when(finding: &Finding, session: &SessionDetail, zone: &TimeZone) -> String {
    let day = |at| clock(at, zone, "%F");
    let ends = [session.summary.started_at, session.ended_at];
    let has_several_days = match ends {
        [Some(started), Some(ended)] => day(started) != day(ended),
        _ => day(finding.first_at) != day(finding.last_at),
    };
    let pattern = if has_several_days { "%-d %b %H:%M" } else { "%H:%M" };
    let [first, last] = [finding.first_at, finding.last_at].map(|at| clock(at, zone, pattern));
    if first == last {
        first
    } else {
        format!("{first} to {last}")
    }
}
