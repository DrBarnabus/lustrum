//! What `lustrumd` does, for programs that need to do the same without starting it.
//!
//! A program that uses [`Supervisor`] or [`Daemon`] must also be able to run as [`WorkerMode`], or name one that can.

mod daemon;
mod folder;
mod platform;
mod process;
mod supervisor;
mod worker;

pub use daemon::{Daemon, StartError};
pub use folder::{DataFolder, HomeNotSet};
pub use supervisor::{Limits, RequestError, Supervisor};
pub use worker::WorkerMode;
