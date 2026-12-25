use std::{borrow::Cow, fmt, marker::PhantomData};

use lustrum_model::Timestamp;
use memchr::memchr;
use serde::{
    Deserialize, Deserializer,
    de::{Error, MapAccess, Visitor, value::MapAccessDeserializer},
};
use serde_json::value::RawValue;

/// The largest number that can be stored.
pub const MAX_COUNT: u64 = i64::MAX as u64;

#[derive(Deserialize)]
struct Text<'a>(#[serde(borrow)] Cow<'a, str>);

/// Refuses a list. Without it, serde takes the items of a list for the fields in order, whatever they are.
#[derive(Default)]
pub struct Object<T>(pub T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Fields<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, fields: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(fields)).map(Object)
            }
        }

        deserializer.deserialize_map(Fields(PhantomData))
    }
}

/// `None` if the value has another type.
pub fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let value = <&RawValue>::deserialize(deserializer)?;
    Ok(serde_json::from_str(value.get()).ok())
}

/// `None` if the value is empty or has another type.
pub fn text<'de: 'a, 'a, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Cow<'a, str>>, D::Error> {
    let value: Option<Text<'de>> = lenient(deserializer)?;
    Ok(value.map(|Text(text)| text).filter(|text| !text.is_empty()))
}

pub fn time<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Timestamp>, D::Error> {
    let time = text(deserializer)?.and_then(|text| text.parse::<jiff::Timestamp>().ok());
    Ok(time.map(jiff::Timestamp::as_millisecond))
}

pub fn count<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    Ok(optional_count(deserializer)?.unwrap_or_default())
}

pub fn optional_count<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    match Option::<u64>::deserialize(deserializer)? {
        Some(count) if count > MAX_COUNT => Err(D::Error::custom("too large")),
        count => Ok(count),
    }
}

/// The length in UTF-8 of a JSON string's text once unescaped, or `None` if the value isn't a string.
pub fn text_length(value: &RawValue) -> Option<u64> {
    let mut rest = value.get().strip_prefix('"')?.strip_suffix('"')?.as_bytes();
    let mut length = rest.len();
    while let Some((_, escaped)) = memchr(b'\\', rest).and_then(|at| rest.split_at_checked(at + 1)) {
        let (unescaped_length, after) = match escaped {
            [b'u', digits @ ..] => unescaped_unit_length(digits),
            [_, after @ ..] => (1, after),
            [] => break,
        };
        length = length + unescaped_length - 1 - (escaped.len() - after.len());
        rest = after;
    }
    u64::try_from(length).ok()
}

/// A surrogate without its other half counts as U+FFFD, which is what replaces it in UTF-8.
fn unescaped_unit_length(digits: &[u8]) -> (usize, &[u8]) {
    let Some((unit, after)) = code_unit(digits) else {
        return (0, &[]);
    };
    if (0xD800..0xDC00).contains(&unit)
        && let Some((0xDC00..0xE000, after)) = after.strip_prefix(b"\\u").and_then(code_unit)
    {
        return (4, after);
    }
    let character = char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER);
    (character.len_utf8(), after)
}

fn code_unit(digits: &[u8]) -> Option<(u32, &[u8])> {
    let (digits, after) = digits.split_first_chunk::<4>()?;
    let unit = u32::from_str_radix(str::from_utf8(digits).ok()?, 16).ok()?;
    Some((unit, after))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn length(json: &str) -> Option<u64> {
        text_length(serde_json::from_str(json).unwrap())
    }

    #[test]
    fn escapes_count_as_the_text_they_stand_for() {
        assert_eq!(length(r#""""#), Some(0));
        assert_eq!(length(r#""plain""#), Some(5));
        assert_eq!(length(r#""\"\\\/\b\f\n\r\t""#), Some(8));
        assert_eq!(length(r#""\\n\\""#), Some(3));
        assert_eq!(length(r#""\u0041\u00e9\u20AC""#), Some(1 + 2 + 3));
        assert_eq!(length(r#""é€😀""#), Some(2 + 3 + 4));
        assert_eq!(length(r#""\ud83d\ude00!""#), Some(4 + 1));
    }

    #[test]
    fn half_a_surrogate_pair_counts_as_the_character_that_replaces_it() {
        assert_eq!(length(r#""\ud83d""#), Some(3));
        assert_eq!(length(r#""\ude00a""#), Some(4));
        assert_eq!(length(r#""\ud83d\n""#), Some(4));
        assert_eq!(length(r#""\ud83d\ud83d\ude00""#), Some(3 + 4));
        assert_eq!(length(r#""\ud83d\u0041""#), Some(3 + 1));
    }

    #[test]
    fn only_strings_have_a_text_length() {
        for json in ["null", "12", "true", "[]", r#"{"a":"b"}"#] {
            assert_eq!(length(json), None, "{json}");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn the_length_is_that_of_the_text(text: String, is_escaped: bool) {
            let json = if is_escaped {
                let units = text.encode_utf16().map(|unit| format!("\\u{unit:04x}"));
                format!("\"{}\"", units.collect::<String>())
            } else {
                serde_json::to_string(&text).unwrap()
            };
            prop_assert_eq!(length(&json), Some(text.len() as u64));
        }
    }
}
