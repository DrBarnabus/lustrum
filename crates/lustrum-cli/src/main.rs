use std::{
    io::{self, Write},
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use lustrum_protocol::{Service, ServiceError};

const SERVICE_UNREACHABLE: u8 = 3;

/// Shows where the time, tokens and money of Claude Code sessions went.
#[derive(Parser)]
#[command(name = "lustrum", version)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Control the background service, which collects the data.
    #[command(subcommand)]
    Service(ServiceCommand),
}

#[derive(Subcommand)]
enum ServiceCommand {
    /// Start the service, unless it runs already.
    Start,
    /// Stop the service. It starts again when you next use Lustrum or log in.
    Stop,
    /// Stop the service, if it runs, and start it again.
    Restart,
    /// Start the service whenever you log in, with the folders that this shell's variables lead to.
    Enable,
    /// No longer start the service when you log in. One that runs goes on.
    Disable,
}

fn main() -> ExitCode {
    let Command::Service(command) = Arguments::parse().command;
    match run(&command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr(), "error: {error}");
            exit_code(&error)
        }
    }
}

fn run(command: &ServiceCommand) -> Result<(), ServiceError> {
    let service = Service::find()?;
    match command {
        ServiceCommand::Start => {
            let client = service.connect()?;
            say(&format!("The service is running, {}.", client.service()));
        }
        ServiceCommand::Stop => {
            let was_running = service.stop()?;
            say(if was_running {
                "The service has stopped."
            } else {
                "The service wasn't running."
            });
        }
        ServiceCommand::Restart => {
            let client = service.restart()?;
            say(&format!("The service has restarted, {}.", client.service()));
        }
        ServiceCommand::Enable => {
            let enabled = service.enable_login_start()?;
            say(&enabled.message);
            if enabled.has_stopped_service {
                service.connect()?;
                say("The service ran with other folders, so it has restarted.");
            }
        }
        ServiceCommand::Disable => say(&service.disable_login_start()?),
    }
    Ok(())
}

/// Whoever closed standard output doesn't want to know.
fn say(message: &str) {
    let _ = writeln!(io::stdout(), "{message}");
}

fn exit_code(error: &ServiceError) -> ExitCode {
    match error {
        ServiceError::LoginStart(_) => ExitCode::FAILURE,
        _ => SERVICE_UNREACHABLE.into(),
    }
}
