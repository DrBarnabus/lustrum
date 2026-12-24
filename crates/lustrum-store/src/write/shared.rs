use std::cmp::Ordering;

use rusqlite::Row;

use super::Writer;

/// A row that any item may describe. The newest parser that knows a value counts, whatever order they arrive in.
pub struct Shared<T> {
    pub change_number: i64,
    pub parser_version: u32,
    pub facts: T,
}

impl<T> Shared<T> {
    pub fn read(row: &Row<'_>, facts: T) -> rusqlite::Result<Self> {
        Ok(Self {
            change_number: row.get("change_number")?,
            parser_version: row.get("parser_version")?,
            facts,
        })
    }
}

impl Writer<'_> {
    pub fn share<T: Clone + PartialEq>(
        &self,
        stored: Option<Shared<T>>,
        parser_version: u32,
        read_now: T,
        combine: impl FnOnce(Ordering, T, T) -> T,
    ) -> Option<Shared<T>> {
        let Some(stored) = stored else {
            return Some(Shared {
                change_number: self.changes.next(),
                parser_version,
                facts: read_now,
            });
        };
        let age = parser_version.cmp(&stored.parser_version);
        let facts = combine(age, stored.facts.clone(), read_now);
        let changed = facts != stored.facts;
        (changed || age.is_gt()).then(|| Shared {
            change_number: self.changes.next_if(changed, stored.change_number),
            parser_version: parser_version.max(stored.parser_version),
            facts,
        })
    }
}

/// The newest parser's value, or the preferred one if both are by the same parser.
pub fn newest_of<T>(age: Ordering, stored: T, read_now: T, preferred: fn(T, T) -> T) -> T {
    match age {
        Ordering::Less => stored,
        Ordering::Equal => preferred(stored, read_now),
        Ordering::Greater => read_now,
    }
}

/// The same, but a known value beats a missing one.
pub fn newest<T>(age: Ordering, stored: Option<T>, read_now: Option<T>, preferred: fn(T, T) -> T) -> Option<T> {
    match (stored, read_now) {
        (Some(stored), Some(read_now)) => Some(newest_of(age, stored, read_now, preferred)),
        (stored, read_now) => stored.or(read_now),
    }
}
