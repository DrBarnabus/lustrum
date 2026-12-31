use std::{collections::BTreeMap, path::Path};

use serde::Deserialize;

use crate::{
    CHECKOUT, NoticesError,
    crates::Package,
    document::{APACHE, Document, words},
    read,
};

/// What `cargo-about` can't know: texts that were collected by hand, and where the crates have more.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Collected {
    #[cfg_attr(not(test), expect(dead_code))]
    pub looked_through: LookedThrough,
    settled_folders: BTreeMap<String, Vec<String>>,
    settled: Vec<Settled>,
    /// What each crate has copied from others under Apache-2.0, which asks for nothing but its text
    under_apache: BTreeMap<String, Vec<String>>,
    own: Vec<Own>,
    pub duckdb: Vec<Library>,
    pub rust: Vec<Library>,
    pub crates: Vec<ForCrates>,
    shipped: Vec<Shipped>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(test), expect(dead_code))]
pub struct LookedThrough {
    pub duckdb: String,
    pub rust: String,
    pub crates: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settled {
    crates: Vec<String>,
    file: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Own {
    name: String,
    licence: String,
    file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    /// Its folder in DuckDB's `third_party`
    #[cfg_attr(not(test), expect(dead_code))]
    pub folder: Option<String>,
    pub name: String,
    licence: String,
    pub text: String,
    /// None if the text is our own
    #[cfg_attr(not(test), expect(dead_code))]
    pub source: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(test), expect(dead_code))]
    pub between: Marks,
}

/// Each part of a file that is wanted stands between two of these.
pub type Marks = Vec<(String, String)>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForCrates {
    /// Their names, with a version if this is only for that one
    pub crates: Vec<String>,
    /// What this is the licence of, if not of the crates themselves
    part: Option<String>,
    pub licence: String,
    /// Our own words, above the text
    note: Option<String>,
    pub text: String,
    /// None if the text is our own
    #[cfg_attr(not(test), expect(dead_code))]
    pub source: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(test), expect(dead_code))]
    pub between: Marks,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Shipped {
    /// Their names, with a version if only that one has the file
    crates: Vec<String>,
    name: String,
    licence: String,
    file: String,
    #[serde(default)]
    between: Marks,
    /// Our own words, above the text
    note: Option<String>,
}

impl Collected {
    pub fn read() -> Result<Self, NoticesError> {
        toml::from_str(include_str!("../notices.toml")).map_err(|source| NoticesError::Toml {
            file: "tools/notices/notices.toml".to_owned(),
            source,
        })
    }

    pub fn parts(&self) -> impl Iterator<Item = &str> {
        let own = self.own.iter().map(|own| own.name.as_str());
        own.chain(self.libraries().map(|library| library.name.as_str()))
    }

    pub fn libraries(&self) -> impl Iterator<Item = &Library> {
        self.duckdb.iter().chain(&self.rust)
    }

    #[cfg(test)]
    pub fn crates_named(&self) -> impl Iterator<Item = &str> {
        let shipped = self.shipped.iter().flat_map(|shipped| &shipped.crates);
        let crates = self.crates.iter().flat_map(|entry| &entry.crates);
        let settled = self.settled.iter().flat_map(|settled| &settled.crates);
        let keys = self.settled_folders.keys().chain(self.under_apache.keys());
        let all = shipped.chain(crates).chain(settled).chain(keys);
        all.map(String::as_str)
    }

    pub fn add_to(&self, document: &mut Document, checkout: &Path) -> Result<(), NoticesError> {
        for own in &self.own {
            document.add(&own.licence, own.name.clone(), &read(&checkout.join(&own.file))?);
        }
        for library in &self.duckdb {
            document.add(
                &library.licence,
                format!("{} in DuckDB", library.name),
                &text(&library.text)?,
            );
        }
        for library in &self.rust {
            document.add(&library.licence, library.name.clone(), &text(&library.text)?);
        }
        Ok(())
    }

    pub fn for_crate(&self, package: &Package) -> Option<&ForCrates> {
        self.crates
            .iter()
            .find(|entry| entry.part.is_none() && package.is_among(&entry.crates))
    }

    /// Adds the texts for parts of a crate that come from others.
    pub fn add_parts(&self, document: &mut Document, package: &Package) -> Result<(), NoticesError> {
        for entry in self.crates.iter().filter(|entry| package.is_among(&entry.crates)) {
            if let Some(part) = &entry.part {
                let text = below(entry.note.as_deref(), &text(&entry.text)?);
                document.add(&entry.licence, format!("{part}, in {package}"), &text);
            }
        }
        for part in self.under_apache.get(&package.name).into_iter().flatten() {
            document.add("Apache-2.0", format!("{part}, in {package}"), APACHE);
        }
        for shipped in self.shipped.iter().filter(|shipped| package.is_among(&shipped.crates)) {
            let file = package.folder.join(&shipped.file);
            let text = cut(&read(&file)?, &shipped.between).ok_or(NoticesError::Part(file))?;
            let text = below(shipped.note.as_deref(), &text);
            document.add(&shipped.licence, format!("{}, in {package}", shipped.name), &text);
        }
        Ok(())
    }

    /// Whether somebody has looked at a file with this content.
    pub fn is_settled(&self, package: &Package, path: &str, sha256: &str) -> bool {
        let mut folders = self.settled_folders.get(&package.name).into_iter().flatten();
        let mut shipped = self.shipped.iter();
        folders.any(|folder| path.starts_with(folder.as_str()))
            || shipped.any(|shipped| shipped.file == path && package.is_among(&shipped.crates))
            || self
                .settled
                .iter()
                .any(|settled| settled.file == path && settled.sha256 == sha256 && package.is_among(&settled.crates))
    }
}

fn below(note: Option<&str>, text: &str) -> String {
    note.map_or_else(|| text.to_owned(), |note| format!("{note}\n\n{text}"))
}

pub fn text(name: &str) -> Result<String, NoticesError> {
    read(&Path::new(CHECKOUT).join("tools/notices/texts").join(name))
}

/// The parts of a text between its marks, without the signs of the comment that they are in, or all of it.
pub fn cut(whole: &str, between: &Marks) -> Option<String> {
    let whole = whole.replace("\r\n", "\n");
    if between.is_empty() {
        return Some(whole);
    }
    let mut rest = whole.as_str();
    let mut parts = Vec::new();
    for (start, end) in between {
        let (part, after) = rest.split_once(start.as_str())?.1.split_once(end.as_str())?;
        let lines = part.lines().map(str::trim).collect::<Vec<_>>();
        let bare = |line: &str| {
            let signs = ["**", "* ", "*", "//", "#"];
            let bare = signs.iter().find_map(|sign| line.strip_prefix(sign))?;
            Some(bare.strip_prefix(' ').unwrap_or(bare).to_owned())
        };
        let signed = lines.iter().filter(|line| bare(line).is_some()).count();
        // A few signs are those of a list.
        let is_comment = 2 * signed > lines.iter().filter(|line| !line.is_empty()).count();
        let lines = lines.iter().map(|line| {
            let bare = if is_comment { bare(line) } else { None };
            bare.unwrap_or_else(|| (*line).to_owned())
        });
        let text = lines.collect::<Vec<_>>().join("\n");
        let text = text.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
        if words(&text).is_empty() {
            return None;
        }
        parts.push(text);
        rest = after;
    }
    Some(parts.join("\n\n"))
}
