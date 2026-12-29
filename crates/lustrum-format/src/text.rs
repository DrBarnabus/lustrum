//! How Lustrum writes text that it didn't write itself.

use std::borrow::Cow;

pub fn is_hidden(character: char) -> bool {
    character.is_control() || is_unseen(character)
}

/// On one line, and without anything that is left out of printed text.
pub fn one_line(text: &str) -> Cow<'_, str> {
    if !text.chars().any(is_hidden) {
        return text.into();
    }
    let clean = text.chars().filter_map(|character| match character {
        '\u{2028}' | '\u{2029}' => Some(' '),
        _ if character.is_control() => Some(' '),
        _ if is_unseen(character) => None,
        _ => Some(character),
    });
    clean.collect::<String>().into()
}

/// Line separators, and formatting that changes the direction of text or has no width. The two joiners aren't counted,
/// because words of some scripts and many emoji need them.
fn is_unseen(character: char) -> bool {
    matches!(
        character,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_changes_direction_or_has_no_width_is_removed() {
        assert_eq!(one_line("a\u{202e}b\u{2066}c\u{200b}d\u{feff}e\u{e0041}f"), "abcdef");
        assert_eq!(one_line("\u{1f3f4}\u{e0067}\u{e0062}\u{e007f}"), "\u{1f3f4}");
    }

    #[test]
    fn what_ends_a_line_or_controls_the_terminal_becomes_a_space() {
        assert_eq!(one_line("a\nb\u{1b}c\u{2028}d\u{2029}e"), "a b c d e");
    }

    #[test]
    fn text_of_any_script_and_emoji_stay_as_they_are() {
        for text in [
            "Stra\u{df}e, \u{5e9}\u{5dc}\u{5d5}\u{5dd}, \u{645}\u{6cc}\u{200c}\u{62e}",
            "e\u{301} \u{4f60}\u{597d}",
            "\u{1f469}\u{200d}\u{1f4bb} \u{2764}\u{fe0f}",
        ] {
            assert_eq!(one_line(text), text);
        }
    }
}
