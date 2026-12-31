//! Makes the files of a release, and looks into what they contain.

mod archive;
mod programs;
#[cfg(test)]
mod tests;

use std::{error::Error, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};

const CHECKOUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Makes the files of a release, and looks into what they contain.
#[derive(Parser)]
#[command(name = "release-files", version)]
struct Arguments {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Check that the checkout can be released with this tag
    CheckTag { tag: String },
    /// Pack the programs for this system, with everything that is installed beside them
    Pack {
        /// The folder that they were built in
        #[arg(long)]
        programs: PathBuf,
        /// The notices of everything that is linked into them
        #[arg(long)]
        notices: PathBuf,
        /// The folder for the archive
        #[arg(long)]
        to: PathBuf,
    },
    /// Check that unpacked programs have the version of the checkout and run on every system that releases are for
    CheckPrograms { folder: PathBuf },
    /// Check that everything that a build has compiled for macOS runs on every version that releases are for
    CheckObjects { build: PathBuf },
}

fn main() -> ExitCode {
    match run(Arguments::parse().task) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(task: Task) -> Result<(), Box<dyn Error>> {
    match task {
        Task::CheckTag { tag } => lustrum_version::check_tag(CHECKOUT, &tag)?,
        Task::Pack { programs, notices, to } => {
            let archive = archive::pack(&programs, &notices, &to)?;
            println!("{}", archive.display());
        }
        Task::CheckPrograms { folder } => {
            for program in archive::PROGRAMS {
                let limits = programs::check(&folder, program, VERSION)?;
                println!("{program} {VERSION}: {limits}");
            }
        }
        Task::CheckObjects { build } => {
            let count = programs::check_objects(&build)?;
            println!("{count} compiled files run on {}", programs::OLDEST_MACOS);
        }
    }
    Ok(())
}
