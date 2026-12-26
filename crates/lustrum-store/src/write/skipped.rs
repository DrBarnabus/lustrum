use std::collections::BTreeMap;

use lustrum_model::{SkipReason, Skipped, SkippedCount};
use rusqlite::{Connection, Row, params, types::Type};

use super::{Writer, integer, source::Item};
use crate::WriteError;

const MALFORMED: &str = "malformed";
const UNKNOWN_TYPE: &str = "unknown_type";

pub fn list(
    connection: &Connection,
    source: &str,
    parser_version: u32,
) -> Result<BTreeMap<String, Vec<SkippedCount>>, WriteError> {
    let mut statement = connection.prepare_cached(
        "SELECT source_item.name, reason, detail, skipped.name, times
         FROM source JOIN source_item ON source_item.source_id = source.id
                     JOIN skipped ON skipped.source_item_id = source_item.id
         WHERE source.name = ?1 AND source_item.parser_version >= ?2",
    )?;
    let rows = statement.query_map(params![source, parser_version], |row| Ok((row.get(0)?, read(row, 1)?)))?;
    let mut items: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for row in rows {
        let (item, count) = row?;
        items.entry(item).or_default().push(count);
    }
    Ok(items)
}

pub fn list_in(connection: &Connection, source: &str, item: &str) -> Result<Vec<SkippedCount>, WriteError> {
    let mut statement = connection.prepare_cached(
        "SELECT reason, detail, skipped.name, times
         FROM source JOIN source_item ON source_item.source_id = source.id
                     JOIN skipped ON skipped.source_item_id = source_item.id
         WHERE source.name = ?1 AND source_item.name = ?2",
    )?;
    let rows = statement.query_map([source, item], |row| read(row, 0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn read(row: &Row<'_>, first: usize) -> rusqlite::Result<SkippedCount> {
    let (reason, detail): (String, _) = (row.get(first)?, row.get(first + 1)?);
    let name: String = row.get(first + 2)?;
    let reason = match reason.as_str() {
        MALFORMED => SkipReason::Malformed { error: detail },
        UNKNOWN_TYPE => SkipReason::UnknownType {
            of: detail,
            name: Some(name).filter(|name| !name.is_empty()),
        },
        _ => {
            return Err(rusqlite::Error::InvalidColumnType(
                first,
                "reason".to_owned(),
                Type::Text,
            ));
        }
    };
    let times: i64 = row.get(first + 3)?;
    Ok(SkippedCount {
        reason,
        times: times.unsigned_abs(),
    })
}

impl Writer<'_> {
    pub fn store_skipped(&mut self, item: &Item<'_>, skipped: &Skipped) -> Result<(), WriteError> {
        let (reason, detail, name) = match &skipped.reason {
            SkipReason::Malformed { error } => (MALFORMED, error, ""),
            SkipReason::UnknownType { of, name } => (UNKNOWN_TYPE, of, name.as_deref().unwrap_or_default()),
        };
        let counted: Option<(i64, i64)> = self.find(
            "SELECT times, last_position FROM skipped
             WHERE source_item_id = ?1 AND reason = ?2 AND detail = ?3 AND name = ?4",
            params![item.id, reason, detail, name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let (mut times, counted_to) = counted.map_or((0, None), |(times, last)| (times, Some(last)));
        let mut last_position = counted_to;
        for position in &skipped.positions {
            let position = Some(integer(*position)?);
            if position > counted_to {
                times += 1;
                last_position = last_position.max(position);
            }
        }
        if last_position == counted_to {
            return Ok(());
        }
        self.execute(
            "INSERT INTO skipped (source_item_id, reason, detail, name, times, last_position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT DO UPDATE SET times = excluded.times, last_position = excluded.last_position",
            params![item.id, reason, detail, name, times, last_position],
        )
    }
}
