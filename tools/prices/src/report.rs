use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use lustrum_prices::{
    PriceFile, UnlikeLitellm,
    litellm::{self, Entry},
};

use crate::history::Version;

type Entries = BTreeMap<String, Entry>;

/// What changed for each model from one version of the price list to the next.
pub struct Report {
    /// Each model's latest price.
    bundled: Entries,
    unlike_litellm: BTreeMap<String, UnlikeLitellm>,
    compared: Date,
    mistakes: BTreeSet<String>,
    known: Option<Entries>,
    changes: BTreeMap<String, Vec<String>>,
    newer: usize,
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
                .map(|(name, price)| (name.clone(), Entry::from(price)))
                .collect(),
            unlike_litellm: file.unlike_litellm.clone(),
            compared: Timestamp::from_millisecond(file.compared_at)
                .unwrap_or_default()
                .to_zoned_datetime(TimeZone::UTC)
                .date(),
            mistakes: BTreeSet::new(),
            known: None,
            changes: BTreeMap::new(),
            newer: 0,
            skipped: 0,
        }
    }

    /// The first version is the one that the bundled prices were compared with.
    pub fn add(&mut self, version: &Version, text: &[u8]) {
        let entries: Option<Entries> = litellm::read(text).map(|list| {
            list.into_iter()
                .map(|(name, entry)| (name, entry.unwrap_or_default()))
                .collect()
        });
        if self.known.is_none() && self.skipped == 0 {
            self.check_comparison(version, entries.as_ref());
        } else if version.date < self.compared {
            self.mistakes
                .insert("`compared` is after a version that is newer than `litellm_commit`".to_owned());
        }
        let Some(entries) = entries else {
            self.skipped += 1;
            return;
        };
        if let Some(known) = &self.known {
            self.newer += 1;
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

    fn check_comparison(&mut self, version: &Version, entries: Option<&Entries>) {
        if version.date > self.compared {
            self.mistakes
                .insert("`compared` is before the day of `litellm_commit`".to_owned());
        }
        for (name, theirs) in entries.into_iter().flatten() {
            let recorded = match self.unlike_litellm.get(name) {
                Some(unlike) => Some(Entry::from(&unlike.price)),
                None => self.bundled.get(name).cloned(),
            };
            let wrong = recorded.map(|recorded| differences(&recorded, theirs));
            if let Some(wrong) = wrong.filter(|wrong| !wrong.is_empty()) {
                self.mistakes.insert(format!(
                    "`unlike_litellm` doesn't say what LiteLLM listed for {name}: {wrong}"
                ));
            }
        }
    }

    pub fn finish(mut self, latest: &str, today: Date) -> String {
        if self.compared > today {
            self.mistakes.insert("`compared` is in the future".to_owned());
        }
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
        for mistake in &self.mistakes {
            text.push_str(&format!("Wrong in the bundled file: {mistake}.\n"));
        }
        if !self.mistakes.is_empty() {
            text.push('\n');
        }
        if self.changes.is_empty() {
            text.push_str("Nothing new. ");
        }
        text.push_str(&format!(
            "Newer versions compared: {}. Latest commit: {latest}, compared on {today}.",
            self.newer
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
            let rates = differences(ours, theirs);
            match (rates.is_empty(), self.unlike_litellm.get(name)) {
                (true, None) => {}
                (true, Some(_)) => text.push_str(&format!("  {name}: the same, though it is meant to differ\n")),
                (false, None) => text.push_str(&format!("  {name}: {rates}\n")),
                (false, Some(unlike)) => {
                    text.push_str(&format!("  {name}: {rates} (meant: {})\n", unlike.reason));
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

fn differences(ours: &Entry, theirs: &Entry) -> String {
    let rates: Vec<_> = differing(Some(ours), theirs)
        .map(|(rate, ours, theirs)| format!("{} {}, not {}", printable(rate), shown(ours), shown(theirs)))
        .collect();
    rates.join("; ")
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
