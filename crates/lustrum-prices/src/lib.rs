//! The prices that Lustrum ships with, each from the day it applied.

mod file;
pub mod litellm;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use lustrum_model::Price;

pub use file::{PriceFileError, Ratio, nanodollars, start_of_day};

const BUNDLED: &str = include_str!("../prices/claude.toml");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceFile {
    /// The latest version of LiteLLM's price list that these were compared with.
    pub litellm_commit: String,
    /// Why a model's latest price is meant to differ from LiteLLM's.
    pub unlike_litellm: BTreeMap<String, String>,
    pub prices: Vec<Price>,
}

impl PriceFile {
    pub fn bundled() -> Result<Self, PriceFileError> {
        file::read(BUNDLED)
    }
}
