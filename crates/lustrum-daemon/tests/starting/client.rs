use std::{env, io, process};

use lustrum_model::{DateRange, Dimension, Filter, ReportRequest};
use lustrum_protocol::{Client, Service, ServiceError};

/// Does what its argument says, and then names the service that it is connected to.
pub fn run() {
    let action = env::args().nth(1).unwrap();
    #[cfg(windows)]
    if action == "run-service" {
        let service = env::current_exe().unwrap().with_file_name(crate::installation::SERVICE);
        let status = process::Command::new(service).status().unwrap();
        process::exit(status.code().unwrap_or(1));
    }
    if action == "stay-when-told" {
        io::stdin().read_line(&mut String::new()).unwrap();
    }
    match act(&action) {
        Ok(client) => {
            println!("{}", client.service());
            if action.starts_with("stay") {
                io::copy(&mut io::stdin(), &mut io::sink()).unwrap();
            }
        }
        Err(error) => {
            eprintln!("{error}");
            process::exit(1);
        }
    }
}

fn act(action: &str) -> Result<Client, ServiceError> {
    let service = Service::find()?;
    match action {
        "restart" => service.restart(),
        "ask" => {
            let client = service.connect()?;
            let request = ReportRequest {
                filter: Filter::new("UTC", DateRange::default()),
                by: Dimension::Tool,
            };
            client.report(request, None)?.wait()?;
            Ok(client)
        }
        _ => service.connect(),
    }
}
