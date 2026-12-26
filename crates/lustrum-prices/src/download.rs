use std::time::Duration;

use ureq::{
    config::{Config, ConfigBuilder},
    tls::{RootCerts, TlsConfig},
    typestate::AgentScope,
};

const LIST: &str = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const TIME_LIMIT: Duration = Duration::from_secs(60);
const LARGEST_LIST_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("LiteLLM's price list can't be downloaded: {0}")]
pub struct DownloadError(#[from] ureq::Error);

/// LiteLLM's price list as it is now. Blocks for about a minute at most.
pub fn download() -> Result<Vec<u8>, DownloadError> {
    get(LIST, config().build(), LARGEST_LIST_BYTES)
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

/// The limit is on what the list takes up once it is decompressed.
fn get(url: &str, config: Config, largest_bytes: u64) -> Result<Vec<u8>, DownloadError> {
    let mut response = config.new_agent().get(url).call()?;
    Ok(response.body_mut().with_config().limit(largest_bytes).read_to_vec()?)
}

#[cfg(test)]
mod tests;
