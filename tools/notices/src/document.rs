use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

const WIDTH: usize = 100;

pub const APACHE: &str = include_str!("../texts/crates/apache-2.0.txt");

/// Texts with everything that each of them covers. A text that comes twice is there once.
#[derive(Default)]
pub struct Document {
    notices: BTreeMap<(String, String), Notice>,
}

struct Notice {
    covers: BTreeSet<String>,
    text: String,
}

impl Document {
    pub fn add(&mut self, licence: &str, covers: String, text: &str) {
        let text = if is_only_apache(text) { APACHE } else { text };
        self.notices
            .entry((licence.to_owned(), words(text)))
            .or_insert_with(|| Notice {
                covers: BTreeSet::new(),
                text: tidy(text),
            })
            .covers
            .insert(covers);
    }

    pub fn len(&self) -> usize {
        self.notices.len()
    }

    pub fn write(&self, target: &str) -> String {
        let mut by_licence = BTreeMap::<_, Vec<_>>::new();
        for ((licence, _), notice) in &self.notices {
            by_licence.entry(licence).or_default().push(notice);
        }

        let mut out = format!(
            "THIRD-PARTY NOTICES\n\n\
             The programs lustrumd, lustrum and lustrum-app for {target} contain software, fonts and data\n\
             of others. These are their licences. Lustrum's own are in LICENSE-APACHE and LICENSE-MIT.\n\
             The source code of each crate, such as serde 1.0.0, is at https://crates.io/crates/serde/1.0.0.\n\n\
             Each text stands below its licence and the names of everything that it covers:\n\n"
        );
        for (licence, notices) in &by_licence {
            let covered = notices
                .iter()
                .flat_map(|notice| &notice.covers)
                .collect::<BTreeSet<_>>();
            let _ = writeln!(out, "{:>5}  {licence}", covered.len());
        }
        for (licence, mut notices) in by_licence {
            notices.sort_by(|a, b| {
                b.covers
                    .len()
                    .cmp(&a.covers.len())
                    .then_with(|| a.covers.cmp(&b.covers))
            });
            for notice in notices {
                let _ = write!(
                    out,
                    "\n{}\n{licence}\n\n{}\n{}\n\n{}\n",
                    "=".repeat(WIDTH),
                    wrapped(&notice.covers),
                    "-".repeat(WIDTH),
                    notice.text
                );
            }
        }
        out
    }
}

/// Only what a text says, without its line breaks and the marks of a comment.
pub fn words(text: &str) -> String {
    let lines = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t', '*', '/', '#', '-', '=', '>']));
    let words = lines.flat_map(str::split_whitespace).collect::<Vec<_>>();
    words.join(" ")
}

/// Whether it is the Apache licence without anything of its own, such as a name.
fn is_only_apache(text: &str) -> bool {
    let letters = |text: &str| {
        let words = text.split(|letter: char| !letter.is_alphanumeric());
        let words = words.filter(|word| word.len() > 1).collect::<Vec<_>>();
        words.join(" ").to_lowercase()
    };
    let text = letters(text);
    text.contains("grant of copyright license") && letters(APACHE).contains(&text)
}

fn tidy(text: &str) -> String {
    let lines = text.lines().map(str::trim_end).collect::<Vec<_>>();
    lines.join("\n").trim_matches('\n').to_owned()
}

fn wrapped(covers: &BTreeSet<String>) -> String {
    let mut out = String::new();
    let mut width = 0;
    let mut names = covers.iter().peekable();
    while let Some(name) = names.next() {
        let comma = if names.peek().is_some() { "," } else { "" };
        let length = name.chars().count() + comma.len();
        if width > 0 && width + 1 + length > WIDTH {
            out.push('\n');
            width = 0;
        } else if width > 0 {
            out.push(' ');
            width += 1;
        }
        out.push_str(name);
        out.push_str(comma);
        width += length;
    }
    out
}
