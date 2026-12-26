use std::{
    collections::BTreeMap,
    fmt::{self, Display, Write},
};

use comfy_table::{CellAlignment, Table, presets::ASCII_MARKDOWN};

use crate::{
    compare::{Compared, Comparison, Measure, Subject},
    import::Skipped,
    limits::{self, Fault, SHORTFALL_LIMITS},
};

const NANODOLLARS: f64 = 1e9;
const NONE: &str = "-";
const LONGEST_MODEL_NAME: usize = 64;

/// The largest shortfall of each group of sessions, in hundredths.
const SHORTFALL_GROUPS: [i128; 5] = [1, 5, 10, 25, 100];

pub fn describe(comparison: &Comparison, skipped: &Skipped) -> String {
    let mut text = String::new();
    // Writing to a string can't fail.
    let _ = write_all(&mut text, comparison, skipped);
    text
}

fn write_all(text: &mut String, comparison: &Comparison, skipped: &Skipped) -> fmt::Result {
    let compared = &comparison.compared;
    let left_out = comparison.without_total + comparison.outdated;
    writeln!(
        text,
        "Sessions: {}. Compared: {}. Left out because they have no recorded total: {}, or a message that ended after \
         it: {}.",
        comparison.sessions,
        comparison.sessions - left_out,
        comparison.without_total,
        comparison.outdated
    )?;
    writeln!(
        text,
        "Not read: {} files that can't be, {} malformed lines, {} malformed files that describe a subagent, {} records \
         or parts of an unknown type, {} answers to unknown requests, and {} files of sessions that nobody reads. Calls without a price: {}.\n",
        skipped.files,
        skipped.lines,
        skipped.metadata,
        skipped.unknown,
        skipped.unmatched_answers,
        skipped.unread_files,
        compared.iter().map(|one| one.computed.unpriced_calls).sum::<usize>()
    )?;
    if compared.is_empty() {
        return writeln!(text, "There is nothing to compare.");
    }

    let mut models: BTreeMap<&Subject, Vec<&Compared>> = BTreeMap::new();
    let mut sessions: BTreeMap<i64, Vec<&Compared>> = BTreeMap::new();
    for one in compared {
        models.entry(&one.subject).or_default().push(one);
        sessions.entry(one.session).or_default().push(one);
    }

    writeln!(text, "## Usage by model\n")?;
    let mut rows = Vec::new();
    for (subject, of_model) in &models {
        rows.extend(usage_rows(&name(subject), of_model));
    }
    rows.extend(usage_rows("All", &compared.iter().collect::<Vec<_>>()));
    write_table(
        text,
        2,
        &[
            "Model",
            "Measure",
            "Sessions",
            "Exceeded",
            "Recorded",
            "Computed",
            "Shortfall",
        ],
        rows,
    )?;

    writeln!(text, "## Sessions by shortfall\n")?;
    write_table(
        text,
        1,
        &[
            "Measure",
            "Sessions",
            "Exceeded",
            "None",
            "Up to 1%",
            "Up to 5%",
            "Up to 10%",
            "Up to 25%",
            "Over 25%",
        ],
        Measure::ALL.map(|measure| distribution_row(measure, sessions.values())),
    )?;

    writeln!(text, "## Recorded usage at Lustrum's prices\n")?;
    write_table(
        text,
        1,
        &[
            "Model",
            "Sessions",
            "Recorded cost",
            "Our cost",
            "Difference",
            "Largest in a session",
        ],
        models
            .iter()
            .filter_map(|(subject, of_model)| price_row(subject, of_model)),
    )?;

    writeln!(text, "## Limits\n")?;
    let mut faults = Vec::new();
    for one in compared {
        faults.extend(limits::faults(one).map(|fault| (one, fault)));
    }
    let mut kinds = faults.iter().map(|(_, fault)| fault);
    let exceeds = kinds.clone().any(|fault| matches!(fault, Fault::Exceeds { .. }));
    let misprices = kinds.any(|fault| matches!(fault, Fault::Price { .. }));
    write_limit(
        text,
        "Computed over recorded by at most 1%, however small the total",
        !exceeds,
    )?;
    write_limit(
        text,
        "Recorded usage at Lustrum's prices within 0.5% of the recorded cost",
        !misprices,
    )?;
    for limit in SHORTFALL_LIMITS {
        let (missing, recorded) = limits::shortfall(compared, limit.measure);
        let allowed = limit.thousandths as f64 / 10.0;
        let rule = format!(
            "{} short by at most {allowed:.1}% overall, and it is {}",
            limit.measure,
            percentage(missing, recorded)
        );
        write_limit(text, &rule, limit.is_met(comparison))?;
    }
    write_limit(
        text,
        "At most one in ten of the sessions with a recorded total left out because a message ended after it",
        limits::are_enough_current(comparison),
    )?;
    write_limit(
        text,
        "Every file can be read, and no line is malformed",
        limits::is_everything_read(skipped),
    )?;
    if !faults.is_empty() {
        writeln!(text, "\n## Failing cases\n")?;
        write_table(
            text,
            3,
            &["Case", "Model", "Measure", "Recorded", "Ours", "Ours over recorded"],
            faults.iter().enumerate().map(|(index, (one, fault))| {
                let mut row = vec![(index + 1).to_string(), name(&one.subject)];
                row.extend(fault_cells(fault));
                row
            }),
        )?;
    }
    Ok(())
}

fn usage_rows(model: &str, compared: &[&Compared]) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for measure in Measure::ALL {
        let sessions = compared.iter().filter(|one| one.numbers(measure).is_some()).count();
        let exceeded = compared.iter().filter(|one| is_exceeded(one, measure)).count();
        let (computed, recorded) = limits::sum(compared.iter().copied(), measure);
        let (missing, _) = limits::shortfall(compared.iter().copied(), measure);
        if (computed, recorded) != (0, 0) {
            rows.push(vec![
                model.to_owned(),
                measure.to_string(),
                sessions.to_string(),
                exceeded.to_string(),
                amount(measure, recorded),
                amount(measure, computed),
                percentage(missing, recorded),
            ]);
        }
    }
    rows
}

fn is_exceeded(compared: &Compared, measure: Measure) -> bool {
    let numbers = compared.numbers(measure);
    numbers.is_some_and(|(computed, recorded)| computed > recorded)
}

/// A session is exceeded if one of its models is, whatever the others lack.
fn distribution_row<'a>(measure: Measure, sessions: impl Iterator<Item = &'a Vec<&'a Compared>>) -> Vec<String> {
    let (mut exceeded, mut equal) = (0, 0);
    let mut groups = SHORTFALL_GROUPS.map(|largest| (largest, 0));
    for session in sessions {
        let (computed, recorded) = limits::sum(session.iter().copied(), measure);
        let shortfall = recorded - computed;
        if (computed, recorded) == (0, 0) {
            continue;
        }
        if session.iter().any(|one| is_exceeded(one, measure)) {
            exceeded += 1;
        } else if shortfall == 0 {
            equal += 1;
        } else if let Some((_, count)) = groups
            .iter_mut()
            .find(|(largest, _)| shortfall * 100 <= recorded * largest)
        {
            *count += 1;
        }
    }
    let counts = [exceeded, equal].into_iter().chain(groups.map(|(_, count)| count));
    let counts: Vec<usize> = counts.collect();
    let mut row = vec![measure.to_string(), counts.iter().sum::<usize>().to_string()];
    row.extend(counts.iter().map(usize::to_string));
    row
}

fn price_row(subject: &Subject, compared: &[&Compared]) -> Option<Vec<String>> {
    let priced = || {
        let both = compared
            .iter()
            .map(|one| Some((one.recorded_usage_cost?, one.cost_of_usage()?)));
        both.flatten()
    };
    let sessions = compared.iter().filter(|one| one.cost_of_usage().is_some()).count();
    if sessions == 0 {
        return None;
    }
    let (ours, recorded) = priced().fold((0, 0), |(ours, recorded), one| (ours + one.0, recorded + one.1));
    let largest = priced().max_by(|one, other| {
        let part = |(ours, recorded): &(i128, i128)| ratio((ours - recorded).abs(), *recorded).unwrap_or(0.0);
        part(one).total_cmp(&part(other))
    });
    Some(vec![
        name(subject),
        sessions.to_string(),
        amount(Measure::Cost, recorded),
        amount(Measure::Cost, ours),
        percentage(ours - recorded, recorded),
        largest.map_or_else(
            || NONE.to_owned(),
            |(ours, recorded)| percentage(ours - recorded, recorded),
        ),
    ])
}

fn fault_cells(fault: &Fault) -> [String; 4] {
    let (measure, amounts, ours, recorded) = match *fault {
        Fault::Exceeds {
            measure,
            computed,
            recorded,
        } => (measure.to_string(), measure, Some(computed), recorded),
        Fault::Price { ours, recorded } => ("Price".to_owned(), Measure::Cost, ours, recorded),
    };
    let none = || NONE.to_owned();
    [
        measure,
        amount(amounts, recorded),
        ours.map_or_else(none, |ours| amount(amounts, ours)),
        ours.map_or_else(none, |ours| percentage(ours - recorded, recorded)),
    ]
}

fn write_limit(text: &mut String, rule: &str, is_met: bool) -> fmt::Result {
    writeln!(text, "- {}: {rule}.", if is_met { "Met" } else { "BROKEN" })
}

/// Every column after the first `names` holds numbers.
fn write_table(
    text: &mut String,
    names: usize,
    header: &[&str],
    rows: impl IntoIterator<Item = Vec<String>>,
) -> fmt::Result {
    let mut table = Table::new();
    table.load_style(ASCII_MARKDOWN).set_header(header).add_rows(rows);
    for column in table.column_iter_mut().skip(names) {
        column.set_cell_alignment(CellAlignment::Right);
    }
    writeln!(text, "{table}\n")
}

/// Some providers put account numbers in the names of their models, so only names like Anthropic's own are shown.
fn name(subject: &Subject) -> String {
    match subject {
        Subject::Model(name) if is_plain(name) => name.clone(),
        Subject::Model(_) => "another model".to_owned(),
        Subject::UnnamedModel => "unnamed model".to_owned(),
        Subject::WholeSession => "whole session".to_owned(),
    }
}

fn is_plain(name: &str) -> bool {
    let is_plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    name.starts_with("claude-") && name.len() <= LONGEST_MODEL_NAME && name.bytes().all(is_plain)
}

fn amount(measure: Measure, amount: i128) -> String {
    match measure {
        Measure::Cost => format!("${:.6}", amount as f64 / NANODOLLARS),
        _ => amount.to_string(),
    }
}

fn percentage(part: i128, whole: i128) -> String {
    ratio(part, whole).map_or_else(|| NONE.to_owned(), |ratio| format!("{:.3}%", ratio * 100.0))
}

fn ratio(part: i128, whole: i128) -> Option<f64> {
    (whole != 0).then(|| part as f64 / whole as f64)
}

impl Display for Measure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Input => "Input",
            Self::Output => "Output",
            Self::CacheRead => "Cache read",
            Self::CacheWrite => "Cache write",
            Self::WebSearches => "Web searches",
            Self::Cost => "Cost",
        })
    }
}
