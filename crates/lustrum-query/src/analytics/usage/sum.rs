use std::collections::HashSet;

use lustrum_model::{Cost, Tokens, Totals, UsageSum};

use super::Used;
use crate::QueryError;

#[derive(Debug, Default)]
pub struct Sum {
    usage: UsageSum,
    sessions: HashSet<i64>,
}

impl Sum {
    pub fn add(&mut self, used: &Used) -> Result<(), QueryError> {
        let more = UsageSum {
            priced_calls: used.priced_calls,
            nanodollars: used.cost_nanodollars,
            unpriced_tokens: used.unpriced_tokens,
            tokens: Tokens {
                input: used.input_tokens,
                output: used.output_tokens,
                thinking: used.thinking_tokens,
                cache_read: used.cache_read_tokens,
                cache_write_5m: used.cache_write_5m_tokens,
                cache_write_1h: used.cache_write_1h_tokens,
            },
        };
        self.usage = self.usage.plus(&more).ok_or(QueryError::TotalTooLarge)?;
        self.sessions.insert(used.session_id);
        Ok(())
    }

    pub fn cost(&self) -> Cost {
        self.usage.usage().cost
    }

    /// Leaves active time at zero.
    pub fn totals(&self) -> Totals {
        Totals {
            usage: self.usage.usage(),
            sessions: self.sessions.len() as u64,
            active_ms: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing(session_id: i64) -> Used {
        Used {
            bucket_starts_at: Some(0),
            session_id,
            thread_id: 1,
            location_id: None,
            skill_id: None,
            model_id: None,
            has_calls: false,
            priced_calls: 0,
            cost_nanodollars: 0,
            unpriced_tokens: 0,
            input_tokens: 0,
            output_tokens: 0,
            thinking_tokens: None,
            cache_read_tokens: 0,
            cache_write_5m_tokens: 0,
            cache_write_1h_tokens: 0,
        }
    }

    fn priced(cost_nanodollars: u64) -> Used {
        Used {
            has_calls: true,
            priced_calls: 1,
            cost_nanodollars,
            ..nothing(1)
        }
    }

    fn sum<const N: usize>(used: [Used; N]) -> Sum {
        let mut sum = Sum::default();
        for used in &used {
            sum.add(used).unwrap();
        }
        sum
    }

    #[test]
    fn a_total_that_does_not_fit_is_an_error() {
        let mut sum = sum([priced(u64::MAX)]);
        assert!(matches!(sum.add(&priced(1)), Err(QueryError::TotalTooLarge)));
    }

    #[test]
    fn a_session_counts_once() {
        let sum = sum([nothing(1), nothing(2), nothing(1)]);
        assert_eq!(sum.totals().sessions, 2);
    }
}
