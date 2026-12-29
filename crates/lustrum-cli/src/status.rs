mod json;

use jiff::{Timestamp, tz::TimeZone};

use crate::{
    connection, dates,
    failure::Failure,
    format::{exact_count, size},
    output::{self, Block, Column, Format, List, Table, Tone},
};
use json::{Source, Status};

pub fn run(format: Format, limit: u32) -> Result<(), Failure> {
    let status = connection::ask(connection::status)?;
    let status = Status::new(status, limit as usize);
    if format == Format::Json {
        output::json("status", &status)
    } else {
        output::print(&blocks(&status, &dates::local_zone().zone), format)
    }
}

fn blocks(status: &Status, zone: &TimeZone) -> Vec<Block> {
    let versions = &status.service;
    let mut blocks = vec![Block::Line(
        Tone::Heading,
        format!(
            "lustrumd {}, protocol {}, database {}",
            versions.program_version, versions.protocol_version, versions.database_version
        ),
    )];
    let problems = problems(status, zone);
    let tables = findings(status);
    if problems.is_empty() && tables.is_empty() {
        let has_looked =
            status.defects.is_some() && status.sources.iter().all(|source| source.up_to_date_since.is_some());
        let none = if has_looked {
            "no problems"
        } else {
            "no problems so far"
        };
        blocks.push(Block::Line(Tone::Good, none.to_owned()));
    } else if !problems.is_empty() {
        blocks.push(Block::Line(Tone::Heading, "problems:".to_owned()));
        blocks.extend(
            problems
                .into_iter()
                .map(|(tone, problem)| Block::Line(tone, format!("- {problem}"))),
        );
    }
    blocks.extend(tables.into_iter().map(Block::Table));
    blocks.push(sources(status, zone));
    if status.defects.is_none() {
        blocks.push(Block::Line(Tone::Plain, "defects: not looked for yet".to_owned()));
    }
    blocks.push(Block::Line(Tone::Plain, prices(status, zone)));
    let folders = &status.folders;
    for (name, folder) in [
        ("configuration", &folders.config),
        ("data", &folders.data),
        ("state", &folders.state),
        ("default source", &folders.default_source),
    ] {
        blocks.push(Block::Line(Tone::Plain, format!("{name} folder: {folder}")));
    }
    blocks
}

fn local(at: Option<&String>, zone: &TimeZone) -> String {
    let at = at.and_then(|at| at.parse::<Timestamp>().ok());
    at.map_or_else(
        || "an unknown time".to_owned(),
        |at| zone.to_datetime(at).strftime("%Y-%m-%d %H:%M").to_string(),
    )
}

fn counted(count: u64, thing: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {thing}{plural}", exact_count(count))
}

fn problems(status: &Status, zone: &TimeZone) -> Vec<(Tone, String)> {
    let mut problems = Vec::new();
    let configuration = &status.configuration;
    if let Some(problem) = &configuration.problem {
        problems.push((
            Tone::Bad,
            format!(
                "{} (since {}). Fix it. Until then, the last configuration that could be read stays in use",
                problem.message.trim_end_matches('.'),
                local(problem.since.as_ref(), zone),
            ),
        ));
    }
    if let Some(waiting) = &configuration.waiting {
        let takes_effect = waiting.takes_effect_at.as_ref();
        let takes_effect = takes_effect.map(|at| format!(". That happens at {}", local(Some(at), zone)));
        problems.push((
            Tone::Warning,
            format!("{}{}", waiting.message, takes_effect.unwrap_or_default()),
        ));
    }
    for warning in &configuration.warnings.items {
        problems.push((Tone::Warning, warning.message.clone()));
    }
    if configuration.warnings.omitted() > 0 {
        let omitted = configuration.warnings.omitted();
        let hint = if configuration.warnings.is_cut_by_limit {
            "; --limit shows more"
        } else {
            ""
        };
        problems.push((
            Tone::Warning,
            format!("{} about config.toml{hint}", counted(omitted, "more warning")),
        ));
    }
    if let Some(failure) = &status.storing_failure {
        let what_to_do = match failure.reason {
            "disk_full" => "the disk is full. Free some space",
            "database_locked" => "another program is using the database. Close it",
            "database_read_only" => "the database is read-only. Make it writable",
            "disk_error" => "the database can't be read or written. Check the disk and the logs",
            _ => "the logs, beside the database, say why",
        };
        problems.push((
            Tone::Bad,
            format!(
                "nothing can be stored since {}: {what_to_do}. It is tried again",
                local(failure.since.as_ref(), zone)
            ),
        ));
    }
    for source in &status.sources {
        if source.state == Some("offline") {
            problems.push((
                Tone::Bad,
                format!(
                    "source {} is offline. Check that {} can be reached",
                    source.name, source.path
                ),
            ));
        }
        if source.has_sessions_folder == Some(false) {
            problems.push((
                Tone::Warning,
                format!(
                    "source {} has no sessions yet. If it isn't new, check its path, {}",
                    source.name, source.path
                ),
            ));
        }
    }
    price_problems(status, zone, &mut problems);
    problems
}

fn price_problems(status: &Status, zone: &TimeZone, problems: &mut Vec<(Tone, String)>) {
    let prices = &status.prices;
    if let Some(problem) = &prices.problem {
        problems.push((
            Tone::Warning,
            format!(
                "{} (at {}). The prices from before stay in use",
                problem.message.trim_end_matches('.'),
                local(problem.at.as_ref(), zone),
            ),
        ));
    }
    let skipped = &prices.skipped_models;
    if skipped.total > 0 {
        let more = match skipped.omitted() {
            0 => String::new(),
            omitted => format!(" and {omitted} more"),
        };
        let kept = if skipped.total == 1 { "it" } else { "they" };
        problems.push((
            Tone::Warning,
            format!(
                "the listed price of {} can't be right, so {kept} kept the old one: {}{more}",
                counted(skipped.total, "model"),
                skipped.items.join(", ")
            ),
        ));
    }
    if prices.is_paused {
        problems.push((
            Tone::Warning,
            "prices aren't updated until config.toml is in use as it is now".to_owned(),
        ));
    }
}

fn table<T>(title: String, columns: Vec<Column>, list: &List<T>, row: impl Fn(&T) -> Vec<String>) -> Option<Table> {
    (list.total > 0).then(|| Table {
        title,
        columns,
        rows: list
            .items
            .iter()
            .map(|item| row(item).into_iter().map(|cell| (Tone::Plain, cell)).collect())
            .collect(),
        omitted: list.omitted(),
        limit_shows_more: list.is_cut_by_limit,
    })
}

fn findings(status: &Status) -> Vec<Table> {
    let mut tables = Vec::new();
    for source in &status.sources {
        let name = &source.name;
        tables.extend(table(
            format!("files that can't be read in source {name}, which are tried again"),
            vec![Column::text("path"), Column::text("why")],
            &source.unreadable,
            |file| vec![file.path.clone(), file.error.replace('_', " ")],
        ));
        tables.extend(table(
            format!("files that Lustrum doesn't know, and doesn't read, in source {name}"),
            vec![Column::text("path")],
            &source.unrecognised_files,
            |path| vec![path.clone()],
        ));
        tables.extend(table(
            format!("malformed lines in source {name}"),
            vec![Column::number("lines"), Column::number("files"), Column::text("error")],
            &source.malformed_lines,
            |lines| {
                vec![
                    lines.lines.to_string(),
                    lines.files.to_string(),
                    lines.error.replace('_', " "),
                ]
            },
        ));
        tables.extend(table(
            format!("record types that this version doesn't know in source {name}; a newer Lustrum may"),
            vec![
                Column::text("of"),
                Column::text("type"),
                Column::number("times"),
                Column::number("files"),
            ],
            &source.unknown_types,
            |unknown| {
                vec![
                    unknown.of.clone(),
                    unknown.name.clone().unwrap_or_else(|| "-".to_owned()),
                    unknown.times.to_string(),
                    unknown.files.to_string(),
                ]
            },
        ));
    }
    if let Some(defects) = &status.defects {
        tables.extend(table(
            "defects, where more was counted than the session recorded, so please report them".to_owned(),
            vec![
                Column::text("session"),
                Column::text("model"),
                Column::text("measure"),
                Column::number("counted"),
                Column::number("recorded"),
            ],
            defects,
            |defect| {
                vec![
                    defect.session.clone(),
                    defect.model.clone().unwrap_or_else(|| "-".to_owned()),
                    defect.measure.replace('_', " "),
                    defect.computed.to_string(),
                    defect.recorded.to_string(),
                ]
            },
        ));
    }
    tables
}

fn progress(source: &Source, zone: &TimeZone) -> (Tone, String) {
    let (mut tone, mut progress) = match (source.state, &source.up_to_date_since) {
        (None, _) => (Tone::Warning, "not reached yet".to_owned()),
        (Some("offline"), _) => (Tone::Plain, "-".to_owned()),
        (Some(_), Some(since)) => (Tone::Plain, format!("up to date since {}", local(Some(since), zone))),
        (Some(_), None) => {
            let left = source.remaining.as_ref().map(|remaining| {
                format!(
                    ", {} ({}) left",
                    counted(remaining.files, "file"),
                    size(remaining.bytes)
                )
            });
            (Tone::Warning, format!("importing{}", left.unwrap_or_default()))
        }
    };
    if let Some(since) = &source.reindexing_since {
        tone = Tone::Warning;
        progress = format!("{progress}; reindexing since {}", local(Some(since), zone));
    }
    (tone, progress)
}

fn sources(status: &Status, zone: &TimeZone) -> Block {
    if status.sources.is_empty() {
        return Block::Line(Tone::Warning, "sources: none".to_owned());
    }
    let rows = status.sources.iter().map(|source| {
        let state = match source.state {
            Some("online") => (Tone::Good, "online"),
            Some(state) => (Tone::Bad, state),
            None => (Tone::Warning, "starting"),
        };
        let following = match (source.following, source.poll_reason) {
            (Some(following), Some(reason)) => format!("{following} ({})", reason.replace('_', " ")),
            (following, _) => following.unwrap_or("-").to_owned(),
        };
        vec![
            (Tone::Plain, source.name.clone()),
            (state.0, state.1.to_owned()),
            (Tone::Plain, following),
            progress(source, zone),
            (Tone::Plain, source.path.clone()),
        ]
    });
    Block::Table(Table {
        title: "sources".to_owned(),
        columns: vec![
            Column::text("name"),
            Column::text("state"),
            Column::text("followed by"),
            Column::text("progress"),
            Column::text("path"),
        ],
        rows: rows.collect(),
        omitted: 0,
        limit_shows_more: false,
    })
}

fn prices(status: &Status, zone: &TimeZone) -> String {
    let prices = &status.prices;
    let mut text = if prices.auto_update {
        "prices: updated every 24 hours".to_owned()
    } else {
        "prices: not updated automatically".to_owned()
    };
    if prices.checking_since.is_some() {
        text.push_str(", being downloaded now");
    }
    if let Some(at) = &prices.checked_at {
        text = format!("{text}, last downloaded {}", local(Some(at), zone));
    }
    if let Some(at) = &prices.changed_at {
        text = format!("{text}, last changed {}", local(Some(at), zone));
    }
    text
}

#[cfg(test)]
mod tests;
