use std::{env, io, process::ExitCode};

use clap::Parser;
use lustrum_daemon::{
    CollectError, Config, ConfigError, Daemon, Folders, Inbox, Limits, StartError, WorkerMode, set_up_process,
};

/// Collects and stores Lustrum's data, and answers its clients.
#[derive(Parser)]
#[command(name = "lustrumd", version)]
struct Arguments {
    #[command(subcommand)]
    mode: Option<WorkerMode>,
}

#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Start(#[from] StartError),
    #[error(transparent)]
    Collect(#[from] CollectError),
    #[error("lustrumd could not find its own executable: {0}")]
    Executable(#[source] io::Error),
    #[error("lustrumd could not listen for the signal to stop: {0}")]
    Signal(#[from] ctrlc::Error),
}

fn main() -> ExitCode {
    set_up_process();
    match Arguments::parse().mode {
        Some(worker) => match worker.run() {
            Ok(()) => ExitCode::SUCCESS,
            // The worker has already logged it.
            Err(_) => ExitCode::FAILURE,
        },
        None => match run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!("{error}");
                ExitCode::FAILURE
            }
        },
    }
}

fn run() -> Result<(), RunError> {
    let inbox = Inbox::default();
    let stopper = inbox.stopper();
    ctrlc::set_handler(move || stopper.stop())?;
    let folders = Folders::from_environment().map_err(StartError::from)?;
    let config = Config::read(&folders.config_file())?;
    for warning in &config.warnings {
        tracing::warn!("{warning}");
    }
    let program = env::current_exe().map_err(RunError::Executable)?;
    let mut daemon = Daemon::start(&folders.data, program, Limits::default())?;
    let result = daemon.collect(&config, inbox);
    drop(daemon);
    result?;
    tracing::info!("stopped");
    Ok(())
}
