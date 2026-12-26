use std::{ffi::OsString, io, path::PathBuf, time::Duration};

use clap::Subcommand;
use lustrum_query::worker::{self, Files, WorkerError};

use crate::{DataFolder, log_to_files, platform};

const NAME: &str = "worker";

/// How [`Supervisor`](crate::Supervisor) starts its program. The program must parse this and run it.
#[derive(Debug, Subcommand)]
pub enum WorkerMode {
    #[command(name = NAME, hide = true)]
    Worker { data_folder: PathBuf, copy_wait_ms: u64 },
}

impl WorkerMode {
    /// Answers requests from standard input on standard output, and ends the process as soon as the input closes.
    pub fn run(self) -> Result<(), WorkerError> {
        let Self::Worker {
            data_folder,
            copy_wait_ms,
        } = self;
        let folder = DataFolder::new(data_folder);
        log_to_files(folder.logs(), NAME);
        let files = Files {
            database: folder.database(),
            copy: folder.copy(),
            copy_wait: Duration::from_millis(copy_wait_ms),
        };
        worker::serve(&files, io::stdin(), io::stdout(), |end| match end {
            Ok(()) => platform::exit_now(0),
            Err(error) => {
                tracing::error!("the worker can't go on: {error}");
                platform::exit_now(1)
            }
        })
    }

    pub(crate) fn arguments(folder: &DataFolder, copy_wait: Duration) -> [OsString; 3] {
        [
            NAME.into(),
            folder.path().into(),
            copy_wait.as_millis().to_string().into(),
        ]
    }
}
