//! What the top of the page says about a session, and how amounts are written anywhere on it.

use gpui_kit::SharedString;
use jiff::tz::TimeZone;
use lustrum_format::{count, duration, exact_count, exact_duration, exact_money, money, money_with_cents, percentage};
use lustrum_model::{CLAUDE_CODE, Cost, SessionDetail, ThreadDetail, ThreadId, Timestamp};

use crate::timeline::clock;

pub const NOT_KNOWN: &str = "Not known";
const NO_PRICE: &str = "No price";

pub fn title(session: &SessionDetail) -> SharedString {
    let title = session.summary.title.clone();
    title.map_or_else(|| "Session without a title".into(), SharedString::from)
}

/// Starts with "≥" if some of what was used has no price.
pub fn cost(cost: Cost) -> String {
    written_cost(cost, money)
}

fn written_cost(cost: Cost, written: fn(u64) -> String) -> String {
    match cost.nanodollars {
        None => NO_PRICE.to_owned(),
        Some(nanodollars) if cost.unpriced_tokens > 0 => format!("≥ {}", written(nanodollars)),
        Some(nanodollars) => written(nanodollars),
    }
}

pub fn exact_cost(cost: Cost) -> String {
    let written = written_cost(cost, exact_money);
    if cost.unpriced_tokens > 0 {
        format!(
            "{written}, without {} tokens that have no price",
            exact_count(cost.unpriced_tokens)
        )
    } else {
        written
    }
}

pub fn facts(session: &SessionDetail, now: Option<Timestamp>, zone: &TimeZone) -> Vec<Fact> {
    let summary = &session.summary;
    let project = summary.project.as_ref().map_or_else(
        || "Project not known".to_owned(),
        |project| match &project.host {
            Some(host) => format!("{} on {host}", project.display_name),
            None => project.display_name.clone(),
        },
    );
    let mut facts = vec![Fact::Project(project)];
    if summary.branches.is_empty() {
        facts.push(Fact::Other("Branch not known".to_owned()));
    }
    facts.extend(summary.branches.iter().cloned().map(Fact::Branch));
    facts.push(Fact::Other(period(summary.started_at, session.ended_at, now, zone)));
    let agent = match summary.session.agent_type.as_str() {
        CLAUDE_CODE => "Claude Code",
        other => other,
    };
    facts.push(Fact::Other(match &session.client_version {
        Some(version) => format!("{agent} {version}"),
        None => format!("{agent}, version not known"),
    }));
    facts
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact {
    Project(String),
    Branch(String),
    Other(String),
}

fn period(started: Option<Timestamp>, ended: Option<Timestamp>, now: Option<Timestamp>, zone: &TimeZone) -> String {
    const DATE: &str = "%a %-d %b %Y";
    let written = |at| clock(at, zone, &format!("{DATE}, %H:%M"));
    let Some(started) = started else {
        return "Time not known".to_owned();
    };
    let ended = match (now, ended) {
        (Some(_), _) => "now".to_owned(),
        (None, None) => return format!("Began {}, end not known", written(started)),
        (None, Some(ended)) if clock(ended, zone, DATE) == clock(started, zone, DATE) => clock(ended, zone, "%H:%M"),
        (None, Some(ended)) => written(ended),
    };
    format!("{} to {ended}", written(started))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Headline {
    pub label: &'static str,
    pub value: String,
    pub second: String,
    pub exact: String,
}

pub fn headlines(session: &SessionDetail) -> [Headline; 7] {
    [
        total_cost(session),
        unattributed(session),
        tokens(session),
        active_time(session),
        subagents(session),
        tool_calls(session),
        context_size(session),
    ]
}

fn headline(label: &'static str, value: String, second: String, exact: String) -> Headline {
    Headline {
        label,
        value,
        second,
        exact,
    }
}

fn total_cost(session: &SessionDetail) -> Headline {
    let usage = session.summary.usage;
    let main = session.threads.iter().find(|thread| thread.thread == ThreadId::Main);
    let second = if usage.cost.unpriced_tokens > 0 {
        format!("{} unpriced", count(usage.cost.unpriced_tokens))
    } else if session.summary.subagents == 0 {
        "All in the main thread".to_owned()
    } else {
        let of_main = main.and_then(|main| main.usage.cost.nanodollars);
        let share = of_main
            .zip(usage.cost.nanodollars.filter(|all| *all > 0))
            .map(|(main, all)| main as f64 / all as f64);
        share.map_or_else(String::new, |share| {
            format!("{} in the main thread", percentage(Some(share)))
        })
    };
    headline(
        "Cost, API-equivalent",
        written_cost(usage.cost, money_with_cents),
        second,
        exact_cost(usage.cost),
    )
}

fn unattributed(session: &SessionDetail) -> Headline {
    const LABEL: &str = "Unattributed cost";
    let computed = session.summary.usage.cost;
    let Some(difference) = session.unattributed_nanodollars else {
        let why = if computed.unpriced_tokens > 0 {
            "Some usage has no price"
        } else {
            "No total to compare with"
        };
        return headline(LABEL, NOT_KNOWN.to_owned(), why.to_owned(), why.to_owned());
    };
    let sign = if difference < 0 { "-" } else { "" };
    let amount = difference.unsigned_abs();
    let recorded = computed
        .nanodollars
        .map(|computed| computed.saturating_add_signed(difference));
    headline(
        LABEL,
        format!("{sign}{}", money_with_cents(amount)),
        recorded.map_or_else(String::new, |recorded| format!("of {} recorded", money(recorded))),
        format!("{sign}{}", exact_money(amount)),
    )
}

fn tokens(session: &SessionDetail) -> Headline {
    let tokens = session.summary.usage.tokens;
    let second = tokens.cache_hit_rate().map_or_else(
        || "Cache hit rate not known".to_owned(),
        |rate| format!("{} cache hit rate", percentage(Some(rate))),
    );
    let exact = format!("{} tokens", exact_count(tokens.total()));
    headline("Tokens", count(tokens.total()), second, exact)
}

fn active_time(session: &SessionDetail) -> Headline {
    let active = session.summary.active_ms;
    let all = session
        .summary
        .started_at
        .zip(session.ended_at)
        .map(|(start, end)| u64::try_from(end - start).unwrap_or(0));
    headline(
        "Active time",
        duration(active),
        all.map_or_else(
            || "End not known".to_owned(),
            |all| format!("of {} in all", duration(all)),
        ),
        exact_duration(active),
    )
}

fn subagents(session: &SessionDetail) -> Headline {
    let number = session.summary.subagents;
    let combined = session.combined_subagent_ms;
    let written = |written: fn(u64) -> String| match number {
        0 => String::new(),
        _ => format!("{} combined", written(combined)),
    };
    headline(
        "Subagents",
        exact_count(number),
        written(duration),
        written(exact_duration),
    )
}

fn tool_calls(session: &SessionDetail) -> Headline {
    let summary = &session.summary;
    let denied: u64 = session.tools.iter().map(|row| row.totals.denied).sum();
    let mut second = format!("{} failed", exact_count(summary.failed_tool_calls));
    if denied > 0 {
        second = format!("{second}, {} denied", exact_count(denied));
    }
    let exact = format!("{} tool calls", exact_count(summary.tool_calls));
    headline("Tool calls", exact_count(summary.tool_calls), second, exact)
}

fn context_size(session: &SessionDetail) -> Headline {
    let of = |thread: &ThreadDetail| thread.compactions.len() as u64;
    let compactions: u64 = session.threads.iter().map(of).sum();
    let subagents = session.threads.iter().filter(|thread| thread.thread != ThreadId::Main);
    let in_subagents: u64 = subagents.map(of).sum();
    let mut second = match compactions {
        0 => "No compactions".to_owned(),
        1 => "1 compaction".to_owned(),
        more => format!("{} compactions", exact_count(more)),
    };
    if in_subagents > 0 {
        second = format!("{second}, {} in subagents", exact_count(in_subagents));
    }
    let tokens = session.context_tokens;
    headline(
        "Context size",
        tokens.map_or_else(|| NOT_KNOWN.to_owned(), count),
        second,
        tokens.map_or_else(
            || NOT_KNOWN.to_owned(),
            |tokens| format!("{} tokens", exact_count(tokens)),
        ),
    )
}
