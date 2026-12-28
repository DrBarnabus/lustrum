use clap::Subcommand;
use lustrum_protocol::Service;

use crate::{failure::Failure, output::say};

#[derive(Subcommand)]
pub enum ServiceCommand {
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

pub fn run(command: &ServiceCommand) -> Result<(), Failure> {
    let service = Service::find()?;
    match command {
        ServiceCommand::Start => {
            let client = service.connect()?;
            say(&format!("The service is running, {}.", client.service()))
        }
        ServiceCommand::Stop => {
            let was_running = service.stop()?;
            say(if was_running {
                "The service has stopped."
            } else {
                "The service wasn't running."
            })
        }
        ServiceCommand::Restart => {
            let client = service.restart()?;
            say(&format!("The service has restarted, {}.", client.service()))
        }
        ServiceCommand::Enable => {
            let enabled = service.enable_login_start()?;
            // The service must be started again even if this can't be written.
            let said = say(&enabled.message);
            if !enabled.has_stopped_service {
                return said;
            }
            service.connect()?;
            said.and_then(|()| say("The service ran with other folders, so it has restarted."))
        }
        ServiceCommand::Disable => say(&service.disable_login_start()?),
    }
}
