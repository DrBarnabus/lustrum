use std::collections::{BTreeMap, BTreeSet};

use lustrum_model::{Price, PriceOrigin, Timestamp, TokenRates};
use rusqlite::{Connection, params};

use super::{Writer, integer, optional_integer};
use crate::{
    WriteError,
    price::{INFERENCE_REGION, Multiplier, Rates, SPEED, StoredPrice, Terms, Usage, in_force, load_multipliers},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cost {
    pub nanodollars: i64,
    pub price_id: i64,
}

impl Rates {
    const UNKNOWN: Self = Self {
        input: None,
        output: None,
        cache_read: None,
        cache_write_5m: None,
        cache_write_1h: None,
    };

    fn new(rates: &TokenRates) -> Result<Self, WriteError> {
        Ok(Self {
            input: Some(integer(rates.input)?),
            output: Some(integer(rates.output)?),
            cache_read: optional_integer(rates.cache_read)?,
            cache_write_5m: optional_integer(rates.cache_write_5m)?,
            cache_write_1h: optional_integer(rates.cache_write_1h)?,
        })
    }
}

impl Terms {
    fn new(origin: PriceOrigin, price: &Price) -> Result<Self, WriteError> {
        let long_context = price.long_context.as_ref();
        Ok(Self {
            starts_at: price.starts_at,
            origin: origin.name().to_owned(),
            withdrawn: false,
            rates: Rates::new(&price.rates)?,
            web_search: optional_integer(price.web_search_nanodollars)?,
            long_context_threshold: optional_integer(long_context.map(|long| long.threshold_tokens))?,
            long_context_rates: match long_context {
                Some(long) => Rates::new(&long.rates)?,
                None => Rates::UNKNOWN,
            },
        })
    }
}

pub fn list(connection: &Connection, origin: PriceOrigin) -> Result<Vec<Price>, WriteError> {
    let mut statement = connection.prepare_cached(
        "SELECT price.*, model.name FROM price JOIN model ON model.id = model_id
         WHERE origin = ?1 AND NOT withdrawn ORDER BY model.name, starts_at",
    )?;
    let rows = statement.query_map([origin.name()], |row| {
        Ok((row.get("id")?, row.get("name")?, Terms::read(row)?))
    })?;
    let mut prices = Vec::new();
    for row in rows {
        let (id, model, terms) = row?;
        prices.push(terms.price(model, &load_multipliers(connection, id)?)?);
    }
    Ok(prices)
}

impl Writer<'_> {
    pub fn price(&mut self, model_id: i64, at: i64, usage: &Usage) -> Result<Option<Cost>, WriteError> {
        if !self.caches.prices.contains_key(&model_id) {
            let prices = self.load_prices(model_id)?;
            self.caches.prices.insert(model_id, prices);
        }
        let prices = self.caches.prices.get(&model_id);
        Ok(prices.and_then(|prices| in_force(prices, at)).and_then(|price| {
            Some(Cost {
                nanodollars: price.cost(usage)?,
                price_id: price.id,
            })
        }))
    }

    fn load_prices(&self, model_id: i64) -> Result<Vec<StoredPrice>, WriteError> {
        let mut prices = self.list("SELECT * FROM price WHERE model_id = ?1", [model_id], |row| {
            Ok(StoredPrice {
                id: row.get("id")?,
                terms: Terms::read(row)?,
                multipliers: Vec::new(),
            })
        })?;
        for price in &mut prices {
            price.multipliers = load_multipliers(self.connection, price.id)?;
        }
        Ok(prices)
    }

    /// Returns whether any price is different.
    pub fn replace_prices(&mut self, lists: &[(PriceOrigin, &[Price])]) -> Result<bool, WriteError> {
        let mut repriced = BTreeSet::new();
        for (origin, prices) in lists {
            repriced.extend(self.replace_prices_from(*origin, prices)?);
        }
        if repriced.is_empty() {
            return Ok(false);
        }
        self.reprice(&repriced.into_iter().collect::<Vec<_>>())?;
        Ok(true)
    }

    /// Returns the models whose prices are different, and whose calls still have their old costs.
    fn replace_prices_from(&mut self, origin: PriceOrigin, prices: &[Price]) -> Result<Vec<i64>, WriteError> {
        let mut listed: BTreeMap<i64, BTreeMap<Timestamp, &Price>> = self
            .list(
                "SELECT DISTINCT model_id FROM price WHERE origin = ?1 AND NOT withdrawn",
                [origin.name()],
                |row| Ok((row.get(0)?, BTreeMap::new())),
            )?
            .into_iter()
            .collect();
        for price in prices {
            let model_id = self.model(&price.model)?;
            listed.entry(model_id).or_default().insert(price.starts_at, price);
        }
        let mut repriced = Vec::new();
        for (model_id, listed) in listed {
            let before = self.load_prices(model_id)?;
            self.replace_prices_of(model_id, origin, &listed, &before)?;
            let after = self.load_prices(model_id)?;
            if after != before {
                repriced.push(model_id);
            }
            self.caches.prices.insert(model_id, after);
        }
        Ok(repriced)
    }

    fn replace_prices_of(
        &self,
        model_id: i64,
        origin: PriceOrigin,
        listed: &BTreeMap<Timestamp, &Price>,
        stored: &[StoredPrice],
    ) -> Result<(), WriteError> {
        let stored = || stored.iter().filter(|price| price.terms.origin == origin.name());
        for price in stored().filter(|price| !price.terms.withdrawn && !listed.contains_key(&price.terms.starts_at)) {
            self.withdraw_price(price.id)?;
        }
        for price in listed.values() {
            self.store_price(
                model_id,
                origin,
                price,
                stored().find(|stored| stored.terms.starts_at == price.starts_at),
            )?;
        }
        Ok(())
    }

    fn store_price(
        &self,
        model_id: i64,
        origin: PriceOrigin,
        price: &Price,
        stored: Option<&StoredPrice>,
    ) -> Result<(), WriteError> {
        let terms = Terms::new(origin, price)?;
        if stored.is_none_or(|stored| stored.terms != terms) {
            self.save_price(model_id, &terms)?;
        }
        let (price_id, stored) = match stored {
            Some(stored) => (stored.id, stored.multipliers.as_slice()),
            None => (self.connection.last_insert_rowid(), [].as_slice()),
        };

        let mut multipliers = Vec::new();
        for (applies_to, values) in [
            (SPEED, &price.speed_multipliers),
            (INFERENCE_REGION, &price.inference_region_multipliers),
        ] {
            for (value, millionths) in values {
                multipliers.push(Multiplier {
                    applies_to: applies_to.to_owned(),
                    value: value.clone(),
                    millionths: integer(*millionths)?,
                    withdrawn: false,
                });
            }
        }
        for old in stored {
            if !multipliers
                .iter()
                .any(|new| (&new.applies_to, &new.value) == (&old.applies_to, &old.value))
            {
                multipliers.push(Multiplier {
                    withdrawn: true,
                    ..old.clone()
                });
            }
        }
        for multiplier in multipliers.iter().filter(|multiplier| !stored.contains(multiplier)) {
            self.save_multiplier(price_id, multiplier)?;
        }
        Ok(())
    }

    fn withdraw_price(&self, id: i64) -> Result<(), WriteError> {
        self.execute(
            "UPDATE price SET change_number = ?2, withdrawn = 1 WHERE id = ?1",
            [id, self.changes.next()],
        )
    }

    fn save_price(&self, model_id: i64, terms: &Terms) -> Result<(), WriteError> {
        let (rates, long_rates) = (&terms.rates, &terms.long_context_rates);
        self.execute(
            "INSERT INTO price (change_number, model_id, starts_at, origin, withdrawn, input_nanodollars_per_million,
                                output_nanodollars_per_million, cache_read_nanodollars_per_million,
                                cache_write_5m_nanodollars_per_million, cache_write_1h_nanodollars_per_million,
                                web_search_nanodollars, long_context_threshold_tokens,
                                long_input_nanodollars_per_million, long_output_nanodollars_per_million,
                                long_cache_read_nanodollars_per_million, long_cache_write_5m_nanodollars_per_million,
                                long_cache_write_1h_nanodollars_per_million)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT (model_id, starts_at, origin) DO UPDATE SET
                 change_number = excluded.change_number, withdrawn = excluded.withdrawn,
                 input_nanodollars_per_million = excluded.input_nanodollars_per_million,
                 output_nanodollars_per_million = excluded.output_nanodollars_per_million,
                 cache_read_nanodollars_per_million = excluded.cache_read_nanodollars_per_million,
                 cache_write_5m_nanodollars_per_million = excluded.cache_write_5m_nanodollars_per_million,
                 cache_write_1h_nanodollars_per_million = excluded.cache_write_1h_nanodollars_per_million,
                 web_search_nanodollars = excluded.web_search_nanodollars,
                 long_context_threshold_tokens = excluded.long_context_threshold_tokens,
                 long_input_nanodollars_per_million = excluded.long_input_nanodollars_per_million,
                 long_output_nanodollars_per_million = excluded.long_output_nanodollars_per_million,
                 long_cache_read_nanodollars_per_million = excluded.long_cache_read_nanodollars_per_million,
                 long_cache_write_5m_nanodollars_per_million = excluded.long_cache_write_5m_nanodollars_per_million,
                 long_cache_write_1h_nanodollars_per_million = excluded.long_cache_write_1h_nanodollars_per_million",
            params![
                self.changes.next(),
                model_id,
                terms.starts_at,
                terms.origin,
                terms.withdrawn,
                rates.input,
                rates.output,
                rates.cache_read,
                rates.cache_write_5m,
                rates.cache_write_1h,
                terms.web_search,
                terms.long_context_threshold,
                long_rates.input,
                long_rates.output,
                long_rates.cache_read,
                long_rates.cache_write_5m,
                long_rates.cache_write_1h
            ],
        )
    }

    fn save_multiplier(&self, price_id: i64, multiplier: &Multiplier) -> Result<(), WriteError> {
        self.execute(
            "INSERT INTO price_multiplier (change_number, price_id, applies_to, value, multiplier_millionths, withdrawn)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (price_id, applies_to, value) DO UPDATE SET
                 change_number = excluded.change_number, multiplier_millionths = excluded.multiplier_millionths,
                 withdrawn = excluded.withdrawn",
            params![
                self.changes.next(),
                price_id,
                multiplier.applies_to,
                multiplier.value,
                multiplier.millionths,
                multiplier.withdrawn
            ],
        )
    }
}
