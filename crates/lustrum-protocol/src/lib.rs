//! How the app and the command line tool talk to `lustrumd`.
//!
//! Both sides first send a [`Hello`]. The client then sends any number of [`ClientMessage`]s, and the service answers
//! each with a [`ServiceMessage`] of the same ID, in any order.

#[cfg(feature = "connection")]
mod client;
#[cfg(feature = "connection")]
pub mod connection;
pub mod frame;
mod hello;
#[cfg(feature = "connection")]
mod home;
mod message;
#[cfg(feature = "connection")]
mod service;

#[cfg(feature = "connection")]
pub use client::{Changes, Client, ClientError, Fresh, FromAnswer, Live, Pending, stop_service};
pub use hello::{Hello, PROTOCOL_VERSION};
#[cfg(feature = "connection")]
pub use home::{Home, HomeError};
pub use message::{Answer, ClientMessage, Freshness, MAX_REQUEST_BYTES, Request, RequestError, ServiceMessage};
#[cfg(all(windows, feature = "connection"))]
pub use service::DETACHED;
#[cfg(feature = "connection")]
pub use service::{ALREADY_RUNNING, EnabledLoginStart, LOGIN_START, Service, ServiceError};
