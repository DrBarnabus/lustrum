//! A `config.toml` that is edited while `lustrumd` runs.

use std::{fs, path::PathBuf};

use crate::{
    random::Random,
    support::{Claude, Home, eventually},
};

const NAMES: [&str; 5] = ["acorn", "birch", "cedar", "dogwood", "elder"];
/// In dollars per million tokens. Without a price, every call is left unpriced.
const INPUT_PRICES: [Option<u64>; 4] = [Some(5), Some(6), Some(7), None];
/// What a call costs apart from its input, in nano-dollars, and how many input tokens it has.
const OTHER_COST: u64 = 20_787_500;
const INPUT_TOKENS: u64 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Edit {
    SourceAdded,
    SourceRemoved,
    SourceRenamed,
    SourceMoved,
    PriceChanged,
}

impl Edit {
    pub const ALL: [Self; 5] = [
        Self::SourceAdded,
        Self::SourceRemoved,
        Self::SourceRenamed,
        Self::SourceMoved,
        Self::PriceChanged,
    ];

    const OF_SOURCES: [Self; 4] = [
        Self::SourceAdded,
        Self::SourceRemoved,
        Self::SourceRenamed,
        Self::SourceMoved,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::SourceAdded => "source added",
            Self::SourceRemoved => "source removed",
            Self::SourceRenamed => "source renamed",
            Self::SourceMoved => "source pointed at another folder",
            Self::PriceChanged => "price changed",
        }
    }
}

struct Source {
    name: &'static str,
    /// Its number among the folders.
    folder: usize,
}

pub struct Settings {
    folders: Vec<Claude>,
    sources: Vec<Source>,
    input_price: Option<u64>,
    /// Edits to the sources that are still to come before any is made again.
    upcoming: Vec<Edit>,
}

impl Settings {
    /// Of these folders, the last one isn't collected from at first.
    pub fn new(folders: Vec<Claude>) -> Self {
        let sources = NAMES.into_iter().zip(1..folders.len());
        Self {
            sources: sources
                .map(|(name, number)| Source {
                    name,
                    folder: number - 1,
                })
                .collect(),
            folders,
            input_price: INPUT_PRICES[0],
            upcoming: Vec::new(),
        }
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.sources.iter().map(|source| source.name).collect()
    }

    /// The numbers of the folders that are collected from.
    pub fn followed(&self) -> impl Iterator<Item = usize> {
        self.sources.iter().map(|source| source.folder)
    }

    /// The name of the source that a folder is collected as.
    pub fn source_of(&self, folder: usize) -> Option<&'static str> {
        let source = self.sources.iter().find(|source| source.folder == folder);
        source.map(|source| source.name)
    }

    /// In nano-dollars.
    pub fn cost_of_a_call(&self) -> Option<u64> {
        self.input_price.map(|price| OTHER_COST + INPUT_TOKENS * price * 1_000)
    }

    fn text(&self) -> String {
        let entry = |source: &Source| self.folders[source.folder].as_source(source.name);
        let sources: String = self.sources.iter().map(entry).collect();
        let price = self.input_price.map(|input| {
            format!(
                "[prices.models.claude-alder-9]\ninput = {input}\noutput = 25\ncache_read = 0.5\n\
                 cache_write_5m = 6.25\ncache_write_1h = 10\nweb_search = 0.01\n"
            )
        });
        sources + &price.unwrap_or_default()
    }

    pub fn save(&self, home: &Home) {
        replace(home, &self.text());
    }

    /// Saves something that can't be understood, as if it were still being typed.
    pub fn save_unfinished(&self, home: &Home) {
        replace(home, &(self.text() + "[[source"));
    }

    /// Changes something about the sources, but doesn't save it.
    pub fn make_next(&mut self, random: &mut Random) -> Edit {
        if self.upcoming.is_empty() {
            self.upcoming = random.shuffled(Edit::OF_SOURCES);
        }
        let unused = self.unused_folders();
        let is_possible = |edit: &Edit| match edit {
            Edit::SourceAdded | Edit::SourceMoved => !unused.is_empty(),
            Edit::SourceRemoved => self.sources.len() > 1,
            Edit::SourceRenamed | Edit::PriceChanged => true,
        };
        let next = self.upcoming.iter().position(is_possible).unwrap();
        let edit = self.upcoming.remove(next);
        self.make(edit, random);
        edit
    }

    /// The one that takes longest to be taken up, because everything is priced again.
    pub fn change_price(&mut self, random: &mut Random) -> Edit {
        self.make(Edit::PriceChanged, random);
        Edit::PriceChanged
    }

    fn make(&mut self, edit: Edit, random: &mut Random) {
        let unused = self.unused_folders();
        let new_names: Vec<_> = NAMES.into_iter().filter(|name| !self.names().contains(name)).collect();
        let new_name = random.one_of(&new_names);
        let which = random.below(self.sources.len() as u64) as usize;
        match edit {
            Edit::SourceAdded => self.sources.push(Source {
                name: new_name,
                folder: random.one_of(&unused),
            }),
            Edit::SourceRemoved => drop(self.sources.remove(which)),
            Edit::SourceRenamed => self.sources[which].name = new_name,
            Edit::SourceMoved => self.sources[which].folder = random.one_of(&unused),
            Edit::PriceChanged => {
                let others: Vec<_> = INPUT_PRICES
                    .into_iter()
                    .filter(|price| *price != self.input_price)
                    .collect();
                self.input_price = random.one_of(&others);
            }
        }
    }

    fn unused_folders(&self) -> Vec<usize> {
        let folders = 0..self.folders.len();
        folders
            .filter(|folder| !self.followed().any(|followed| followed == *folder))
            .collect()
    }
}

/// A start in between never finds an empty file, which would mean the user's own folder.
fn replace(home: &Home, text: &str) {
    let file: PathBuf = home.path().join("config.toml");
    let new = file.with_added_extension("new");
    fs::write(&new, text).unwrap();
    // On Windows, that can fail for as long as somebody reads the old one.
    eventually("the configuration is replaced", || fs::rename(&new, &file).is_ok());
}
