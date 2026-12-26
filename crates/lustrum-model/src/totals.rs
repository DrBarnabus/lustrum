use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::{Project, Tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    /// The cost of everything that could be priced, or `None` if there was usage and none of it could be.
    pub nanodollars: Option<u64>,
    /// All tokens of the calls that aren't in `nanodollars`.
    pub unpriced_tokens: u64,
}

impl Cost {
    pub const ZERO: Self = Self {
        nanodollars: Some(0),
        unpriced_tokens: 0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub cost: Cost,
    /// Priced or not.
    pub tokens: Tokens,
}

impl Usage {
    pub const ZERO: Self = Self {
        cost: Cost::ZERO,
        tokens: Tokens {
            input: 0,
            output: 0,
            thinking: None,
            cache_read: 0,
            cache_write_5m: 0,
            cache_write_1h: 0,
        },
    };
}

/// The usage of any number of model calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageSum {
    pub priced_calls: u64,
    /// The cost of the priced calls.
    pub nanodollars: u64,
    /// All tokens of the other calls.
    pub unpriced_tokens: u64,
    /// Those of every call.
    pub tokens: Tokens,
}

impl UsageSum {
    pub fn of_call(tokens: Tokens, nanodollars: Option<u64>) -> Self {
        Self {
            priced_calls: nanodollars.is_some().into(),
            nanodollars: nanodollars.unwrap_or(0),
            unpriced_tokens: if nanodollars.is_some() { 0 } else { tokens.total() },
            tokens,
        }
    }

    /// `None` if a number gets too large.
    pub fn plus(self, other: &Self) -> Option<Self> {
        let (one, more) = (self.tokens, other.tokens);
        let thinking = match (one.thinking, more.thinking) {
            (Some(one), Some(more)) => Some(one.checked_add(more)?),
            (one, more) => one.or(more),
        };
        Some(Self {
            priced_calls: self.priced_calls.checked_add(other.priced_calls)?,
            nanodollars: self.nanodollars.checked_add(other.nanodollars)?,
            unpriced_tokens: self.unpriced_tokens.checked_add(other.unpriced_tokens)?,
            tokens: Tokens {
                input: one.input.checked_add(more.input)?,
                output: one.output.checked_add(more.output)?,
                thinking,
                cache_read: one.cache_read.checked_add(more.cache_read)?,
                cache_write_5m: one.cache_write_5m.checked_add(more.cache_write_5m)?,
                cache_write_1h: one.cache_write_1h.checked_add(more.cache_write_1h)?,
            },
        })
    }

    pub fn usage(&self) -> Usage {
        let is_known = self.priced_calls > 0 || self.unpriced_tokens == 0;
        Usage {
            cost: Cost {
                nanodollars: is_known.then_some(self.nanodollars),
                unpriced_tokens: self.unpriced_tokens,
            },
            tokens: self.tokens,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    pub usage: Usage,
    /// Each session once, so those of several groups can add up to more than their total.
    pub sessions: u64,
    /// Overlapping work once, so that of several groups can add up to more than their total.
    pub active_ms: u64,
}

impl Totals {
    pub const ZERO: Self = Self {
        usage: Usage::ZERO,
        sessions: 0,
        active_ms: 0,
    };
}

/// What the numbers in a row have in common. `None` means that it isn't known, or that there is none.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Day(Date),
    Project(Option<Project>),
    Branch {
        project: Option<Project>,
        branch: Option<String>,
    },
    Model(Option<String>),
    Skill(Option<String>),
    MainThread,
    /// Every subagent of one type.
    SubagentType(Option<String>),
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKENS: Tokens = Tokens {
        input: 1,
        output: 1,
        thinking: None,
        cache_read: 1,
        cache_write_5m: 1,
        cache_write_1h: 1,
    };

    fn sum(costs: &[Option<u64>]) -> UsageSum {
        costs.iter().fold(UsageSum::default(), |sum, cost| {
            sum.plus(&UsageSum::of_call(TOKENS, *cost)).unwrap()
        })
    }

    #[test]
    fn a_cost_is_unknown_only_if_there_was_usage_and_none_of_it_was_priced() {
        for (costs, nanodollars, unpriced_tokens) in [
            (&[][..], Some(0), 0),
            (&[None], None, 5),
            (&[Some(0), None], Some(0), 5),
            (&[Some(3), None, Some(4)], Some(7), 5),
        ] {
            let expected = Cost {
                nanodollars,
                unpriced_tokens,
            };
            assert_eq!(sum(costs).usage().cost, expected);
        }
        let without_tokens = UsageSum::of_call(Tokens::default(), None);
        assert_eq!(without_tokens.usage().cost, Cost::ZERO);
    }

    #[test]
    fn a_total_that_does_not_fit_is_none() {
        assert_eq!(sum(&[Some(u64::MAX)]).plus(&sum(&[Some(1)])), None);
    }

    #[test]
    fn thinking_is_unknown_until_a_call_reports_it() {
        let total = |thinking: [Option<u64>; 2]| {
            let [one, other] = thinking.map(|thinking| UsageSum::of_call(Tokens { thinking, ..TOKENS }, Some(1)));
            one.plus(&other).unwrap().usage().tokens.thinking
        };
        assert_eq!(total([None, None]), None);
        assert_eq!(total([Some(0), None]), Some(0));
        assert_eq!(total([Some(2), Some(3)]), Some(5));
    }
}
