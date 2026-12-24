use std::sync::Arc;

use duckdb::arrow::{
    array::{ArrayRef, BooleanArray, Int64Array, StringArray},
    error::ArrowError,
    record_batch::RecordBatch,
};

pub fn batch(names: &[&str], columns: Vec<ArrayRef>) -> Result<RecordBatch, ArrowError> {
    RecordBatch::try_from_iter_with_nullable(names.iter().zip(columns).map(|(name, column)| (*name, column, true)))
}

pub trait Column: Sized {
    fn array<'a>(values: impl Iterator<Item = &'a Self>) -> ArrayRef
    where
        Self: 'a;
}

macro_rules! columns {
    ($($value:ty => $array:ident, $as_value:expr;)*) => {$(
        impl Column for $value {
            fn array<'a>(values: impl Iterator<Item = &'a Self>) -> ArrayRef {
                Arc::new(values.map($as_value).collect::<$array>())
            }
        }
    )*};
}

columns! {
    i64 => Int64Array, |value| Some(*value);
    Option<i64> => Int64Array, |value| *value;
    bool => BooleanArray, |value| Some(*value);
    Option<bool> => BooleanArray, |value| *value;
    String => StringArray, |value| Some(value.as_str());
    Option<String> => StringArray, |value| value.as_deref();
}
