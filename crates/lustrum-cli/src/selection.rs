//! What was asked about, as every output of numbers over a period begins.

use lustrum_model as model;
use serde::Serialize;

use crate::{
    filters::{Chosen, WiderPeriod},
    output::{self, Block, Tone},
    project::Project,
};

#[derive(Debug, Serialize)]
pub struct Selection {
    /// `None` if a date is left open and nothing has been recorded.
    pub period: Option<Period>,
    pub time_zone: String,
    pub filter: Filter,
    /// Numbers can then be too low.
    pub is_importing: bool,
}

#[derive(Debug, Serialize)]
pub struct Period {
    pub first: String,
    pub last: String,
}

/// An empty list is no condition, and `null` in one stands for what has no such value or whose isn't known.
#[derive(Debug, Serialize)]
pub struct Filter {
    pub projects: Vec<Option<Project>>,
    pub branches: Vec<Option<String>>,
    pub worktrees: Vec<Option<String>>,
    pub models: Vec<Option<String>>,
    pub sources: Vec<String>,
}

impl Selection {
    pub fn new(chosen: Chosen, period: Option<model::Period>, is_importing: bool) -> Self {
        let Chosen { filter, projects, .. } = chosen;
        let model::Filter {
            dates: _,
            time_zone,
            projects: keys,
            models,
            sources,
            branches,
            worktrees,
            weekdays: _,
            hours: _,
            threads: _,
        } = filter;
        let mut projects = projects.iter();
        let projects = keys
            .iter()
            .map(|key| key.as_ref().and_then(|_| projects.next()).map(Project::of))
            .collect();
        Self {
            period: period.map(|model::Period { first, last }| Period {
                first: first.to_string(),
                last: last.to_string(),
            }),
            time_zone,
            filter: Filter {
                projects,
                branches,
                worktrees,
                models,
                sources,
            },
            is_importing,
        }
    }

    /// Whether a date without its year says which day is meant.
    pub fn is_within_a_year(&self) -> bool {
        self.period.as_ref().is_none_or(|Period { first, last }| {
            let years = first.split('-').next().zip(last.split('-').next());
            years.is_some_and(|(first, last)| first == last)
        })
    }

    /// The period, with `about` after it, then the conditions, and a warning if an import is under way.
    pub fn header(&self, about: &str, conditions: Option<&str>) -> Vec<Block> {
        let period = self.period.as_ref().map_or_else(
            || "nothing recorded yet".to_owned(),
            |period| format!("{} to {}", period.first, period.last),
        );
        let mut blocks = vec![Block::Line(
            Tone::Heading,
            format!("{period} ({}){about}", self.time_zone),
        )];
        if let Some(conditions) = conditions {
            blocks.push(Block::Line(Tone::Plain, format!("only: {conditions}")));
        }
        if self.is_importing {
            blocks.push(output::importing_warning());
        }
        blocks
    }
}

/// Says that nothing matched, and what to try.
pub fn nothing_matched(what: &str, is_filtered: bool, wider_period: Option<WiderPeriod>) -> Block {
    let hint = match (is_filtered, wider_period.map(WiderPeriod::options)) {
        (true, Some(wider)) => format!("Check the values, or try {wider}."),
        (true, None) => "Check the values.".to_owned(),
        (false, Some(wider)) => format!("Try {wider}, or see `lustrum status`."),
        (false, None) => "See `lustrum status`.".to_owned(),
    };
    Block::Line(Tone::Plain, format!("nothing matched: no {what}. {hint}"))
}
