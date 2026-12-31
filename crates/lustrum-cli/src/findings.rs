mod json;

use lustrum_model::{EfficiencyRequest, SessionKey};

use crate::{
    connection, dates,
    failure::Failure,
    filters::{FilterArguments, WiderPeriod},
    format,
    output::{self, Block, Column, Format, More, Table, Tone},
    project::Project,
    selection, session,
};
use json::{OfRule, Report, Selected};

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
        blocks.extend(report.by_rule.as_deref().map(rules_table));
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

fn rules_table(rules: &[OfRule]) -> Block {
    let has_unpriced = rules.iter().any(|of_rule| of_rule.unpriced_findings > Some(0));
    let mut columns = vec![Column::text("rule")];
    columns.extend(["findings", "sessions", "at most avoidable"].map(Column::number));
    if has_unpriced {
        columns.push(Column::number("without a price"));
    }
    let rows = rules.iter().map(|of_rule| {
        let cost = match (of_rule.avoidable_nanodollars, of_rule.unpriced_findings) {
            (Some(cost), _) => format::money(cost),
            (None, Some(_)) => "not known".to_owned(),
            (None, None) => "-".to_owned(),
        };
        let mut cells = vec![
            of_rule.rule.to_owned(),
            format::exact_count(of_rule.findings),
            format::exact_count(of_rule.sessions),
            cost,
        ];
        if has_unpriced {
            let unpriced = of_rule.unpriced_findings;
            cells.push(unpriced.map_or_else(|| "-".to_owned(), format::exact_count));
        }
        cells.into_iter().map(|cell| (Tone::Plain, cell)).collect()
    });
    Block::Table(Table {
        title: "by rule".to_owned(),
        columns,
        rows: rows.collect(),
        omitted: 0,
        more: More::ByLimit,
    })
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

#[cfg(test)]
mod tests {
    use lustrum_model::{Avoidable, FirstOf, Rule, RuleFindings};

    use super::*;

    fn of_rule(rule: Rule, total: u64, sessions: u64, avoidable: Option<(u64, u64)>) -> OfRule {
        OfRule::of(&RuleFindings {
            rule,
            findings: FirstOf {
                total,
                first: Vec::new(),
            },
            sessions,
            avoidable: avoidable.map(|(nanodollars, unpriced_findings)| Avoidable {
                nanodollars,
                unpriced_findings,
            }),
        })
    }

    #[test]
    fn each_rule_says_what_all_its_findings_add_up_to() {
        let text = |low_cache_hits| {
            let rules = [low_cache_hits, of_rule(Rule::SlowTool, 7, 5, None)];
            output::plain_text(&[rules_table(&rules)])
        };
        let low = |total, avoidable| of_rule(Rule::LowCacheHit, total, 32, Some(avoidable));

        assert_eq!(
            text(low(1_150, (84_120_000_000, 0))),
            "by rule:\nrule\tfindings\tsessions\tat most avoidable\n\
             low-cache-hit\t1,150\t32\t$84.12\nslow-tool\t7\t5\t-\n"
        );
        assert_eq!(
            text(low(150, (84_120_000_000, 3))),
            "by rule:\nrule\tfindings\tsessions\tat most avoidable\twithout a price\n\
             low-cache-hit\t150\t32\t$84.12\t3\nslow-tool\t7\t5\t-\t-\n"
        );
        assert_eq!(
            text(low(3, (0, 3))),
            "by rule:\nrule\tfindings\tsessions\tat most avoidable\twithout a price\n\
             low-cache-hit\t3\t32\tnot known\t3\nslow-tool\t7\t5\t-\t-\n"
        );
    }

    #[test]
    fn a_rule_in_json_tells_an_unknown_cost_from_none() {
        let json = |of_rule: OfRule| serde_json::to_value(of_rule).unwrap();
        let low = |avoidable| json(of_rule(Rule::LowCacheHit, 3, 2, Some(avoidable)));
        let expected = |cost: Option<f64>, unpriced| {
            serde_json::json!({
                "rule": "low-cache-hit", "findings": 3, "sessions": 2,
                "max_avoidable_cost_usd": cost, "unpriced_findings": unpriced,
            })
        };

        assert_eq!(low((1_500_000_000, 1)), expected(Some(1.5), 1));
        assert_eq!(low((0, 0)), expected(Some(0.0), 0));
        assert_eq!(low((0, 3)), expected(None, 3));
        assert_eq!(
            json(of_rule(Rule::SlowTool, 7, 5, None)),
            serde_json::json!({
                "rule": "slow-tool", "findings": 7, "sessions": 5,
                "max_avoidable_cost_usd": null, "unpriced_findings": null,
            })
        );
    }
}
