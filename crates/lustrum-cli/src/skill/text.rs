//! What the skill says, and how Lustrum knows a copy of it again.

use std::path::Path;

use sha2::{Digest, Sha256};

use crate::{agents, paths};

const TEMPLATE: &str = include_str!("SKILL.md");

/// How many bytes of the hash the last line shows.
const CHECKSUM_LENGTH: usize = 8;

/// Some editors add one.
const BYTE_ORDER_MARK: &[u8] = b"\xef\xbb\xbf";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    Ordinary,
    /// For agents inside WSL, while Lustrum runs on Windows.
    InsideWsl,
}

impl Edition {
    /// Only the path is looked at, so links and mapped drives have to be followed before.
    pub fn for_source(path: &Path) -> Self {
        if paths::is_in_wsl(&path.to_string_lossy()) {
            Self::InsideWsl
        } else {
            Self::Ordinary
        }
    }

    /// The whole file, which ends with a new line.
    pub fn text(self) -> String {
        let (program, session, if_it_fails) = match self {
            Self::Ordinary => (
                "lustrum",
                "lustrum session".to_owned(),
                "If `lustrum` isn't found, run it as `~/.local/bin/lustrum`.",
            ),
            Self::InsideWsl => (
                "lustrum.exe",
                format!(r#"lustrum.exe session "${}""#, agents::session_variable_of_sources()),
                "If `lustrum.exe` isn't found, the user has to add `~/.local/bin` of Windows to the Windows `PATH`. If a \
                 sandbox blocks it, the user has to exclude `lustrum.exe` from the sandbox.",
            ),
        };
        let body = TEMPLATE
            .replace("{lustrum}", program)
            .replace("{session}", &session)
            .replace("{if_it_fails}", if_it_fails);
        let last_line = last_line_for(body.as_bytes());
        body + &last_line
    }
}

/// Every version has to write and accept this same line, or it takes the skill of another one for somebody else's.
pub(super) fn last_line_for(body: &[u8]) -> String {
    let hash = Sha256::digest(body);
    let checksum: String = hash
        .iter()
        .take(CHECKSUM_LENGTH)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("<!-- Lustrum's, unless edited: {checksum} -->\n")
}

/// Whether some version of Lustrum wrote this and nobody has edited it since. It has to be [`normalised`].
pub fn is_own(content: &[u8]) -> bool {
    let Some(lines) = content.strip_suffix(b"\n") else {
        return false;
    };
    let start_of_last = lines.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
    let (body, last_line) = content.split_at(start_of_last);
    last_line == last_line_for(body).as_bytes()
}

/// Without what Git or an editor may change by itself: the ends of the lines, and a byte order mark.
pub fn normalised(content: &[u8]) -> Vec<u8> {
    let content = content.strip_prefix(BYTE_ORDER_MARK).unwrap_or(content);
    let mut normalised = Vec::with_capacity(content.len());
    let mut bytes = content.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\r' || bytes.peek() != Some(&b'\n') {
            normalised.push(byte);
        }
    }
    normalised
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*, sample::Index};

    use super::*;

    const EDITIONS: [Edition; 2] = [Edition::Ordinary, Edition::InsideWsl];

    fn is_own_as_found(content: &[u8]) -> bool {
        is_own(&normalised(content))
    }

    #[test]
    fn a_source_inside_wsl_has_an_edition_of_its_own() {
        for (path, edition) in [
            (r"\\wsl.localhost\Ubuntu\home\me\.claude", Edition::InsideWsl),
            (r"\\WSL$\Debian-12\srv\.claude", Edition::InsideWsl),
            (r"\\?\UNC\wsl.localhost\Ubuntu\home\me\.claude", Edition::InsideWsl),
            (r"\\shed\home\me\.claude", Edition::Ordinary),
            (r"C:\Users\me\.claude", Edition::Ordinary),
            (r"C:\wsl.localhost\Ubuntu\.claude", Edition::Ordinary),
            ("/home/me/.claude", Edition::Ordinary),
            ("/mnt/c/Users/me/.claude", Edition::Ordinary),
        ] {
            assert_eq!(Edition::for_source(Path::new(path)), edition, "{path}");
        }
    }

    #[test]
    fn every_edition_is_complete_and_grants_nothing() {
        for edition in EDITIONS {
            let text = edition.text();

            let mut parts = text.splitn(3, "---\n");
            assert_eq!(parts.next(), Some(""));
            let (keys, values): (Vec<_>, Vec<_>) = parts
                .next()
                .unwrap()
                .lines()
                .map(|line| line.split_once(": ").unwrap())
                .unzip();
            assert_eq!(keys, ["name", "description"], "{text}");
            // YAML would take these for more than text.
            assert!(
                values
                    .iter()
                    .all(|value| !value.contains(": ") && !value.contains(" #")),
                "{text}"
            );
            assert!(!text.contains(['{', '}']), "{text}");
            assert!(text.contains("Never use it unprompted"), "{text}");
        }
    }

    #[test]
    fn inside_wsl_only_the_windows_program_is_named_and_is_given_the_session() {
        let text = Edition::InsideWsl.text();

        assert!(
            text.contains(r#"`lustrum.exe session "$CLAUDE_CODE_SESSION_ID"`"#),
            "{text}"
        );
        assert!(text.contains("`lustrum.exe guide`"), "{text}");
        assert!(!text.contains("`lustrum "), "{text}");
        assert!(!Edition::Ordinary.text().contains(".exe"));
    }

    #[test]
    fn a_skill_of_any_version_is_known_by_its_last_line() {
        let of_another_version =
            "---\nname: lustrum\n---\n\nMade up.\n<!-- Lustrum's, unless edited: 71fe4e0ec58b22db -->\n";

        assert!(is_own(of_another_version.as_bytes()));
        for edition in EDITIONS {
            assert!(is_own(edition.text().as_bytes()));
        }
    }

    #[test]
    fn other_line_endings_and_a_byte_order_mark_are_no_edit() {
        for edition in EDITIONS {
            let text = edition.text();
            for changed in [
                text.replace('\n', "\r\n"),
                format!("\u{feff}{text}"),
                format!("\u{feff}{}", text.replace('\n', "\r\n")),
                text.replacen('\n', "\r\n", 3),
            ] {
                assert!(is_own_as_found(changed.as_bytes()), "{changed:?}");
                assert_eq!(normalised(changed.as_bytes()), text.as_bytes());
            }
        }
    }

    #[test]
    fn what_has_another_or_no_last_line_is_not_own() {
        let text = Edition::Ordinary.text();
        let body = text.split_inclusive('\n').rev().skip(1).collect::<Vec<_>>();
        let body: String = body.into_iter().rev().collect();
        for theirs in [
            String::new(),
            "\n".to_owned(),
            "# My own skill\n".to_owned(),
            body.clone(),
            text.trim_end().to_owned(),
            format!("{text}\n"),
            format!("{text}{text}"),
            format!("{text}More of my own.\n"),
            format!("\u{feff}\u{feff}{text}"),
            text.replace('\n', "\r\r\n"),
            text.replace('\n', "\r"),
            text.to_uppercase(),
        ] {
            assert!(!is_own_as_found(theirs.as_bytes()), "{theirs:?}");
        }
    }

    proptest! {
        #[test]
        fn whatever_a_version_writes_is_own(body in "([^\r\u{feff}]*\n)?") {
            let written = body.clone() + &last_line_for(body.as_bytes());

            prop_assert!(is_own_as_found(written.as_bytes()));
            prop_assert!(is_own_as_found(written.replace('\n', "\r\n").as_bytes()));
        }

        #[test]
        fn any_other_change_makes_it_somebody_elses(
            start in any::<Index>(),
            removed in 0_usize..4,
            added in vec(any::<u8>(), 0..4),
            in_wsl in any::<bool>(),
        ) {
            let text = if in_wsl { Edition::InsideWsl } else { Edition::Ordinary }.text().into_bytes();
            let start = start.index(text.len() + 1);
            let end = text.len().min(start + removed);
            let mut changed = text.clone();
            changed.splice(start..end, added);
            // The only changes that are no edit.
            prop_assume!(normalised(&changed) != text);

            prop_assert!(!is_own_as_found(&changed));
        }

        #[test]
        fn anything_else_is_somebody_elses(content in vec(any::<u8>(), 0..400)) {
            prop_assert!(!is_own_as_found(&content));
        }
    }
}
