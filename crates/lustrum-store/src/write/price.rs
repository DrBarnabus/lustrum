use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use lustrum_model::{ListedPrice, LongContext, Price, PriceOrigin, Timestamp, TokenRates};
use rusqlite::{Connection, Row, params};

use super::{Writer, integer, optional_integer};
use crate::{ReadError, WriteError};

const MILLION: i128 = 1_000_000;
/// A price per million tokens, times two multipliers in millionths.
const SCALE: i128 = MILLION * MILLION * MILLION;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub speed: Option<String>,
    pub inference_region: Option<String>,
    pub web_searches: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_5m_tokens: i64,
    pub cache_write_1h_tokens: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cost {
    pub nanodollars: i64,
    pub price_id: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rates {
    input: Option<i64>,
    output: Option<i64>,
    cache_read: Option<i64>,
    cache_write_5m: Option<i64>,
    cache_write_1h: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Terms {
    starts_at: i64,
    origin: String,
    withdrawn: bool,
    rates: Rates,
    web_search: Option<i64>,
    long_context_threshold: Option<i64>,
    long_context_rates: Rates,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Multiplier {
    applies_to: String,
    value: String,
    millionths: i64,
    withdrawn: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredPrice {
    pub id: i64,
    terms: Terms,
    multipliers: Vec<Multiplier>,
}

const SPEED: &str = "speed";
const INFERENCE_REGION: &str = "inference_region";

/// The latest override that had started, or else the latest other price that had. A call from before every price takes
/// the first one.
fn in_force(prices: &[StoredPrice], at: i64) -> Option<&StoredPrice> {
    let usable = || prices.iter().filter(|price| !price.terms.withdrawn);
    usable()
        .filter(|price| price.terms.starts_at <= at)
        .max_by_key(|price| {
            (
                price.terms.origin == PriceOrigin::Override.name(),
                price.terms.starts_at,
                Reverse(price.rank()),
            )
        })
        .or_else(|| usable().min_by_key(|price| (price.terms.starts_at, price.rank())))
}

impl StoredPrice {
    fn rank(&self) -> usize {
        let origins = [PriceOrigin::Override, PriceOrigin::Bundled];
        origins
            .iter()
            .position(|origin| origin.name() == self.terms.origin)
            .unwrap_or(origins.len())
    }

    /// In nano-dollars, rounded once to the nearest whole one, with halves rounded up. `None` if a rate that the call
    /// needs is missing, or if the cost is too large to store.
    fn cost(&self, usage: &Usage) -> Option<i64> {
        let context = i128::from(usage.input_tokens)
            + i128::from(usage.cache_read_tokens)
            + i128::from(usage.cache_write_5m_tokens)
            + i128::from(usage.cache_write_1h_tokens);
        let rates = match self.terms.long_context_threshold {
            Some(threshold) if context > i128::from(threshold) => &self.terms.long_context_rates,
            _ => &self.terms.rates,
        };
        let tokens = [
            charge(usage.input_tokens, rates.input)?,
            charge(usage.output_tokens, rates.output)?,
            charge(usage.cache_read_tokens, rates.cache_read)?,
            charge(usage.cache_write_5m_tokens, rates.cache_write_5m)?,
            charge(usage.cache_write_1h_tokens, rates.cache_write_1h)?,
        ]
        .into_iter()
        .try_fold(0_i128, i128::checked_add)?;
        let total = tokens
            .checked_mul(self.multiplier(SPEED, usage.speed.as_deref())?)?
            .checked_mul(self.multiplier(INFERENCE_REGION, usage.inference_region.as_deref())?)?
            .checked_add(charge(usage.web_searches, self.terms.web_search)?.checked_mul(SCALE)?)?;
        i64::try_from(total.checked_add(SCALE / 2)? / SCALE).ok()
    }

    fn multiplier(&self, applies_to: &str, value: Option<&str>) -> Option<i128> {
        let Some(value) = value else {
            return Some(MILLION);
        };
        self.multipliers
            .iter()
            .find(|multiplier| {
                !multiplier.withdrawn && multiplier.applies_to == applies_to && multiplier.value == value
            })
            .map(|multiplier| multiplier.millionths.into())
    }
}

fn charge(count: i64, rate: Option<i64>) -> Option<i128> {
    if count == 0 {
        return Some(0);
    }
    i128::from(count).checked_mul(rate?.into())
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

    /// `None` without an input and output rate.
    fn token_rates(&self) -> Result<Option<TokenRates>, WriteError> {
        let (Some(input), Some(output)) = (self.input, self.output) else {
            return Ok(None);
        };
        Ok(Some(TokenRates {
            input: unsigned(input)?,
            output: unsigned(output)?,
            cache_read: self.cache_read.map(unsigned).transpose()?,
            cache_write_5m: self.cache_write_5m.map(unsigned).transpose()?,
            cache_write_1h: self.cache_write_1h.map(unsigned).transpose()?,
        }))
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

    fn price(&self, model: String, multipliers: &[Multiplier]) -> Result<Price, WriteError> {
        let long_context = match (self.long_context_threshold, self.long_context_rates.token_rates()?) {
            (Some(threshold), Some(rates)) => Some(LongContext {
                threshold_tokens: unsigned(threshold)?,
                rates,
            }),
            _ => None,
        };
        let mut speed_multipliers = BTreeMap::new();
        let mut inference_region_multipliers = BTreeMap::new();
        for multiplier in multipliers.iter().filter(|multiplier| !multiplier.withdrawn) {
            let by_value = match multiplier.applies_to.as_str() {
                SPEED => &mut speed_multipliers,
                INFERENCE_REGION => &mut inference_region_multipliers,
                _ => return Err(WriteError::UnexpectedValue),
            };
            by_value.insert(multiplier.value.clone(), unsigned(multiplier.millionths)?);
        }
        Ok(Price {
            model,
            starts_at: self.starts_at,
            rates: self.rates.token_rates()?.ok_or(WriteError::UnexpectedValue)?,
            long_context,
            web_search_nanodollars: self.web_search.map(unsigned).transpose()?,
            speed_multipliers,
            inference_region_multipliers,
        })
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            starts_at: row.get("starts_at")?,
            origin: row.get("origin")?,
            withdrawn: row.get("withdrawn")?,
            rates: Rates {
                input: row.get("input_nanodollars_per_million")?,
                output: row.get("output_nanodollars_per_million")?,
                cache_read: row.get("cache_read_nanodollars_per_million")?,
                cache_write_5m: row.get("cache_write_5m_nanodollars_per_million")?,
                cache_write_1h: row.get("cache_write_1h_nanodollars_per_million")?,
            },
            web_search: row.get("web_search_nanodollars")?,
            long_context_threshold: row.get("long_context_threshold_tokens")?,
            long_context_rates: Rates {
                input: row.get("long_input_nanodollars_per_million")?,
                output: row.get("long_output_nanodollars_per_million")?,
                cache_read: row.get("long_cache_read_nanodollars_per_million")?,
                cache_write_5m: row.get("long_cache_write_5m_nanodollars_per_million")?,
                cache_write_1h: row.get("long_cache_write_1h_nanodollars_per_million")?,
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

/// Every model's price for a call made at that moment, and each one that takes over from it later, by model and start.
pub fn in_use_and_later(connection: &Connection, now: Timestamp) -> Result<Vec<ListedPrice>, ReadError> {
    let mut statement = connection.prepare_cached(
        "SELECT price.*, model.name FROM price JOIN model ON model.id = model_id
         WHERE NOT withdrawn ORDER BY model.name",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get("id")?, row.get("name")?, Terms::read(row)?)))?;
    let mut models: Vec<(String, Vec<StoredPrice>)> = Vec::new();
    for row in rows {
        let (id, name, terms) = row?;
        let price = StoredPrice {
            id,
            terms,
            multipliers: load_multipliers(connection, id).map_err(while_reading)?,
        };
        match models.last_mut().filter(|(model, _)| *model == name) {
            Some((_, prices)) => prices.push(price),
            None => models.push((name, vec![price])),
        }
    }

    let mut listed = Vec::new();
    for (model, prices) in models {
        let in_use = in_force(&prices, now);
        let later: BTreeSet<i64> = prices
            .iter()
            .map(|price| price.terms.starts_at)
            .filter(|at| *at > now)
            .collect();
        let later = later.into_iter().filter_map(|at| {
            let price = in_force(&prices, at).filter(|price| price.terms.starts_at == at)?;
            (in_use != Some(price)).then_some((price, false))
        });
        for (price, is_in_use) in in_use.map(|price| (price, true)).into_iter().chain(later) {
            let origin = PriceOrigin::ALL
                .iter()
                .find(|origin| origin.name() == price.terms.origin)
                .ok_or(ReadError::UnexpectedValue)?;
            listed.push(ListedPrice {
                origin: *origin,
                is_in_use,
                price: price
                    .terms
                    .price(model.clone(), &price.multipliers)
                    .map_err(while_reading)?,
            });
        }
    }
    Ok(listed)
}

fn while_reading(error: WriteError) -> ReadError {
    match error {
        WriteError::Sqlite(error) => ReadError::Sqlite(error),
        _ => ReadError::UnexpectedValue,
    }
}

fn load_multipliers(connection: &Connection, price_id: i64) -> Result<Vec<Multiplier>, WriteError> {
    let mut statement = connection.prepare_cached("SELECT * FROM price_multiplier WHERE price_id = ?1")?;
    let rows = statement.query_map([price_id], |row| {
        Ok(Multiplier {
            applies_to: row.get("applies_to")?,
            value: row.get("value")?,
            millionths: row.get("multiplier_millionths")?,
            withdrawn: row.get("withdrawn")?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn unsigned(value: i64) -> Result<u64, WriteError> {
    u64::try_from(value).map_err(|_| WriteError::UnexpectedValue)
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
