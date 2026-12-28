//! The skill that tells agents when to use Lustrum, in the folder of each source whose agents should have it.

mod file;
pub mod text;

use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde::Serialize;

use crate::{
    OutputArguments, connection,
    failure::Failure,
    output::{self, Block, Format, Tone, say},
};
use file::{Outcome, Problem, SourceFolder};
use text::Edition;

#[derive(Subcommand)]
pub enum SkillCommand {
    /// Print the skill.
    Print {
        /// The skill as it is for the source of this name. One inside WSL has its own.
        #[arg(long, value_name = "NAME")]
        source: Option<String>,
    },
    /// Install the skill for the agents of every source, or update it. A file that you edited is left alone.
    Install {
        /// Only the source of this name.
        #[arg(long, value_name = "NAME")]
        source: Option<String>,
        #[command(flatten)]
        output: OutputArguments,
    },
    /// Remove the skill from every source. A file that you edited is left alone.
    Uninstall {
        /// Only the source of this name.
        #[arg(long, value_name = "NAME")]
        source: Option<String>,
        #[command(flatten)]
        output: OutputArguments,
    },
}

struct Source {
    name: String,
    path: String,
}

#[derive(Debug, Serialize)]
struct Changes {
    sources: Vec<Change>,
}

/// What was done for one source.
#[derive(Debug, Serialize)]
struct Change {
    source: String,
    file: String,
    outcome: &'static str,
    /// `None` unless the outcome is `failed`.
    problem: Option<Reason>,
}

#[derive(Debug, Serialize)]
struct Reason {
    message: String,
    next_step: &'static str,
}

pub fn run(command: SkillCommand) -> Result<(), Failure> {
    match command {
        SkillCommand::Print { source } => print(source.as_deref()),
        SkillCommand::Install { source, output } => {
            let changes = changes(source.as_deref(), |folder| {
                file::install(folder, &Edition::for_source(folder.real()).text())
            })?;
            tell("skill_install", &changes, Format::choose(output.json))?;
            result_of(&changes, "installed")
        }
        SkillCommand::Uninstall { source, output } => {
            let changes = changes(source.as_deref(), file::uninstall)?;
            tell("skill_uninstall", &changes, Format::choose(output.json))?;
            result_of(&changes, "removed")
        }
    }
}

/// It needs no service unless a source is named, so it works where the service can't be reached.
fn print(source: Option<&str>) -> Result<(), Failure> {
    let edition = match source {
        Some(_) => configured(source)?.first().map(edition_for),
        None => None,
    };
    say(edition.unwrap_or(Edition::Ordinary).text().trim_end())
}

/// One that can't be reached is judged by its path alone.
fn edition_for(source: &Source) -> Edition {
    let path = PathBuf::from(&source.path);
    match file::reach(vec![path.clone()]).first() {
        Some(Ok(folder)) => Edition::for_source(folder.real()),
        _ => Edition::for_source(&path),
    }
}

/// The source of this name, or all of them.
fn configured(named: Option<&str>) -> Result<Vec<Source>, Failure> {
    let status = connection::ask(connection::status)?;
    let sources = status.sources.into_iter().map(|source| Source {
        name: source.name,
        path: source.path,
    });
    chosen(named, sources.collect())
}

fn chosen(named: Option<&str>, mut sources: Vec<Source>) -> Result<Vec<Source>, Failure> {
    if let Some(name) = named {
        let configured: Vec<_> = sources.iter().map(|source| source.name.clone()).collect();
        sources.retain(|source| source.name == name);
        if sources.is_empty() {
            return Err(Failure::unknown_sources(&[name.to_owned()], &configured));
        }
    } else if sources.is_empty() {
        return Err(Failure::not_found(
            "no source is configured",
            "Add one to `config.toml`, in the configuration folder that `lustrum status` shows.",
        ));
    }
    Ok(sources)
}

fn changes(
    named: Option<&str>,
    change: impl Fn(&SourceFolder) -> Result<Outcome, Problem>,
) -> Result<Changes, Failure> {
    let sources = configured(named)?;
    let folders = file::reach(sources.iter().map(|source| PathBuf::from(&source.path)).collect());
    Ok(Changes {
        sources: sources
            .into_iter()
            .zip(folders)
            .map(|(source, folder)| Change::new(source, folder.and_then(|folder| change(&folder))))
            .collect(),
    })
}

impl Change {
    fn new(source: Source, result: Result<Outcome, Problem>) -> Self {
        let outcome = match &result {
            Ok(Outcome::Installed) => "installed",
            Ok(Outcome::Updated) => "updated",
            Ok(Outcome::UpToDate) => "up_to_date",
            Ok(Outcome::Removed) => "removed",
            Ok(Outcome::NotInstalled) => "not_installed",
            Err(_) => "failed",
        };
        Self {
            file: file::path_in(Path::new(&source.path)).display().to_string(),
            source: source.name,
            outcome,
            problem: result.err().map(|problem| Reason {
                message: problem.to_string(),
                next_step: problem.next_step(),
            }),
        }
    }

    fn line(&self) -> Block {
        let Self {
            source,
            file,
            outcome,
            problem,
        } = self;
        match problem {
            Some(Reason { message, next_step }) => {
                Block::Line(Tone::Bad, format!("{source}: failed. {message}. {next_step}"))
            }
            None => Block::Line(Tone::Good, format!("{source}: {}, {file}", outcome.replace('_', " "))),
        }
    }
}

fn tell(name: &str, changes: &Changes, format: Format) -> Result<(), Failure> {
    if format == Format::Json {
        output::json(name, changes)
    } else {
        let lines: Vec<_> = changes.sources.iter().map(Change::line).collect();
        output::print(&lines, format)
    }
}

fn result_of(changes: &Changes, done: &str) -> Result<(), Failure> {
    let failed: Vec<_> = changes
        .sources
        .iter()
        .filter(|change| change.problem.is_some())
        .map(|change| change.source.as_str())
        .collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Failure::unexpected(
            format!("the skill couldn't be {done} for {}", failed.join(", ")),
            "The output says why, and what to do.",
        ))
    }
}

#[cfg(test)]
mod tests;
