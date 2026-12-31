//! Everything that Lustrum gets from the internet comes through here.

use std::{io::ErrorKind, time::Duration};

use ureq::{
    config::{Config, ConfigBuilder},
    tls::{RootCerts, TlsConfig},
    typestate::AgentScope,
};

const TIME_LIMIT: Duration = Duration::from_secs(60);

/// Why something can't be downloaded, to go on a sentence that says what. Never quotes anything that was received, such as
/// the address that a server redirects to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DownloadError {
    #[error("its host or a proxy can't be reached or hung up")]
    Unreachable,
    #[error("there is no secure connection to its host")]
    NotSecure,
    #[error("its host answered with the status {0}")]
    Refused(u16),
    #[error("that took too long")]
    TimedOut,
    #[error("it is far too large")]
    TooLarge,
    #[error("the answer of its host makes no sense")]
    InvalidAnswer,
}

impl From<ureq::Error> for DownloadError {
    fn from(error: ureq::Error) -> Self {
        use ureq::Error;

        match error {
            Error::StatusCode(status) => Self::Refused(status),
            Error::Timeout(_) => Self::TimedOut,
            Error::BodyExceedsLimit(_) => Self::TooLarge,
            Error::Rustls(_) | Error::Tls(_) | Error::Pem(_) | Error::TlsRequired | Error::RequireHttpsOnly(_) => {
                Self::NotSecure
            }
            Error::HostNotFound | Error::ConnectionFailed | Error::InvalidProxyUrl | Error::ConnectProxyFailed(_) => {
                Self::Unreachable
            }
            Error::Io(error) => match error.kind() {
                ErrorKind::TimedOut => Self::TimedOut,
                // What rustls reports, such as a certificate that isn't trusted.
                ErrorKind::InvalidData => Self::NotSecure,
                _ => Self::Unreachable,
            },
            _ => Self::InvalidAnswer,
        }
    }
}

/// What is at this address, which has to start with `https`. The limit is on what it takes up once it is decompressed.
/// Blocks for about a minute at most.
///
/// The server learns nothing but the address that it is asked from, and that Lustrum asks.
pub fn download(url: &str, largest_bytes: u64) -> Result<Vec<u8>, DownloadError> {
    get(url, config().build(), largest_bytes)
}

/// Trusts whatever the operating system trusts, so that a company proxy can read the traffic.
fn config() -> ConfigBuilder<AgentScope> {
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    Config::builder()
        .https_only(true)
        .timeout_global(Some(TIME_LIMIT))
        .tls_config(tls)
        .user_agent("lustrum")
}

fn get(url: &str, config: Config, largest_bytes: u64) -> Result<Vec<u8>, DownloadError> {
    let mut response = config.new_agent().get(url).call()?;
    Ok(response.body_mut().with_config().limit(largest_bytes).read_to_vec()?)
}

#[cfg(test)]
mod tests;
