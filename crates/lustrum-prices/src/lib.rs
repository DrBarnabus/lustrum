//! The prices that Lustrum ships with, each from the day it applied, and newer ones from LiteLLM's list.

mod download;
mod downloaded;
mod file;
pub mod litellm;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use lustrum_model::{Price, Timestamp};

pub use download::{DownloadError, download};
pub use downloaded::{ListError, Update};
pub use file::{PriceFileError, Ratio, nanodollars, start_of_day};

const BUNDLED: &str = include_str!("../prices/claude.toml");
/// The only speed and region that have a multiplier.
const FAST: &str = "fast";
const US: &str = "us";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceFile {
    /// The latest version of LiteLLM's price list that these were compared with.
    pub litellm_commit: String,
    /// 00:00 UTC on the day of that comparison.
    pub compared_at: Timestamp,
    /// The models whose latest price is meant to differ from LiteLLM's.
    pub unlike_litellm: BTreeMap<String, UnlikeLitellm>,
    pub prices: Vec<Price>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlikeLitellm {
    pub reason: String,
    /// What LiteLLM's list said when it was compared.
    pub price: Price,
}

impl PriceFile {
    pub fn bundled() -> Result<Self, PriceFileError> {
        file::read(BUNDLED)
    }
}

/// Whenever each of them starts.
fn costs_the_same(one: &Price, other: &Price) -> bool {
    Price {
        starts_at: other.starts_at,
        ..one.clone()
    } == *other
}
