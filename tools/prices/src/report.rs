use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use lustrum_prices::PriceFile;

use crate::{
    history::Version,
    list::{self, Entry},
};

/// What changed for each model from one version of the price list to the next.
pub struct Report {
    /// Each model's latest price.
    bundled: BTreeMap<String, Entry>,
    unlike_litellm: BTreeMap<String, String>,
    known: Option<BTreeMap<String, Entry>>,
    changes: BTreeMap<String, Vec<String>>,
    compared: usize,
    skipped: usize,
}

impl Report {
    pub fn new(file: &PriceFile) -> Self {
        let mut latest = BTreeMap::new();
        for price in &file.prices {
            let known = latest.entry(&price.model).or_insert(price);
            if price.starts_at > known.starts_at {
                *known = price;
            }
        }
        Self {
            bundled: latest
                .into_iter()
                .map(|(name, price)| (name.clone(), Entry::bundled(price)))
                .collect(),
            unlike_litellm: file.unlike_litellm.clone(),
            known: None,
            changes: BTreeMap::new(),
            compared: 0,
            skipped: 0,
        }
    }

    /// The first version that can be read is what the others are compared with.
    pub fn add(&mut self, version: &Version, text: &[u8]) {
        let Some(entries) = list::read(text) else {
            self.skipped += 1;
            return;
        };
        if let Some(known) = &self.known {
            self.compared += 1;
            let names: BTreeSet<_> = known.keys().chain(entries.keys()).collect();
            for name in names {
                let change = describe(known.get(name), entries.get(name));
                if let Some(change) = change {
                    let short_commit = version.commit.get(..12).unwrap_or(&version.commit);
                    self.changes
                        .entry(name.clone())
                        .or_default()
                        .push(format!("{} {short_commit} {change}", version.date));
                }
            }
        }
        self.known = Some(entries);
    }

    pub fn finish(self, latest: &str) -> String {
        let mut text = String::new();
        for (name, changes) in &self.changes {
            text.push_str(&format!("{}\n", printable(name)));
            for change in changes {
                text.push_str(&format!("  {change}\n"));
            }
            text.push('\n');
        }
        let differences = self.differences();
        if !differences.is_empty() {
            text.push_str(&format!(
                "Latest bundled prices that differ from LiteLLM's:\n{differences}\n"
            ));
        }
        if self.changes.is_empty() {
            text.push_str("Nothing new. ");
        }
        text.push_str(&format!(
            "Newer versions compared: {}. Latest commit: {latest}.",
            self.compared
        ));
        if self.skipped > 0 {
            text.push_str(&format!(" Versions that can't be read: {}.", self.skipped));
        }
        text.push('\n');
        text
    }

    fn differences(&self) -> String {
        let mut text = String::new();
        for (name, theirs) in self.known.iter().flatten() {
            let Some(ours) = self.bundled.get(name) else {
                text.push_str(&format!("  {}: not bundled\n", printable(name)));
                continue;
            };
            let rates: Vec<_> = differing(Some(ours), theirs)
                .map(|(rate, ours, theirs)| format!("{} {}, not {}", printable(rate), shown(ours), shown(theirs)))
                .collect();
            let reason = self.unlike_litellm.get(name);
            match (rates.is_empty(), reason) {
                (true, None) => continue,
                (true, Some(_)) => text.push_str(&format!("  {name}: the same, though it is meant to differ\n")),
                (false, None) => text.push_str(&format!("  {name}: {}\n", rates.join("; "))),
                (false, Some(reason)) => {
                    text.push_str(&format!("  {name}: {} (meant: {reason})\n", rates.join("; ")));
                }
            }
        }
        text
    }
}

fn differing<'a>(old: Option<&'a Entry>, new: &'a Entry) -> impl Iterator<Item = (&'a str, Option<f64>, Option<f64>)> {
    let names: BTreeSet<_> = old.iter().flat_map(|old| old.0.keys()).chain(new.0.keys()).collect();
    names.into_iter().filter_map(move |name| {
        let (old, new) = (old.and_then(|old| old.0.get(name)), new.0.get(name));
        (old != new).then_some((name.as_str(), old.copied(), new.copied()))
    })
}

fn shown(price: Option<f64>) -> String {
    price.map_or_else(|| "none".to_owned(), |price| price.to_string())
}

fn describe(old: Option<&Entry>, new: Option<&Entry>) -> Option<String> {
    let Some(new) = new else {
        return old.map(|_| "removed from LiteLLM's list".to_owned());
    };
    if old == Some(new) {
        return None;
    }
    let parts: Vec<_> = differing(old, new)
        .map(|(name, before, now)| match old {
            Some(_) => format!("{} {} -> {}", printable(name), shown(before), shown(now)),
            None => format!("{} {}", printable(name), shown(now)),
        })
        .collect();
    let mut change = String::from(if old.is_some() { "changed: " } else { "added: " });
    change.push_str(&parts.join(", "));
    let unusual = new.unusual();
    if !unusual.is_empty() {
        let _ = write!(change, " (unusual: {})", unusual.join(", "));
    }
    Some(change)
}

/// Text from the list with anything that could control a terminal escaped.
fn printable(text: &str) -> String {
    text.chars()
        .flat_map(|character| {
            let is_plain = character.is_ascii_graphic() || character == ' ';
            let plain = is_plain.then_some(character);
            let escaped = (!is_plain).then(|| character.escape_unicode());
            plain.into_iter().chain(escaped.into_iter().flatten())
        })
        .collect()
}
