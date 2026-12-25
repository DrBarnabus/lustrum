/// Whether the word has the signs of a key, a token or a hash: many digits, or capitals and digits mixed into it.
pub fn looks_like_secret(word: &str) -> bool {
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let changes = word.as_bytes().windows(2).filter(|pair| is_change(pair)).count();
    let has_long_capitals = word
        .split(|character: char| !character.is_ascii_uppercase())
        .any(|run| run.len() > 5);
    digits > 6 || changes > 3 || has_long_capitals
}

fn is_change(pair: &[u8]) -> bool {
    matches!(
        pair,
        [b'a'..=b'z' | b'A'..=b'Z', b'0'..=b'9'] | [b'0'..=b'9', b'a'..=b'z' | b'A'..=b'Z'] | [b'a'..=b'z', b'A'..=b'Z']
    )
}
