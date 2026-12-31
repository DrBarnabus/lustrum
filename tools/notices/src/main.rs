//! Writes the licence notices of everything that is linked into the released programs.

mod collected;
mod crates;
mod document;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use clap::Parser;

use collected::Collected;
use crates::Linked;
use document::Document;

const CHECKOUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Writes the licence notices of everything that is linked into the released programs.
#[derive(Parser)]
struct Arguments {
    /// The system that the programs are for, if not this one
    #[arg(long)]
    target: Option<String>,
    /// The file to write
    #[arg(long, default_value = "target/THIRD-PARTY-NOTICES")]
    to: PathBuf,
}

#[derive(Debug, thiserror::Error)]
enum NoticesError {
    #[error("{} couldn't be read: {source}", file.display())]
    File { file: PathBuf, source: io::Error },
    #[error("{} couldn't be written: {source}", file.display())]
    Write { file: PathBuf, source: io::Error },
    #[error("{command} couldn't be started: {source}")]
    Start { command: String, source: io::Error },
    #[error("{command} failed:\n{message}")]
    Command { command: String, message: String },
    #[error("cargo-about's answer couldn't be read: {0}")]
    About(#[from] serde_json::Error),
    #[error("{file} couldn't be read: {source}")]
    Toml { file: String, source: toml::de::Error },
    #[error("the settings for cargo-about couldn't be written: {0}")]
    Settings(#[source] io::Error),
    #[error("{} lacks the text that notices.toml looks for", .0.display())]
    Part(PathBuf),
    #[error(
        "licences are missing, or nobody has looked at them. tools/notices/notices.toml has to say what they are for:\n{0}"
    )]
    Unclear(String),
}

fn main() -> ExitCode {
    match run(&Arguments::parse()) {
        Ok(summary) => {
            println!("{summary}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: &Arguments) -> Result<String, NoticesError> {
    let checkout = Path::new(CHECKOUT);
    let target = match &arguments.target {
        Some(target) => target.clone(),
        None => output(Command::new("rustc").args(["--print", "host-tuple"]))?
            .trim()
            .to_owned(),
    };
    let collected = Collected::read()?;
    let linked = Linked::find(checkout, &target)?;

    let mut document = Document::default();
    let count = linked.add_to(&mut document, &collected)?;
    collected.add_to(&mut document, checkout)?;

    let text = document.write(&target);
    write(&arguments.to, &text)?;
    Ok(format!(
        "{}: {count} crates and {} other parts, {} texts, {} KB",
        arguments.to.display(),
        collected.parts().collect::<BTreeSet<_>>().len(),
        document.len(),
        text.len() / 1000
    ))
}

fn output(command: &mut Command) -> Result<String, NoticesError> {
    let name = format!("{command:?}");
    let output = command.output().map_err(|source| NoticesError::Start {
        command: name.clone(),
        source,
    })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(NoticesError::Command {
            command: name,
            message: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

fn write(file: &Path, text: &str) -> Result<(), NoticesError> {
    let failed = |file: &Path| {
        let file = file.to_owned();
        |source| NoticesError::Write { file, source }
    };
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder).map_err(failed(folder))?;
    }
    fs::write(file, text).map_err(failed(file))
}

fn read(file: &Path) -> Result<String, NoticesError> {
    match fs::read(file) {
        Ok(content) => Ok(String::from_utf8_lossy(&content).into_owned()),
        Err(source) => Err(NoticesError::File {
            file: file.to_owned(),
            source,
        }),
    }
}
