//! What `lustrumd` does, for programs that need to do the same without starting it.
//!
//! A program that uses [`Supervisor`] or [`Daemon`] must also be able to run as [`WorkerMode`], or name one that can.

mod agent_guide;
#[cfg(test)]
mod captured_log;
mod collecting;
mod config;
mod contained;
mod daemon;
mod defects;
#[cfg(test)]
mod fixtures;
mod folder;
mod live;
mod login_start;
mod platform;
mod prices;
mod process;
mod reindex;
mod same_folder;
mod schedule;
mod server;
mod setup;
mod status;
mod supervisor;
mod updates;
mod worker;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub use agent_guide::write_agent_guide;
pub use collecting::{CollectError, Inbox, Stopper};
pub use config::{Config, ConfigError, UnknownKey, Warning};
pub use daemon::{Daemon, StartError};
pub use folder::{Claim, DataFolder, Environment, FolderError, Folders};
pub use login_start::{Change, LoginStartError, LoginStartMode, Registered, Registration};
pub use platform::use_terminal_of_parent;
pub use setup::{log_to_files, set_up_process};
pub use supervisor::{Limits, RequestError, Supervisor};
pub use worker::WorkerMode;

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}
