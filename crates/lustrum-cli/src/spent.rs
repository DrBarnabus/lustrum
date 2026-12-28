//! The fields of JSON output that say what usage cost, which every command that shows it has.

use lustrum_model as model;
use serde::Serialize;

use crate::{
    format,
    output::{Block, Tone},
};

const NANODOLLARS_PER_DOLLAR: f64 = 1e9;

#[derive(Debug, Serialize)]
pub struct Spent {
    /// `None` if there was usage and none of it could be priced.
    pub cost_usd: Option<f64>,
    /// The tokens of the calls that aren't in `cost_usd`.
    pub unpriced_tokens: u64,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Already counted in `output_tokens`. `None` if no call says.
    pub thinking_tokens: Option<u64>,
    pub cache_read_tokens: u64,
    pub cache_write_5m_tokens: u64,
    pub cache_write_1h_tokens: u64,
    /// From 0 to 1, or `None` without input.
    pub cache_hit_rate: Option<f64>,
    #[serde(skip)]
    pub cost_nanodollars: Option<u64>,
}

impl Spent {
    pub fn of(usage: model::Usage) -> Self {
        let model::Usage { cost, tokens } = usage;
        let model::Cost {
            nanodollars,
            unpriced_tokens,
        } = cost;
        Self {
            cost_usd: nanodollars.map(|nanodollars| dollars(nanodollars as f64)),
            unpriced_tokens,
            total_tokens: tokens.total(),
            input_tokens: tokens.input,
            output_tokens: tokens.output,
            thinking_tokens: tokens.thinking,
            cache_read_tokens: tokens.cache_read,
            cache_write_5m_tokens: tokens.cache_write_5m,
            cache_write_1h_tokens: tokens.cache_write_1h,
            cache_hit_rate: tokens.cache_hit_rate(),
            cost_nanodollars: nanodollars,
        }
    }
}

pub fn dollars(nanodollars: f64) -> f64 {
    nanodollars / NANODOLLARS_PER_DOLLAR
}

/// `omitted` of the tokens are in rows that aren't shown.
pub fn unpriced_warning(tokens: u64, omitted: u64) -> Block {
    let mut warning = format!(
        "{} tokens have no known price and aren't in any cost",
        format::count(tokens)
    );
    if omitted > 0 {
        warning = format!(
            "{warning}, {} of them in rows that aren't shown",
            format::count(omitted)
        );
    }
    warning.push_str(". `lustrum prices list` shows the prices");
    Block::Line(Tone::Warning, warning)
}
