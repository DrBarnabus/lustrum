//! Reads results by column, which is far quicker for many rows than asking DuckDB for each value.

use duckdb::{
    Params, Statement,
    arrow::{
        array::{Array, BooleanArray, Int64Array, StringArray, UInt64Array},
        record_batch::RecordBatch,
    },
    types::FromSqlError,
};

use crate::QueryError;

pub trait Cell: Sized {
    type Array: Array + 'static;
    const CAN_BE_NULL: bool = false;

    fn at(row: usize, column: &Self::Array) -> Self;
}

macro_rules! cells {
    ($($cell:ty => $array:ty;)*) => {$(
        impl Cell for $cell {
            type Array = $array;

            fn at(row: usize, column: &$array) -> Self {
                column.value(row)
            }
        }
    )*};
}

cells! {
    i64 => Int64Array;
    u64 => UInt64Array;
    bool => BooleanArray;
}

impl Cell for String {
    type Array = StringArray;

    fn at(row: usize, column: &StringArray) -> Self {
        column.value(row).to_owned()
    }
}

impl<T: Cell> Cell for Option<T> {
    type Array = T::Array;
    const CAN_BE_NULL: bool = true;

    fn at(row: usize, column: &T::Array) -> Self {
        column.is_valid(row).then(|| T::at(row, column))
    }
}

pub trait ReadRow: Sized {
    fn read_batch(batch: &RecordBatch, visit: impl FnMut(Self) -> Result<(), QueryError>) -> Result<(), QueryError>;
}

/// Declares rows whose fields have the names and types of a query's columns.
macro_rules! rows {
    ($($(#[$attribute:meta])* struct $row:ident { $($column:ident: $type:ty,)* })*) => {$(
        $(#[$attribute])*
        struct $row {
            $($column: $type,)*
        }

        impl $crate::rows::ReadRow for $row {
            fn read_batch(
                batch: &duckdb::arrow::record_batch::RecordBatch,
                mut visit: impl FnMut(Self) -> Result<(), $crate::QueryError>,
            ) -> Result<(), $crate::QueryError> {
                $(let $column = $crate::rows::column::<$type>(batch, stringify!($column))?;)*
                for row in 0..batch.num_rows() {
                    visit(Self { $($column: $crate::rows::Cell::at(row, $column),)* })?;
                }
                Ok(())
            }
        }
    )*};
}
pub(crate) use rows;

pub fn column<'a, T: Cell>(batch: &'a RecordBatch, name: &str) -> Result<&'a T::Array, QueryError> {
    batch
        .column_by_name(name)
        .and_then(|column| column.as_any().downcast_ref::<T::Array>())
        .filter(|column| T::CAN_BE_NULL || column.null_count() == 0)
        .ok_or_else(|| duckdb::Error::from(FromSqlError::InvalidType).into())
}

pub fn read<R: ReadRow>(
    statement: &mut Statement<'_>,
    params: impl Params,
    mut visit: impl FnMut(R),
) -> Result<(), QueryError> {
    try_read(statement, params, |row| {
        visit(row);
        Ok(())
    })
}

/// Stops at the first row that can't be used.
pub fn try_read<R: ReadRow>(
    statement: &mut Statement<'_>,
    params: impl Params,
    mut visit: impl FnMut(R) -> Result<(), QueryError>,
) -> Result<(), QueryError> {
    for batch in statement.stream_arrow(params)? {
        R::read_batch(&batch?, &mut visit)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use duckdb::Connection;

    use super::*;
    use crate::replica::config;

    rows! {
        #[derive(Debug, PartialEq)]
        struct Example {
            number: i64,
            is_even: Option<bool>,
        }
    }

    fn examples(query: &str) -> Result<Vec<Example>, QueryError> {
        let connection = Connection::open_in_memory_with_flags(config()?)?;
        let mut examples = Vec::new();
        read(&mut connection.prepare(query)?, [], |example| examples.push(example))?;
        Ok(examples)
    }

    #[test]
    fn columns_are_found_by_name() {
        let found =
            examples("SELECT NULL::BOOLEAN AS is_even, 7::BIGINT AS number UNION ALL SELECT true, 8 ORDER BY 2");
        let expected = [(7, None), (8, Some(true))].map(|(number, is_even)| Example { number, is_even });
        assert_eq!(found.unwrap(), expected);
    }

    #[test]
    fn a_column_that_does_not_fit_is_an_error() {
        for query in [
            "SELECT 7::BIGINT AS other, true AS is_even",
            "SELECT 7::INTEGER AS number, true AS is_even",
            "SELECT NULL::BIGINT AS number, true AS is_even",
        ] {
            assert!(matches!(examples(query), Err(QueryError::DuckDb(_))), "{query}");
        }
    }
}
