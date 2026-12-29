use std::{cmp::Reverse, sync::Arc};

use gpui_kit::{
    App, Context, Hsla, InteractiveElement, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement,
    Styled, TestSupportExt, div, px,
};
use lustrum_format::{duration, exact_count, exact_duration, exact_size, one_line, percentage, size as short_size};
use lustrum_model::{
    Cost, Evidence, Finding, Involved, SessionDetail, ThreadDetail, ThreadId, Tool, ToolCallDetail, ToolRow,
};

use super::{
    SessionPage, Shown, findings, said,
    subagents::{Group, groups, own_cost, subagents},
    words::cost,
};
use crate::{
    timeline::{Selection, colour_of, type_name},
    ui::{ActiveColours, Column, Link, LinkList, Row, Table, TextStyles, Tone},
    wording::exact_cost,
};

#[cfg(test)]
thread_local! {
    pub static SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const LEAST_WIDTH_OF_TOOLS: f32 = 474.;
const MOST_WIDTH_OF_TOOLS: f32 = 640.;
const OF_PRICED_PART: &str = "of the priced part only";
const MAY_INCLUDE_WAITING: &str = "May include waiting for permission or for earlier calls";
const SUBAGENTS_WIDTH: f32 = 310.;
const GROUPED_SUBAGENTS_WIDTH: f32 = 350.;
const LEAST_WIDTH_OF_FINDINGS: f32 = 244.;

pub fn tools(shown: &Shown, page: &SessionPage, cx: &App) -> impl IntoElement + use<> {
    let columns = [
        Column::text("Tool"),
        Column::number("Calls", px(53.)),
        Column::number("Failed", px(54.)),
        Column::number("p50", px(58.)),
        Column::number("p95", px(58.)),
        Column::number("Total time", px(77.)),
        Column::number("Results", px(62.)),
    ];
    let rows = shown.detail.tools.iter().map(tool_row);
    let table = Table::new("tools", "Tools", columns, &page.scroll).rows(rows);
    let none = shown.detail.tools.is_empty().then_some("No tool calls");
    section(px(LEAST_WIDTH_OF_TOOLS), table, none, cx)
        .flex_grow(1.)
        .flex_basis(px(LEAST_WIDTH_OF_TOOLS))
        .max_w(px(MOST_WIDTH_OF_TOOLS))
}

fn section(width: gpui_kit::Pixels, table: Table, none: Option<&'static str>, cx: &App) -> gpui_kit::Div {
    div()
        .flex_none()
        .w(width)
        .child(table)
        .children(none.map(|none| said(none).text_color(cx.colours().quiet_text)))
}

fn tool_row(row: &ToolRow) -> Row {
    let totals = row.totals;
    let failed = if totals.failed > 0 { Tone::Failed } else { Tone::Quiet };
    let time =
        |of: fn(lustrum_model::ToolTime) -> u64| totals.time.map_or_else(|| "-".to_owned(), |time| duration(of(time)));
    let is_waiting_counted = totals
        .time
        .is_some_and(|time| time.exactly_timed_calls < totals.succeeded + totals.failed);
    let mark = if is_waiting_counted { "*" } else { "" };
    let results = totals.results.map(|results| results.total_bytes);
    let cells = [
        (tool_name(&row.tool), Tone::Plain),
        (exact_count(totals.calls), Tone::Plain),
        (exact_count(totals.failed), failed),
        (format!("{}{mark}", time(|time| time.p50_ms)), Tone::Plain),
        (format!("{}{mark}", time(|time| time.p95_ms)), Tone::Plain),
        (format!("{}{mark}", time(|time| time.total_ms)), Tone::Plain),
        (results.map_or_else(|| "-".to_owned(), short_size), Tone::Plain),
    ];
    let mut details = vec![
        ("Calls", exact_count(totals.calls)),
        ("Failed", exact_count(totals.failed)),
    ];
    if totals.denied > 0 {
        details.push(("Denied", exact_count(totals.denied)));
    }
    match totals.time {
        Some(time) => details.extend([
            ("p50", exact_duration(time.p50_ms)),
            ("p95", exact_duration(time.p95_ms)),
            ("Total time", exact_duration(time.total_ms)),
        ]),
        None => details.push(("Time", "No call ran and finished".to_owned())),
    }
    if let Some(bytes) = results {
        details.push(("Results", exact_size(bytes)));
    }
    if row.tool.mcp_server.is_some() {
        details.push(("Full name", one_line(&row.tool.name).into_owned()));
    }
    if is_waiting_counted {
        details.push(("*", MAY_INCLUDE_WAITING.to_owned()));
    }
    let mut element = Row::new(SharedString::from(format!("tool {}", row.tool.name)), cells).details(shared(details));
    if totals.denied > 0 {
        element = element.spoken(format!("Denied: {}", exact_count(totals.denied)));
    }
    if is_waiting_counted {
        element = element.spoken(format!("* {MAY_INCLUDE_WAITING}"));
    }
    element
}

/// The tool before its server, because names are cut at their end.
fn tool_name(tool: &Tool) -> String {
    let server = tool.mcp_server.as_deref();
    let within = server.and_then(|server| {
        let name = tool.name.strip_prefix("mcp__")?.strip_prefix(server)?;
        Some(format!("{} · {server}", name.strip_prefix("__")?))
    });
    one_line(&within.unwrap_or_else(|| tool.name.clone())).into_owned()
}

fn shared(details: Vec<(&'static str, String)>) -> Vec<(SharedString, SharedString)> {
    details
        .into_iter()
        .map(|(label, value)| (label.into(), value.into()))
        .collect()
}

pub fn subagent_table(shown: &Shown, page: &SessionPage, cx: &mut Context<SessionPage>) -> impl IntoElement + use<> {
    let session = &shown.detail;
    let columns = [
        Column::text("Subagent"),
        Column::number("Active", px(56.)),
        Column::number("Cost", px(70.)),
        Column::number("Share", px(54.)),
    ];
    let selected = shown.timeline.read(cx).selection().map(Selection::thread).cloned();
    let agent_row = |agent: &ThreadDetail, cx: &mut Context<SessionPage>| {
        let timeline = shown.timeline.clone();
        let thread = agent.thread.clone();
        let is_selected = selected.as_ref() == Some(&agent.thread);
        let cells = cells(
            type_name(agent.subagent_type.as_deref()).into_owned(),
            agent.active_ms,
            agent.usage.cost,
            agent.share_of_cost(&session.summary.usage),
        );
        let id = SharedString::from(format!("subagent {:?}", agent.thread));
        let (own, all) = (agent.usage.cost, agent.usage_with_subagents.cost);
        let cost = if own == all {
            exact_cost(own)
        } else {
            format!("{}, {} with its subagents", exact_cost(own), exact_cost(all))
        };
        let mut details = vec![("Active", exact_duration(agent.active_ms)), ("Cost", cost)];
        let is_partial = all.unpriced_tokens > 0 || session.summary.usage.cost.unpriced_tokens > 0;
        let share = agent.share_of_cost(&session.summary.usage);
        if let Some(share) = share.filter(|_| is_partial || own != all) {
            let mut share = percentage(Some(share));
            if own != all {
                share = format!("{share}, with its subagents");
            }
            if is_partial {
                share = format!("{share}, {OF_PRICED_PART}");
            }
            details.push(("Share", share));
        }
        details.extend(
            agent
                .model
                .as_deref()
                .map(|model| ("Model", one_line(model).into_owned())),
        );
        Row::new(id, cells)
            .square(colour(shown, agent.model.as_deref(), cx))
            .selected(is_selected)
            .details(shared(details))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.show_in_timeline(Selection::Thread(thread.clone()), &timeline, cx);
            }))
    };
    let rows: Vec<Row> = if shown.is_grouped {
        let mut rows = Vec::new();
        for group in groups(session) {
            let is_open = page.open_types.contains(&group.subagent_type.map(str::to_owned));
            rows.push(group_row(&group, is_open, selected.as_ref(), shown, cx));
            if is_open {
                rows.extend(group.agents.iter().map(|agent| agent_row(agent, cx).indented()));
            }
        }
        rows
    } else {
        let mut agents: Vec<_> = subagents(session).collect();
        agents.sort_by_key(|agent| Reverse(agent.usage.cost.nanodollars));
        agents.into_iter().map(|agent| agent_row(agent, cx)).collect()
    };
    let has_subagents = subagents(session).next().is_some();
    let footer = has_subagents.then(|| {
        let combined = own_cost(subagents(session));
        let of_session = session.summary.usage.cost.nanodollars;
        let share = share_of(combined.nanodollars, of_session);
        let cells = cells("Combined".to_owned(), session.combined_subagent_ms, combined, share);
        let mut details = vec![
            ("Active", exact_duration(session.combined_subagent_ms)),
            ("Cost", exact_cost(combined)),
        ];
        details.extend(partial_share(share, combined, session));
        Row::new("combined", cells).details(shared(details))
    });
    let table = Table::new("subagents", "Subagents", columns, &page.scroll)
        .rows(rows)
        .footer(footer);
    let width = if shown.is_grouped {
        GROUPED_SUBAGENTS_WIDTH
    } else {
        SUBAGENTS_WIDTH
    };
    section(px(width), table, (!has_subagents).then_some("No subagents"), cx)
}

fn partial_share(share: Option<f64>, of: Cost, session: &SessionDetail) -> Option<(&'static str, String)> {
    let is_partial = of.unpriced_tokens > 0 || session.summary.usage.cost.unpriced_tokens > 0;
    let share = percentage(Some(share.filter(|_| is_partial)?));
    Some(("Share", format!("{share}, {OF_PRICED_PART}")))
}

fn cells(name: String, active_ms: u64, spent: Cost, of_session: Option<f64>) -> [(String, Tone); 4] {
    let share = of_session.map_or_else(|| "-".to_owned(), |share| percentage(Some(share)));
    [
        (name, Tone::Plain),
        (duration(active_ms), Tone::Plain),
        (cost(spent), Tone::Plain),
        (share, Tone::Quiet),
    ]
}

fn group_row(
    group: &Group<'_>,
    is_open: bool,
    selected: Option<&ThreadId>,
    shown: &Shown,
    cx: &mut Context<SessionPage>,
) -> Row {
    let name = type_name(group.subagent_type);
    let count = group.agents.len() as u64;
    let of_session = shown.detail.summary.usage.cost.nanodollars;
    let share = share_of(group.cost.nanodollars, of_session);
    let cells = cells(
        format!("{name}, {}", exact_count(count)),
        group.active_ms,
        group.cost,
        share,
    );
    let first = group.agents.first().and_then(|agent| agent.model.as_deref());
    let is_one_model = group.agents.iter().all(|agent| agent.model.as_deref() == first);
    let square = match first.filter(|_| is_one_model) {
        Some(model) => colour(shown, Some(model), cx),
        None => cx.colours().slate,
    };
    let subagent_type = group.subagent_type.map(str::to_owned);
    let id = SharedString::from(format!("type {subagent_type:?}"));
    let mut details = vec![
        ("Agents", exact_count(count)),
        ("Active", format!("{} combined", exact_duration(group.active_ms))),
        ("Cost", exact_cost(group.cost)),
    ];
    details.extend(partial_share(share, group.cost, &shown.detail));
    let holds_selection = selected.is_some_and(|thread| group.agents.iter().any(|agent| agent.thread == *thread));
    Row::new(id, cells)
        .open(is_open)
        .square(square)
        .selected(holds_selection && !is_open)
        .details(shared(details))
        .on_click(cx.listener(move |page, _, _, cx| {
            if !page.open_types.remove(&subagent_type) {
                page.open_types.insert(subagent_type.clone());
            }
            cx.notify();
        }))
}

fn colour(shown: &Shown, model: Option<&str>, cx: &App) -> Hsla {
    colour_of(model, &shown.model_colours, cx.colours())
}

pub fn finding_list(shown: &Shown, page: &SessionPage, cx: &mut Context<SessionPage>) -> impl IntoElement + use<> {
    let session = &shown.detail;
    let found = &session.findings;
    let links: Vec<_> = found
        .first
        .iter()
        .enumerate()
        .filter_map(|(place, finding)| {
            let first = finding.involved.first()?;
            let rule = finding.evidence.rule();
            let id = format!("{} {:?} {}", rule.name(), first.thread, first.id);
            let timeline = shown.timeline.clone();
            let words = findings::words(finding, session, &shown.zone);
            let session_shown = Arc::clone(session);
            let show = cx.listener(move |page, _, _, cx| {
                if let Some(selection) = leads_to(&session_shown, place) {
                    page.show_in_timeline(selection, &timeline, cx);
                }
            });
            Some(Link::new(
                SharedString::from(id),
                words.title,
                words.detail,
                match words.path {
                    Some(path) => format!("{path}. {}", rule.description()),
                    None => rule.description().to_owned(),
                },
                show,
            ))
        })
        .collect();
    let omitted = found.total.saturating_sub(found.first.len() as u64);
    let note = if found.total == 0 {
        Some("Nothing inefficient was found".to_owned())
    } else {
        (omitted > 0).then(|| format!("{} more aren't listed", exact_count(omitted)))
    };
    div()
        .flex_1()
        .flex_basis(px(LEAST_WIDTH_OF_FINDINGS))
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .h(crate::ui::size::TABLE_HEAD_HEIGHT)
                .strong()
                .id("findings-heading")
                .role(Role::Heading)
                .aria_label("Findings")
                .test_support()
                .child("Findings"),
        )
        .child(LinkList::new("findings", "Findings", links, &page.scroll))
        .children(note.map(|note| said(note).text_color(cx.colours().quiet_text)))
}

/// Where the finding at `place` leads. It searches the calls, so it is for when the finding is chosen.
fn leads_to(session: &SessionDetail, place: usize) -> Option<Selection> {
    #[cfg(test)]
    SEARCHES.with(|searches| searches.set(searches.get() + 1));
    let finding = session.findings.first.get(place)?;
    let involved = led_to(finding, session).or_else(|| finding.involved.first())?;
    Some(Selection::involved(finding.evidence.rule(), involved))
}

/// The call that the words are about, if the finding is about its longest or its largest.
fn led_to<'a>(finding: &'a Finding, session: &SessionDetail) -> Option<&'a Involved> {
    let measure: fn(&ToolCallDetail) -> Option<u64> = match finding.evidence {
        Evidence::SlowTool { .. } => ToolCallDetail::elapsed_ms,
        Evidence::OversizedResult { .. } => |call| call.result_bytes,
        _ => return None,
    };
    let measured = |involved: &'a Involved| {
        let thread = session.threads.iter().find(|thread| thread.thread == involved.thread)?;
        let call = thread.tool_calls.iter().find(|call| call.id == involved.id)?;
        Some((measure(call)?, involved))
    };
    let largest = finding
        .involved
        .iter()
        .rev()
        .filter_map(measured)
        .max_by_key(|(size, _)| *size);
    largest.map(|(_, involved)| involved)
}

fn share_of(part: Option<u64>, all: Option<u64>) -> Option<f64> {
    let (part, all) = part.zip(all.filter(|all| *all > 0))?;
    Some(part as f64 / all as f64)
}
