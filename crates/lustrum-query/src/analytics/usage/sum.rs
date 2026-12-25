use std::collections::HashSet;

use lustrum_model::{Cost, Tokens, Totals, Usage};

use super::Used;
use crate::QueryError;

#[derive(Debug, Default)]
pub struct Sum {
    priced_calls: u64,
    nanodollars: u64,
    unpriced_tokens: u64,
    tokens: Tokens,
    sessions: HashSet<i64>,
}

impl Sum {
    pub fn add(&mut self, used: &Used) -> Result<(), QueryError> {
        let tokens = &mut self.tokens;
        let thinking = used
            .thinking_tokens
            .map(|more| (tokens.thinking.get_or_insert(0), more));
        let additions = [
            (&mut self.priced_calls, used.priced_calls),
            (&mut self.nanodollars, used.cost_nanodollars),
            (&mut self.unpriced_tokens, used.unpriced_tokens),
            (&mut tokens.input, used.input_tokens),
            (&mut tokens.output, used.output_tokens),
            (&mut tokens.cache_read, used.cache_read_tokens),
            (&mut tokens.cache_write_5m, used.cache_write_5m_tokens),
            (&mut tokens.cache_write_1h, used.cache_write_1h_tokens),
        ];
        for (total, more) in additions.into_iter().chain(thinking) {
            *total = total.checked_add(more).ok_or(QueryError::TotalTooLarge)?;
        }
        self.sessions.insert(used.session_id);
        Ok(())
    }

    pub fn cost(&self) -> Cost {
        let is_known = self.priced_calls > 0 || self.unpriced_tokens == 0;
        Cost {
            nanodollars: is_known.then_some(self.nanodollars),
            unpriced_tokens: self.unpriced_tokens,
        }
    }

    /// Leaves active time at zero.
    pub fn totals(&self) -> Totals {
        Totals {
            usage: Usage {
                cost: self.cost(),
                tokens: self.tokens,
            },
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

    fn unpriced(unpriced_tokens: u64) -> Used {
        Used {
            has_calls: true,
            unpriced_tokens,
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
    fn a_cost_is_unknown_only_if_there_was_usage_and_none_of_it_was_priced() {
        for (sum, nanodollars, unpriced_tokens) in [
            (sum([]), Some(0), 0),
            (sum([nothing(1)]), Some(0), 0),
            (sum([unpriced(0)]), Some(0), 0),
            (sum([unpriced(5)]), None, 5),
            (sum([priced(0), unpriced(5)]), Some(0), 5),
            (sum([priced(3), unpriced(5), priced(4)]), Some(7), 5),
        ] {
            let expected = Cost {
                nanodollars,
                unpriced_tokens,
            };
            assert_eq!(sum.cost(), expected);
        }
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

    #[test]
    fn thinking_is_unknown_until_a_call_reports_it() {
        let thinking = |thinking_tokens| Used {
            thinking_tokens,
            ..priced(1)
        };
        let total = |used| sum(used).totals().usage.tokens.thinking;
        assert_eq!(total([thinking(None), thinking(None)]), None);
        assert_eq!(total([thinking(Some(0)), thinking(None)]), Some(0));
        assert_eq!(total([thinking(Some(2)), thinking(Some(3))]), Some(5));
    }
}
