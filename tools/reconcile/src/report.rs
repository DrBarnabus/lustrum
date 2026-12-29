use std::{
    collections::BTreeMap,
    fmt::{self, Write},
};

use comfy_table::{CellAlignment, Table, presets::ASCII_MARKDOWN};
use lustrum_model::Measure;
use lustrum_store::comparison::Subject;

use crate::{
    compare::{Compared, ComparedSession, Comparison},
    import::Skipped,
    limits::{self, CACHE_WRITES_IN_A_SESSION, CACHE_WRITES_OVERALL, Fault, Limit, OUTPUT_OVERALL, Shortfall},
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
    let compared: Vec<_> = comparison.models().collect();
    let left_out = comparison.without_total + comparison.outdated + comparison.partial;
    writeln!(
        text,
        "Sessions: {}. Compared: {}. Left out because they have no recorded total: {}, or a message or client request \
         that ended after it: {}, or usage from before it starts to count: {}.",
        comparison.sessions,
        comparison.sessions - left_out,
        comparison.without_total,
        comparison.outdated,
        comparison.partial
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
    for one in &compared {
        models.entry(&one.subject).or_default().push(one);
    }

    writeln!(text, "## Usage by model\n")?;
    let mut rows = Vec::new();
    for (subject, of_model) in &models {
        rows.extend(usage_rows(&name(subject), of_model));
    }
    rows.extend(usage_rows("All", &compared));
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
        Measure::ALL.map(|measure| distribution_row(measure, &comparison.compared)),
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

    write_limits(text, comparison, skipped)
}

fn write_limits(text: &mut String, comparison: &Comparison, skipped: &Skipped) -> fmt::Result {
    let faults = limits::faults(comparison);
    let holds = |limit| !faults.iter().any(|fault| fault.limit == limit);
    let cache_reads = CacheReads::of(&comparison.compared);
    let cache_writes = Shortfall::of(comparison.models(), Measure::CacheWrite);
    let largest_cache_write = largest_cache_write_shortfall(&comparison.compared);
    let output = limits::output_shortfall(comparison, false);
    let haiku_output = limits::output_shortfall(comparison, true);
    let sdk_sessions = comparison.compared.iter().filter(|session| session.is_sdk).count();
    let part = |shortfall: Shortfall| percentage(shortfall.missing, shortfall.recorded);

    writeln!(text, "## Limits\n")?;
    writeln!(
        text,
        "Claude Code's totals include requests that it writes to no file: almost certainly suggestions for the next \
         prompt, which read the whole context again each time that it finishes, and small requests to Haiku. So \
         interactive sessions may lack what those can explain, and sessions run through the SDK may lack nothing but \
         some of Haiku's. Recaps of a session and /btw also use the whole conversation. Whether the totals count them \
         hasn't been tested, so they could also be why too many cache reads are missing.\n"
    )?;
    let rules = [
        (
            Some(Limit::Excess),
            holds(Limit::Excess),
            "No model of a session computed over 1% above what was recorded, however small".to_owned(),
        ),
        (
            Some(Limit::Price),
            holds(Limit::Price),
            "Recorded usage at Lustrum's prices within 0.5% of the recorded cost".to_owned(),
        ),
        (
            Some(Limit::SdkSession),
            holds(Limit::SdkSession),
            format!(
                "Sessions run through the SDK equal on every measure, apart from Haiku, whose requests for web calls \
                 and handbacks aren't always written to a file. There are {sdk_sessions}"
            ),
        ),
        (
            Some(Limit::CacheRead),
            holds(Limit::CacheRead),
            format!(
                "Cache reads of any other session short by at most the context that its main thread finished with, \
                 summed over each time. {} are missing where {} may be, and the closest session lacks {} of its limit",
                cache_reads.missing, cache_reads.allowed, cache_reads.closest
            ),
        ),
        (
            None,
            cache_writes.is_within(CACHE_WRITES_OVERALL),
            format!(
                "Cache writes short by at most {:.1}% overall, and they are {}",
                CACHE_WRITES_OVERALL.percent(),
                part(cache_writes)
            ),
        ),
        (
            Some(Limit::CacheWrite),
            holds(Limit::CacheWrite),
            format!(
                "Cache writes short by at most {:.1}% in any session, and the most is {largest_cache_write}",
                CACHE_WRITES_IN_A_SESSION.percent()
            ),
        ),
        (
            Some(Limit::CacheWriteOfSubagents),
            holds(Limit::CacheWriteOfSubagents),
            "No cache writes short for a model that wrote nothing on a session's main thread".to_owned(),
        ),
        (
            None,
            output.is_within(OUTPUT_OVERALL),
            format!(
                "Output short by at most {:.1}% overall without Haiku, and it is {}. Haiku's is short by {}, without a \
                 limit",
                OUTPUT_OVERALL.percent(),
                part(output),
                part(haiku_output)
            ),
        ),
        (
            None,
            limits::are_enough_covered(comparison),
            "At most one in ten of the sessions with a recorded total left out because a message or client request \
             ended after it, or because it leaves out earlier usage"
                .to_owned(),
        ),
        (
            None,
            limits::is_everything_read(skipped),
            "Every file can be read, and no line is malformed".to_owned(),
        ),
    ];
    for (number, (_, is_met, rule)) in (1..).zip(&rules) {
        writeln!(text, "{number}. {}: {rule}.", if *is_met { "Met" } else { "BROKEN" })?;
    }
    let number_of = |limit| rules.iter().take_while(|(of, ..)| *of != Some(limit)).count() + 1;
    if !faults.is_empty() {
        writeln!(text, "\n## Failing cases\n")?;
        write_table(
            text,
            5,
            &[
                "Case",
                "Limit",
                "Session",
                "Model",
                "Measure",
                "Recorded",
                "Ours",
                "Beyond the limit by",
            ],
            (1..)
                .zip(&faults)
                .map(|(case, fault)| fault_row(case, number_of(fault.limit), fault)),
        )?;
    }
    Ok(())
}

/// What interactive sessions lack and may lack.
struct CacheReads {
    missing: i128,
    allowed: i128,
    /// How much of its own limit the session that comes closest to it lacks.
    closest: String,
}

impl CacheReads {
    fn of(sessions: &[ComparedSession]) -> Self {
        let interactive = sessions.iter().filter(|session| !session.is_sdk);
        let numbers: Vec<_> = interactive
            .map(|session| {
                let Shortfall { missing, .. } = Shortfall::of(&session.models, Measure::CacheRead);
                (missing, session.finished_context)
            })
            .collect();
        Self {
            missing: numbers.iter().map(|(missing, _)| missing).sum(),
            allowed: numbers.iter().map(|(_, allowed)| allowed).sum(),
            closest: largest(numbers),
        }
    }
}

fn largest_cache_write_shortfall(sessions: &[ComparedSession]) -> String {
    let of_sessions = sessions
        .iter()
        .map(|session| Shortfall::of(&session.models, Measure::CacheWrite));
    largest(of_sessions.map(|shortfall| (shortfall.missing, shortfall.recorded)))
}

fn largest(parts: impl IntoIterator<Item = (i128, i128)>) -> String {
    let ratios = parts.into_iter().filter_map(|(part, whole)| ratio(part, whole));
    ratios
        .max_by(f64::total_cmp)
        .map_or_else(|| NONE.to_owned(), as_percentage)
}

fn usage_rows(model: &str, compared: &[&Compared]) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for measure in Measure::ALL {
        let sessions = compared.iter().filter(|one| one.numbers(measure).is_some()).count();
        let exceeded = compared.iter().filter(|one| is_exceeded(one, measure)).count();
        let (computed, recorded) = limits::sum(compared.iter().copied(), measure);
        let Shortfall { missing, .. } = Shortfall::of(compared.iter().copied(), measure);
        if (computed, recorded) != (0, 0) {
            rows.push(vec![
                model.to_owned(),
                title(measure),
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
fn distribution_row(measure: Measure, sessions: &[ComparedSession]) -> Vec<String> {
    let (mut exceeded, mut equal) = (0, 0);
    let mut groups = SHORTFALL_GROUPS.map(|largest| (largest, 0));
    for session in sessions {
        let (computed, recorded) = limits::sum(&session.models, measure);
        let shortfall = recorded - computed;
        if (computed, recorded) == (0, 0) {
            continue;
        }
        if session.models.iter().any(|one| is_exceeded(one, measure)) {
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
    let mut row = vec![title(measure), counts.iter().sum::<usize>().to_string()];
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
        amount(Measure::CostNanodollars, recorded),
        amount(Measure::CostNanodollars, ours),
        percentage(ours - recorded, recorded),
        largest.map_or_else(
            || NONE.to_owned(),
            |(ours, recorded)| percentage(ours - recorded, recorded),
        ),
    ])
}

fn fault_row(case: usize, limit: usize, fault: &Fault<'_>) -> Vec<String> {
    let optional =
        |number: Option<i128>| number.map_or_else(|| NONE.to_owned(), |number| amount(fault.measure, number));
    vec![
        case.to_string(),
        limit.to_string(),
        fault.session.to_string(),
        fault.subject.map_or_else(|| "All".to_owned(), name),
        title(fault.measure),
        amount(fault.measure, fault.recorded),
        optional(fault.ours),
        optional(fault.beyond),
    ]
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
        Measure::CostNanodollars => format!("${:.6}", amount as f64 / NANODOLLARS),
        _ => amount.to_string(),
    }
}

fn percentage(part: i128, whole: i128) -> String {
    ratio(part, whole).map_or_else(|| NONE.to_owned(), as_percentage)
}

fn as_percentage(ratio: f64) -> String {
    format!("{:.3}%", ratio * 100.0)
}

fn ratio(part: i128, whole: i128) -> Option<f64> {
    (whole != 0).then(|| part as f64 / whole as f64)
}

fn title(measure: Measure) -> String {
    let title = match measure {
        Measure::Input => "Input",
        Measure::Output => "Output",
        Measure::CacheRead => "Cache read",
        Measure::CacheWrite => "Cache write",
        Measure::WebSearches => "Web searches",
        Measure::CostNanodollars => "Cost",
    };
    title.to_owned()
}
