mod json;

use jiff::{Timestamp, tz::TimeZone};
use lustrum_format::{Problem, ProblemKind, UPGRADE_COMMAND, UPGRADE_SHELL, counted, size};
use lustrum_model::ServiceStatus;

use crate::{
    connection,
    dates::{self, LONG_TIME},
    failure::Failure,
    output::{self, Block, Column, Format, List, More, Table, Tone},
};
use json::{Source, Status, Update, UpdateProblem};

pub fn run(format: Format, limit: u32) -> Result<(), Failure> {
    let status = connection::ask(connection::status)?;
    if format == Format::Json {
        output::json("status", &Status::new(status, limit as usize))
    } else {
        output::print(&blocks(status, limit, &dates::local_zone().zone), format)
    }
}

fn blocks(status: ServiceStatus, limit: u32, zone: &TimeZone) -> Vec<Block> {
    let problems = problems(&status, limit, zone);
    let status = &Status::new(status, limit as usize);
    let versions = &status.service;
    let mut blocks = vec![Block::Line(
        Tone::Heading,
        format!(
            "lustrumd {}, protocol {}, database {}",
            versions.program_version, versions.protocol_version, versions.database_version
        ),
    )];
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
    if let Some(update) = &status.update {
        blocks.push(update_line(update, zone));
    }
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

fn problems(status: &ServiceStatus, limit: u32, zone: &TimeZone) -> Vec<(Tone, String)> {
    let at = |at| dates::local(Some(at), zone, LONG_TIME);
    // The others have a table each.
    let is_wanted = |kind| !matches!(kind, ProblemKind::UnreadableFiles | ProblemKind::CountsTooMuch);
    lustrum_format::problems(status, is_wanted, limit as usize, at)
        .into_iter()
        .map(|Problem { kind, what, next_step }| {
            let tone = match kind {
                ProblemKind::NotStored | ProblemKind::SourceOffline | ProblemKind::Configuration => Tone::Bad,
                _ => Tone::Warning,
            };
            (tone, format!("{what}. {next_step}"))
        })
        .collect()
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
        more: More::of_service_list(list.total, list.is_cut_by_limit),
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
        more: More::ByLimit,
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

fn update_line(update: &Update, zone: &TimeZone) -> Block {
    if let Some(version) = &update.version {
        let text = format!(
            "update: Lustrum {version} is available. To upgrade, run this in {UPGRADE_SHELL}: {UPGRADE_COMMAND}"
        );
        return Block::Line(Tone::Heading, text);
    }
    let none = |at| format!("update: none, last looked for {}", local(Some(at), zone));
    let failed = |problem: &UpdateProblem| {
        let at = local(problem.at.as_ref(), zone);
        format!("failed at {at}: {}", problem.message)
    };
    let text = match (&update.checked_at, &update.problem) {
        (None, None) => "update: not looked for yet".to_owned(),
        (Some(at), None) => none(at),
        (None, Some(problem)) => format!("update: not known, because looking for one {}", failed(problem)),
        (Some(at), Some(problem)) => format!("{}. Looking again {}", none(at), failed(problem)),
    };
    Block::Line(Tone::Plain, text)
}

#[cfg(test)]
mod tests;
