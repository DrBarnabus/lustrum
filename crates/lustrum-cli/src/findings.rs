mod json;

use lustrum_model::{EfficiencyRequest, SessionKey};

use crate::{
    connection, dates,
    failure::Failure,
    filters::{FilterArguments, WiderPeriod},
    output::{self, Block, Format, Tone},
    project::Project,
    selection, session,
};
use json::{Report, Selected};

/// Of one session if `session` is given, and otherwise of what `filters` chooses.
pub fn run(session: Option<String>, filters: &FilterArguments, format: Format, limit: u32) -> Result<(), Failure> {
    match session {
        Some(id) => of_session(id, format, limit as usize),
        None => of_filter(filters, format, limit as usize),
    }
}

fn of_session(id: String, format: Format, limit: usize) -> Result<(), Failure> {
    if id.is_empty() {
        return Err(session::no_session(session::EMPTY_ID, "findings --session"));
    }
    let request = session::request(id, None);
    let answer = connection::ask(|client| client.session(request.clone(), None)?.wait())?;
    if let Some(warning) = session::unsynced_warning(answer.value.is_synced) {
        output::warn(warning);
    }
    let report = Report::of_session(
        answer.value,
        dates::local_zone().name.clone(),
        answer.freshness.is_importing,
        limit,
    );
    print(&report, None, format)
}

fn of_filter(filters: &FilterArguments, format: Format, limit: usize) -> Result<(), Failure> {
    let mut answered = filters.ask(dates::local_zone(), |client, filter| {
        client.efficiency(EfficiencyRequest { filter }, None)?.wait()
    })?;
    let configured = answered.configured();
    let conditions = filters.describe(&answered.chosen);
    let is_importing = answered.answer.freshness.is_importing;
    let report = Report::of_filter(answered.answer.value, answered.chosen, is_importing, limit);
    filters.check_sources(configured, report.is_empty())?;
    let is_partial = conditions.is_some() || filters.is_limited();
    let asked = Asked {
        conditions: conditions.as_deref(),
        wider_period: filters.wider_period(),
        is_partial,
    };
    print(&report, Some(asked), format)
}

/// What the text says about the filters, where they chose what is shown.
struct Asked<'a> {
    conditions: Option<&'a str>,
    wider_period: Option<WiderPeriod>,
    /// Whether the period or a condition leaves anything out.
    is_partial: bool,
}

fn print(report: &Report, asked: Option<Asked>, format: Format) -> Result<(), Failure> {
    if format == Format::Json {
        output::json("findings", report)
    } else {
        output::print(&blocks(report, asked, dates::local_zone()), format)
    }
}

fn blocks(report: &Report, asked: Option<Asked>, zone: &dates::LocalZone) -> Vec<Block> {
    let conditions = asked.as_ref().and_then(|asked| asked.conditions);
    let about = if report.findings.has_cost() {
        ", API-equivalent cost"
    } else {
        ""
    };
    let mut blocks = match &report.selected {
        Selected::Filter(selection) => selection.header(about, conditions),
        Selected::Session { is_importing, .. } => {
            let mut blocks = vec![Block::Line(Tone::Heading, format!("times in {}{about}", zone.name))];
            if *is_importing {
                blocks.push(output::importing_warning());
            }
            blocks
        }
    };
    if report.findings.total > 0 {
        if asked.as_ref().is_some_and(|asked| asked.is_partial) {
            let line = "each finding is shown whole, with what is outside this period or filter";
            blocks.push(Block::Line(Tone::Plain, line.to_owned()));
        }
        let is_of_one_session = report.session.is_some();
        let heading = |key: &SessionKey| heading(report, &key.agent_type, &key.id);
        blocks.extend(
            report
                .findings
                .blocks_by_session(&zone.zone, is_of_one_session, heading),
        );
        return blocks;
    }
    if let Some(session) = &report.session {
        blocks.push(Block::Line(
            Tone::Heading,
            heading(report, &session.agent_type, &session.id),
        ));
    }
    blocks.push(if report.has_nothing_recorded {
        let wider_period = asked.and_then(|asked| asked.wider_period);
        selection::nothing_matched("usage", conditions.is_some(), wider_period)
    } else {
        Block::Line(Tone::Plain, "no findings".to_owned())
    });
    blocks
}

/// The line that the findings of a session are under.
fn heading(report: &Report, agent_type: &str, id: &str) -> String {
    let named = report
        .sessions
        .iter()
        .find(|named| named.session.agent_type == agent_type && named.session.id == id);
    let Some(named) = named else {
        return format!("session {id}");
    };
    let project = named
        .project
        .as_ref()
        .map_or_else(|| "no known project".to_owned(), Project::label);
    let title = named
        .title
        .as_deref()
        .map_or_else(String::new, |title| format!(": {}", session::shortened(title)));
    format!("session {id}, {project}{title}")
}
