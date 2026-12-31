//! The form for reporting a problem, which the browser opens.

use std::env::consts;

use sysinfo::System;
use url::form_urlencoded::Serializer;

const FORM: &str = "problem.yml";

/// The address of the form with these two of its fields filled in, and nothing else.
pub fn address(version: &str, system: &str) -> String {
    let fields = Serializer::new(String::new())
        .append_pair("template", FORM)
        .append_pair("version", version)
        .append_pair("system", system)
        .finish();
    format!("{}/issues/new?{fields}", env!("CARGO_PKG_REPOSITORY"))
}

/// Such as "Windows 11 Pro on x64".
pub fn this_system() -> String {
    let name = System::long_os_version().unwrap_or_else(|_| consts::OS.to_owned());
    let processor = match consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "ARM64",
        other => other,
    };
    format!("{name} on {processor}")
}

#[cfg(test)]
mod tests {
    use url::Url;

    use super::*;

    #[test]
    fn the_address_has_only_the_version_and_the_system() {
        let address = address("0.2.1-preview.9+b5bcc5f", "Linux (Ubuntu 26.04) & more on x64");

        assert_eq!(
            address,
            "https://github.com/DrBarnabus/lustrum/issues/new?template=problem.yml&version=0.2.1-preview.9%2Bb5bcc5f\
             &system=Linux+%28Ubuntu+26.04%29+%26+more+on+x64"
        );
        let address = Url::parse(&address).unwrap();
        let fields: Vec<_> = address.query_pairs().into_owned().collect();
        let expected = [
            ("template", "problem.yml"),
            ("version", "0.2.1-preview.9+b5bcc5f"),
            ("system", "Linux (Ubuntu 26.04) & more on x64"),
        ];
        assert_eq!(
            fields,
            expected.map(|(name, value)| (name.to_owned(), value.to_owned()))
        );
    }

    #[test]
    fn the_form_has_these_fields() {
        let form = include_str!("../../../.github/ISSUE_TEMPLATE/problem.yml");
        for field in ["version", "system"] {
            let input = format!("- type: input\n    id: {field}\n");
            assert!(form.replace("\r\n", "\n").contains(&input), "{field}");
        }
    }

    #[test]
    fn the_system_is_named_with_its_processor() {
        let system = this_system();
        let name = match consts::OS {
            "windows" => "Windows",
            "macos" => "macOS",
            _ => "Linux",
        };
        assert!(system.starts_with(name) && system.contains(" on "), "{system}");
    }
}
