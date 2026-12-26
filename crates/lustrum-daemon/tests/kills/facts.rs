//! What a database says about the made-up sessions, and what it may say differently after a history of its own.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use crate::{
    database::facts,
    sessions::{MARK_LENGTH, MARK_START},
};

const FORMER: &str = "expired: Integer(1)";

/// One row in each, without the number of its reading, which counts how often a file was replaced while something was
/// looking.
#[derive(Debug, Clone)]
pub struct Facts(BTreeSet<String>);

impl Facts {
    pub fn in_database(database: &Path) -> Self {
        let without_reading = |fact: String| without(&fact, "reading: Integer(", ")");
        Self(facts(database).into_iter().map(without_reading).collect())
    }

    fn of_table(&self, table: &str) -> impl Iterator<Item = &String> {
        let start = format!("{table} ");
        self.0.iter().filter(move |fact| fact.starts_with(&start))
    }

    pub fn count_in(&self, table: &str) -> usize {
        self.of_table(table).count()
    }

    /// Transcripts that nobody looks for any more, as the rows that came from them name them.
    fn former_items(&self) -> BTreeSet<String> {
        let former = self.of_table("source_item").filter(|item| item.contains(FORMER));
        former.map(|item| reference_to(item)).collect()
    }

    /// The marks of sessions that have a transcript which is still looked for.
    fn present_sessions(&self) -> BTreeSet<&str> {
        let present = self.of_table("source_item").filter(|item| !item.contains(FORMER));
        present.filter_map(|item| marks_in(item).next()).collect()
    }

    /// Everything about those sessions, each given by its marks, of which no transcript is looked for any more. From then
    /// on, nothing can change but what it cost.
    pub fn left_behind<'a>(&self, sessions: impl Iterator<Item = &'a Vec<String>>) -> BTreeSet<String> {
        let present = self.present_sessions();
        let gone = sessions.filter(|marks| !present.contains(marks[0].as_str()));
        let gone: BTreeSet<_> = gone.flatten().map(String::as_str).collect();
        let of_gone = self
            .0
            .iter()
            .filter(|fact| marks_in(fact).any(|mark| gone.contains(mark)));
        of_gone.map(|fact| without_cost(fact)).collect()
    }

    pub fn have_all_of(&self, left_behind: &BTreeSet<String>) -> Result<(), String> {
        let present: BTreeSet<_> = self.0.iter().map(|fact| without_cost(fact)).collect();
        let lost: Vec<_> = left_behind.difference(&present).collect();
        if lost.is_empty() {
            return Ok(());
        }
        Err(format!("{} facts are gone, such as {:?}", lost.len(), first(&lost)))
    }

    /// Compares it with what collecting once from the same sources gives. There can only be more about marks that have
    /// gone, because they were deleted or are in a folder that isn't collected from any more, and about transcripts that
    /// a source had which has another name or folder now.
    pub fn compare(&self, once: &Self, has_gone: impl Fn(&str) -> bool) -> Result<(), String> {
        let former = self.former_items();
        let parts = self.of_table("session_part");
        let of_former = parts.filter(|part| items_in(part).any(|item| former.contains(item)));
        let with_former_items: BTreeSet<_> = of_former.filter_map(|part| marks_in(part).next()).collect();
        let is_combined = |fact: &str| {
            fact.starts_with("session ")
                && marks_in(fact)
                    .next()
                    .is_some_and(|mark| with_former_items.contains(mark))
        };
        let is_explained = |fact: &str| {
            marks_in(fact).any(&has_gone)
                || items_in(fact).any(|item| former.contains(item))
                || fact.starts_with("source_item ") && fact.contains(FORMER)
                || fact.starts_with("source ") && !once.of_table("source").any(|other| name_in(other) == name_in(fact))
        };
        let content = |fact: &str| {
            if is_combined(fact) {
                marks_in(fact).next().unwrap().to_owned()
            } else {
                without_owner(fact)
            }
        };
        let by_content = |facts: &Self| -> BTreeMap<String, String> {
            facts.0.iter().map(|fact| (content(fact), fact.clone())).collect()
        };
        let (found, expected) = (by_content(self), by_content(once));
        let is_found = |content: &str, once: &str| {
            let found = found.get(content);
            found.is_some_and(|found| !is_combined(once) || is_combination_with(once, found, &has_gone))
        };
        let missing = expected.iter().filter(|(content, fact)| !is_found(content, fact));
        let missing: Vec<_> = missing.map(|(_, fact)| fact).collect();
        let unexpected = found.iter().filter(|(content, _)| !expected.contains_key(*content));
        let unexpected: Vec<_> = unexpected
            .map(|(_, fact)| fact)
            .filter(|fact| !is_explained(fact))
            .collect();
        if missing.is_empty() && unexpected.is_empty() {
            return Ok(());
        }
        Err(format!(
            "{} facts are missing, such as {:#?}. {} are unexpected, such as {:#?}.",
            missing.len(),
            first(&missing),
            unexpected.len(),
            first(&unexpected)
        ))
    }
}

fn first<'a>(facts: &'a [&String]) -> Vec<&'a &'a String> {
    facts.iter().take(3).collect()
}

fn without(fact: &str, start: &str, end: &str) -> String {
    match fact.split_once(start) {
        Some((before, after)) => format!("{before}{}", after.split_once(end).unwrap().1),
        None => fact.to_owned(),
    }
}

fn without_cost(fact: &str) -> String {
    if fact.starts_with("model_call ") {
        without(fact, "cost_nanodollars: ", "withdrawn: ")
    } else {
        fact.to_owned()
    }
}

/// Whether a session, as collecting once finds it, can have become the other one because of a former transcript. The
/// title can only come from that if the transcript had later events, had other content, or is the only one with a title.
fn is_combination_with(once: &str, combined: &str, has_gone: impl Fn(&str) -> bool) -> bool {
    let rest = |session: &str| {
        let without_times = without(session, "first_event_at: ", ", ");
        let (without_times, _) = without_times.split_once("last_event_at: ").unwrap();
        without(without_times, "title: ", ", client_version")
    };
    let time = |session: &str, column: &str| -> i64 {
        let (_, time) = session.split_once(&format!("{column}: Integer(")).unwrap();
        time.split_once(')').unwrap().0.parse().unwrap()
    };
    let title = |session: &str| {
        let (_, title) = session.split_once("title: ").unwrap();
        title.split_once(", client_version").unwrap().0.to_owned()
    };
    let [last_once, last] = [once, combined].map(|session| time(session, "last_event_at"));
    let [title_once, title] = [once, combined].map(title);
    let is_title_of_former = last > last_once || title_once == "Null" || marks_in(&title).any(has_gone);
    rest(once) == rest(combined)
        && time(combined, "first_event_at") <= time(once, "first_event_at")
        && last >= last_once
        && (title == title_once || is_title_of_former)
}

/// Two sources can have had the same transcript one after the other. Which of them a message or call belongs to depends
/// on their names.
fn without_owner(fact: &str) -> String {
    if fact.starts_with("message ") || fact.starts_with("tool_call ") {
        without(fact, "source(Text(", "))")
    } else {
        fact.to_owned()
    }
}

/// The parts of IDs that tell sessions and transcripts apart.
fn marks_in(fact: &str) -> impl Iterator<Item = &str> {
    let starts = fact.match_indices(MARK_START).map(|(start, _)| start);
    let marks = starts.filter_map(|start| fact.get(start..start + MARK_LENGTH));
    marks.filter(|mark| mark.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// The transcripts that a row refers to.
fn items_in(fact: &str) -> impl Iterator<Item = &str> {
    fact.match_indices("source_item(").filter_map(|(start, _)| {
        let item = &fact[start..];
        let name = item.find("Text(\"projects/")?;
        let end = item[name..].find("\"))")?;
        Some(&item[..name + end + 3])
    })
}

/// How other rows refer to this row of the table `source_item`.
fn reference_to(item: &str) -> String {
    let (_, rest) = item.split_once("source_id: ").unwrap();
    let (source, rest) = rest.split_once(", name: ").unwrap();
    let (name, _) = rest.split_once("\")").unwrap();
    format!("source_item({source}, {name}\"))")
}

fn name_in(source: &str) -> Option<&str> {
    source
        .split_once("name: Text(\"")?
        .1
        .split_once('"')
        .map(|(name, _)| name)
}
