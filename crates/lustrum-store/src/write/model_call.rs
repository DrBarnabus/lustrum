use lustrum_model::{ModelCall, ModelCallKind};
use rusqlite::{Row, params};

use super::{
    Writer, integer, optional_integer,
    price::{Cost, Usage},
};
use crate::WriteError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    kind: String,
    model_id: Option<i64>,
    usage: Usage,
    thinking_tokens: Option<i64>,
}

struct StoredCall {
    position: i64,
    facts: Facts,
    cost: Option<Cost>,
    withdrawn: bool,
}

impl StoredCall {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let nanodollars: Option<i64> = row.get("cost_nanodollars")?;
        let price_id: Option<i64> = row.get("price_id")?;
        Ok(Self {
            position: row.get("position")?,
            facts: Facts {
                kind: row.get("kind")?,
                model_id: row.get("model_id")?,
                usage: Usage {
                    speed: row.get("speed")?,
                    inference_region: row.get("inference_region")?,
                    web_searches: row.get("web_searches")?,
                    input_tokens: row.get("input_tokens")?,
                    output_tokens: row.get("output_tokens")?,
                    cache_read_tokens: row.get("cache_read_tokens")?,
                    cache_write_5m_tokens: row.get("cache_write_5m_tokens")?,
                    cache_write_1h_tokens: row.get("cache_write_1h_tokens")?,
                },
                thinking_tokens: row.get("thinking_tokens")?,
            },
            cost: nanodollars
                .zip(price_id)
                .map(|(nanodollars, price_id)| Cost { nanodollars, price_id }),
            withdrawn: row.get("withdrawn")?,
        })
    }
}

pub enum Calls {
    Replaced(Vec<Facts>),
    /// Used only if none are stored.
    Fallback(Vec<Facts>),
}

impl Writer<'_> {
    pub fn describe_model_call(&mut self, call: &ModelCall) -> Result<Facts, WriteError> {
        let kind = match call.kind {
            ModelCallKind::Message => "message",
            ModelCallKind::Advisor => "advisor",
        };
        Ok(Facts {
            kind: kind.to_owned(),
            model_id: match &call.model {
                Some(model) => Some(self.model(model)?),
                None => None,
            },
            usage: Usage {
                speed: call.speed.clone(),
                inference_region: call.inference_region.clone(),
                web_searches: integer(call.web_searches)?,
                input_tokens: integer(call.tokens.input)?,
                output_tokens: integer(call.tokens.output)?,
                cache_read_tokens: integer(call.tokens.cache_read)?,
                cache_write_5m_tokens: integer(call.tokens.cache_write_5m)?,
                cache_write_1h_tokens: integer(call.tokens.cache_write_1h)?,
            },
            thinking_tokens: optional_integer(call.tokens.thinking)?,
        })
    }

    pub fn store_model_calls(
        &mut self,
        message_id: i64,
        calls: Calls,
        occurred_at: i64,
        time_changed: bool,
    ) -> Result<(), WriteError> {
        let mut stored = self.list(
            "SELECT * FROM model_call WHERE message_id = ?1 ORDER BY position",
            [message_id],
            StoredCall::read,
        )?;
        let calls = match calls {
            Calls::Replaced(calls) => calls,
            Calls::Fallback(calls) if stored.iter().all(|call| call.withdrawn) => calls,
            Calls::Fallback(_) => stored
                .iter()
                .filter(|call| !call.withdrawn)
                .map(|call| call.facts.clone())
                .collect(),
        };
        let mut remaining = stored.drain(..);
        for (position, facts) in (0_i64..).zip(calls) {
            let stored = remaining.next();
            let known_cost = stored.as_ref().and_then(|stored| {
                let costs_the_same =
                    !time_changed && (stored.facts.model_id, &stored.facts.usage) == (facts.model_id, &facts.usage);
                stored.cost.filter(|_| costs_the_same)
            });
            let cost = match (known_cost, facts.model_id) {
                (None, Some(model_id)) => self.price(model_id, occurred_at, &facts.usage)?,
                (known_cost, _) => known_cost,
            };
            let is_stored =
                stored.is_some_and(|stored| !stored.withdrawn && stored.facts == facts && stored.cost == cost);
            if !is_stored {
                self.save_model_call(message_id, position, &facts, cost)?;
            }
        }
        for call in remaining.filter(|call| !call.withdrawn) {
            self.withdraw_model_call(message_id, call.position)?;
        }
        Ok(())
    }

    fn save_model_call(
        &self,
        message_id: i64,
        position: i64,
        facts: &Facts,
        cost: Option<Cost>,
    ) -> Result<(), WriteError> {
        let usage = &facts.usage;
        self.execute(
            "INSERT INTO model_call (change_number, message_id, position, kind, model_id, speed, inference_region,
                                     web_searches, input_tokens, output_tokens, thinking_tokens, cache_read_tokens,
                                     cache_write_5m_tokens, cache_write_1h_tokens, cost_nanodollars, price_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT (message_id, position) DO UPDATE SET
                 change_number = excluded.change_number, kind = excluded.kind, model_id = excluded.model_id,
                 speed = excluded.speed, inference_region = excluded.inference_region,
                 web_searches = excluded.web_searches, input_tokens = excluded.input_tokens,
                 output_tokens = excluded.output_tokens, thinking_tokens = excluded.thinking_tokens,
                 cache_read_tokens = excluded.cache_read_tokens,
                 cache_write_5m_tokens = excluded.cache_write_5m_tokens,
                 cache_write_1h_tokens = excluded.cache_write_1h_tokens,
                 cost_nanodollars = excluded.cost_nanodollars, price_id = excluded.price_id, withdrawn = 0",
            params![
                self.changes.next(),
                message_id,
                position,
                facts.kind,
                facts.model_id,
                usage.speed,
                usage.inference_region,
                usage.web_searches,
                usage.input_tokens,
                usage.output_tokens,
                facts.thinking_tokens,
                usage.cache_read_tokens,
                usage.cache_write_5m_tokens,
                usage.cache_write_1h_tokens,
                cost.map(|cost| cost.nanodollars),
                cost.map(|cost| cost.price_id)
            ],
        )
    }

    fn withdraw_model_call(&self, message_id: i64, position: i64) -> Result<(), WriteError> {
        self.execute(
            "UPDATE model_call SET change_number = ?3, withdrawn = 1, web_searches = 0, input_tokens = 0,
                                   output_tokens = 0, thinking_tokens = NULL, cache_read_tokens = 0,
                                   cache_write_5m_tokens = 0, cache_write_1h_tokens = 0, cost_nanodollars = NULL,
                                   price_id = NULL
             WHERE (message_id, position) = (?1, ?2)",
            [message_id, position, self.changes.next()],
        )
    }
}
