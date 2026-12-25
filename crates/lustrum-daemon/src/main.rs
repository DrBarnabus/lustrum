use std::{env, io, process::ExitCode, sync::mpsc};

use clap::Parser;
use lustrum_daemon::{Daemon, Folders, Limits, StartError, WorkerMode};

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
    Start(#[from] StartError),
    #[error("lustrumd could not find its own executable: {0}")]
    Executable(#[source] io::Error),
    #[error("lustrumd could not listen for the signal to stop: {0}")]
    Signal(#[from] ctrlc::Error),
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        // It would report a closed standard error on standard error, and panic.
        .log_internal_errors(false)
        .init();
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
    let (stop, stopped) = mpsc::channel();
    ctrlc::set_handler(move || {
        let _ = stop.send(());
    })?;
    let folders = Folders::from_environment().map_err(StartError::from)?;
    let program = env::current_exe().map_err(RunError::Executable)?;
    let daemon = Daemon::start(&folders.data, program, Limits::default())?;
    tracing::info!("ready");
    let _ = stopped.recv();
    drop(daemon);
    tracing::info!("stopped");
    Ok(())
}
