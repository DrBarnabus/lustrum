#![windows_subsystem = "windows"]

use std::{env, io, process::ExitCode};

use clap::{Parser, Subcommand};
use lustrum_daemon::{
    Claim, CollectError, Config, ConfigError, Daemon, Environment, FolderError, Inbox, Limits, LoginStartMode,
    Registration, StartError, WorkerMode, log_to_files, set_up_process, use_terminal_of_parent, write_agent_guide,
};
use lustrum_protocol::ALREADY_RUNNING;

const LOG_NAME: &str = "lustrumd";

/// Collects and stores Lustrum's data, and answers its clients.
#[derive(Parser)]
#[command(name = "lustrumd", version)]
struct Arguments {
    #[command(subcommand)]
    mode: Option<Mode>,
}

#[derive(Subcommand)]
enum Mode {
    #[command(flatten)]
    Worker(WorkerMode),
    #[command(flatten)]
    LoginStart(LoginStartMode),
}

#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error(transparent)]
    Folder(#[from] FolderError),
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

impl RunError {
    fn exit_code(&self) -> ExitCode {
        match self {
            Self::Folder(FolderError::AlreadyRunning) => ALREADY_RUNNING.into(),
            _ => ExitCode::FAILURE,
        }
    }
}

fn main() -> ExitCode {
    set_up_process();
    let arguments = Arguments::try_parse();
    // Ctrl+C must only reach the service, which then ends its worker.
    if !matches!(
        arguments,
        Ok(Arguments {
            mode: Some(Mode::Worker(_))
        })
    ) {
        use_terminal_of_parent();
    }
    match arguments.unwrap_or_else(|error| error.exit()).mode {
        Some(Mode::Worker(worker)) => match worker.run() {
            Ok(()) => ExitCode::SUCCESS,
            // The worker has already logged it.
            Err(_) => ExitCode::FAILURE,
        },
        Some(Mode::LoginStart(change)) => change.run(Registration::of_user),
        None => match run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!("{error}");
                error.exit_code()
            }
        },
    }
}

fn run() -> Result<(), RunError> {
    let inbox = Inbox::default();
    let stopper = inbox.stopper();
    ctrlc::set_handler(move || stopper.stop())?;
    let environment = Environment::read()?;
    let claim = Claim::take(&environment).inspect_err(|error| {
        // Losing a race to start is normal.
        if !matches!(error, FolderError::AlreadyRunning)
            && let Ok(state) = environment.home.state_folder()
        {
            log_to_files(state.join("logs"), LOG_NAME);
        }
    })?;
    let folders = &claim.folders;
    log_to_files(folders.data.logs(), LOG_NAME);
    write_agent_guide(&folders.config);
    let config = Config::read(&folders.config_file(), &folders.default_source)?;
    config.log_warnings();
    let program = env::current_exe().map_err(RunError::Executable)?;
    let mut daemon = Daemon::start(claim, program, Limits::default())?;
    daemon.listen(&config, &inbox)?;
    let result = daemon.collect(&config, inbox);
    drop(daemon);
    result?;
    tracing::info!("stopped");
    Ok(())
}
