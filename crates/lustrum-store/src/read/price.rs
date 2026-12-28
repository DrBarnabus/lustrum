use std::collections::BTreeSet;

use lustrum_model::{ListedPrice, PriceOrigin, Timestamp};

use super::Snapshot;
use crate::{
    ReadError, WriteError,
    price::{StoredPrice, Terms, in_force, load_multipliers},
};

impl Snapshot<'_> {
    /// Every model's price for a call made at that moment, and each one that takes over from it later, by model and
    /// start. Withdrawn prices are left out.
    pub fn prices(&self, now: Timestamp) -> Result<Vec<ListedPrice>, ReadError> {
        let mut statement = self.transaction.prepare_cached(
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
                multipliers: load_multipliers(&self.transaction, id).map_err(while_reading)?,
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
}

fn while_reading(error: WriteError) -> ReadError {
    match error {
        WriteError::Sqlite(error) => ReadError::Sqlite(error),
        _ => ReadError::UnexpectedValue,
    }
}
