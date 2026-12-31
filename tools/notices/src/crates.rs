use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Display},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::{NoticesError, collected::Collected, collected::text, document::Document, output, read};

const PROGRAMS: [&str; 3] = ["lustrum-daemon", "lustrum-cli", "lustrum-app"];

/// The texts of these name nobody, so the general one says as much as one from the crate.
const WITHOUT_NAMES: [&str; 6] = [
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSL-1.0",
    "CC0-1.0",
    "CDLA-Permissive-2.0",
    "MPL-2.0",
];

const TESTS: [&str; 8] = [
    "benches",
    "ci",
    "examples",
    "fuzz",
    "test",
    "testdata",
    "testing-tools",
    "tests",
];

/// The crates that are linked into the programs, with the licences that `cargo-about` finds for them.
pub struct Linked {
    pub packages: BTreeMap<(String, String), Package>,
}

pub struct Package {
    pub name: String,
    pub version: String,
    pub folder: PathBuf,
    /// The licences that it is under, or could be
    pub expression: String,
    pub found: BTreeMap<String, Vec<Found>>,
}

pub struct Found {
    pub file: Option<PathBuf>,
    pub text: String,
}

#[derive(Deserialize)]
struct Answer {
    licenses: Vec<Licence>,
}

#[derive(Deserialize)]
struct Licence {
    id: String,
    text: String,
    source_path: Option<PathBuf>,
    used_by: Vec<User>,
}

#[derive(Deserialize)]
struct User {
    #[serde(rename = "crate")]
    package: Manifest,
}

#[derive(Deserialize)]
struct Manifest {
    name: String,
    version: String,
    license: Option<String>,
    manifest_path: PathBuf,
}

impl Linked {
    pub fn find(checkout: &Path, target: &str) -> Result<Self, NoticesError> {
        let settings = tempfile::NamedTempFile::new().map_err(NoticesError::Settings)?;
        fs::write(settings.path(), settings_from(&read(&checkout.join("deny.toml"))?)?)
            .map_err(NoticesError::Settings)?;
        // The whole workspace is far quicker than each program by itself. What isn't linked goes below.
        let answer = output(
            Command::new("cargo")
                .args([
                    "about",
                    "generate",
                    "--workspace",
                    "--all-features",
                    "--locked",
                    "--fail",
                ])
                .args(["--format", "json", "--target", target])
                .arg("--config")
                .arg(settings.path())
                .arg("--manifest-path")
                .arg(checkout.join("Cargo.toml")),
        )?;
        let answer = serde_json::from_str(&answer)?;

        let mut tree = Command::new("cargo");
        tree.args([
            "tree",
            "--locked",
            "--edges",
            "normal,no-proc-macro",
            "--prefix",
            "none",
        ])
        .args(["--format", "{p}", "--target", target])
        .arg("--manifest-path")
        .arg(checkout.join("Cargo.toml"));
        for program in PROGRAMS {
            tree.args(["--package", program]);
        }
        Self::from_answers(answer, &names_in(&output(&mut tree)?))
    }

    fn from_answers(answer: Answer, linked: &BTreeSet<(String, String)>) -> Result<Self, NoticesError> {
        let mut packages = BTreeMap::new();
        for licence in answer.licenses {
            for User { package } in licence.used_by {
                let key = (package.name, package.version);
                if !linked.contains(&key) {
                    continue;
                }
                let folder = package.manifest_path.parent().unwrap_or(Path::new("")).to_owned();
                let package = packages.entry(key).or_insert_with_key(|(name, version)| Package {
                    name: name.clone(),
                    version: version.clone(),
                    folder,
                    expression: package.license.unwrap_or_default(),
                    found: BTreeMap::new(),
                });
                let file = licence.source_path.clone();
                package.found.entry(licence.id.clone()).or_default().push(Found {
                    file,
                    text: licence.text.clone(),
                });
            }
        }
        let missing = linked.iter().filter(|key| !packages.contains_key(*key));
        let missing = missing.map(|(name, version)| format!("  {name} {version}: cargo-about doesn't know it"));
        let missing = missing.collect::<Vec<_>>();
        if missing.is_empty() {
            Ok(Self { packages })
        } else {
            Err(NoticesError::Unclear(missing.join("\n")))
        }
    }

    /// How many crates it has added.
    pub fn add_to(&self, document: &mut Document, collected: &Collected) -> Result<usize, NoticesError> {
        let mut unclear = Vec::new();
        for package in self.packages.values() {
            package.add_to(document, collected, &mut unclear)?;
        }
        if unclear.is_empty() {
            Ok(self.packages.len())
        } else {
            Err(NoticesError::Unclear(unclear.join("\n")))
        }
    }
}

impl Package {
    pub fn add_to(
        &self,
        document: &mut Document,
        collected: &Collected,
        unclear: &mut Vec<String>,
    ) -> Result<(), NoticesError> {
        let files = LicenceFiles::of(&self.folder);
        let mut used = BTreeSet::new();
        for (licence, texts) in &self.found {
            let mut known = false;
            for found in texts {
                let Some(file) = found
                    .file
                    .as_deref()
                    .and_then(|file| file.strip_prefix(&self.folder).ok())
                else {
                    continue;
                };
                let path = slashes(file);
                if path.contains('/') {
                    if !is_test(&path) {
                        self.look_at(&path, collected, unclear)?;
                    }
                } else {
                    document.add(licence, self.to_string(), &found.text);
                    used.insert(path);
                    known = true;
                }
            }
            if known {
                continue;
            }
            let own = files.for_licence(licence);
            if !own.is_empty() {
                for (name, says_which) in own {
                    let licence = if says_which { licence } else { &self.expression };
                    document.add(licence, self.to_string(), &read(&self.folder.join(&name))?);
                    used.insert(name);
                }
            } else if let Some(entry) = collected.for_crate(self) {
                document.add(&entry.licence, self.to_string(), &text(&entry.text)?);
            } else if WITHOUT_NAMES.contains(&licence.as_str())
                && let Some(general) = texts.iter().find(|found| found.file.is_none())
            {
                document.add(licence, self.to_string(), &general.text);
            } else {
                unclear.push(format!("  {self}: no text for {licence}"));
            }
        }

        for name in &files.at_top {
            let lower = name.to_lowercase();
            if lower.starts_with("notice") || lower.contains("third-party") {
                let licence = format!("{} (notice)", self.expression);
                document.add(&licence, self.to_string(), &read(&self.folder.join(name))?);
            } else if !used.contains(name) && !self.could_be_under(&lower) {
                self.look_at(name, collected, unclear)?;
            }
        }
        for path in &files.deeper {
            self.look_at(path, collected, unclear)?;
        }
        collected.add_parts(document, self)
    }

    /// Reports a file unless it is settled.
    fn look_at(&self, path: &str, collected: &Collected, unclear: &mut Vec<String>) -> Result<(), NoticesError> {
        let file = self.folder.join(path);
        let content = fs::read(&file).map_err(|source| NoticesError::File { file, source })?;
        let bytes = Sha256::digest(content);
        let sha256 = bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        if !collected.is_settled(self, path, &sha256) {
            unclear.push(format!("  {self}: {path}, with the SHA-256 {sha256}"));
        }
        Ok(())
    }

    /// Whether its name is one of these, alone or with its version.
    pub fn is_among(&self, names: &[String]) -> bool {
        let with_version = self.to_string();
        names.iter().any(|name| *name == self.name || *name == with_version)
    }

    /// Whether a file is named after one of the licences in the crate's expression.
    fn could_be_under(&self, file: &str) -> bool {
        let words = self.expression.split([' ', '/', '(', ')']);
        let licences = words.filter(|word| !matches!(*word, "" | "AND" | "OR" | "WITH"));
        licences.map(family).any(|family| file.contains(&family))
    }
}

impl Display for Package {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.name, self.version)
    }
}

/// The files of a crate that are named like licences or notices, but for those of its tests.
struct LicenceFiles {
    at_top: Vec<String>,
    deeper: Vec<String>,
}

impl LicenceFiles {
    fn of(folder: &Path) -> Self {
        let files = WalkDir::new(folder).sort_by_file_name().into_iter().flatten();
        let files = files.filter(|entry| entry.file_type().is_file());
        let paths = files.filter_map(|entry| entry.path().strip_prefix(folder).ok().map(slashes));
        let paths = paths.filter(|path| is_licence(path) && !is_test(path));
        let (deeper, at_top) = paths.partition(|path| path.contains('/'));
        Self { at_top, deeper }
    }

    /// Those whose name tells the licence, or else those with a name that fits all, and which of both they are.
    fn for_licence(&self, licence: &str) -> Vec<(String, bool)> {
        let family = family(licence);
        let named = |name: &&String| name.to_lowercase().contains(&family);
        let general = |name: &&String| matches!(stem(name).as_str(), "license" | "licence" | "copying");
        let of = |fits: &dyn Fn(&&String) -> bool, says_which| {
            let fitting = self.at_top.iter().filter(|name| fits(name));
            fitting.map(|name| (name.clone(), says_which)).collect::<Vec<_>>()
        };
        let own = of(&named, true);
        if own.is_empty() { of(&general, false) } else { own }
    }
}

fn is_licence(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let is_code = [".c", ".cpp", ".h", ".json", ".py", ".rs", ".svg", ".toml"];
    let starts = ["copying", "copyright", "notice", "ofl", "patents"];
    (name.contains("license") || name.contains("licence") || starts.iter().any(|start| name.starts_with(start)))
        && !is_code.iter().any(|end| name.ends_with(end))
}

fn is_test(path: &str) -> bool {
    path.split('/').any(|part| TESTS.contains(&part))
}

/// The part of a licence's name that names of files have, such as `apache` for Apache-2.0.
fn family(licence: &str) -> String {
    licence.split(['-', ' ']).next().unwrap_or(licence).to_lowercase()
}

fn stem(name: &str) -> String {
    name.split('.').next().unwrap_or(name).to_lowercase()
}

fn slashes(path: &Path) -> String {
    let parts = path.iter().map(|part| part.to_string_lossy());
    parts.collect::<Vec<_>>().join("/")
}

/// The names and versions in the answer of `cargo tree`, but for our own packages, which have a path.
pub fn names_in(tree: &str) -> BTreeSet<(String, String)> {
    let lines = tree.lines().filter_map(|line| {
        let mut parts = line.splitn(3, ' ');
        let (name, version) = (parts.next()?, parts.next()?.strip_prefix('v')?);
        let is_ours = parts.next().is_some_and(|rest| rest != "(*)" && !rest.contains("://"));
        (!is_ours).then(|| (name.to_owned(), version.to_owned()))
    });
    lines.collect()
}

/// `cargo-about` accepts what `cargo-deny` allows.
pub fn settings_from(deny: &str) -> Result<String, NoticesError> {
    #[derive(Deserialize)]
    struct Deny {
        licenses: Allowed,
    }
    #[derive(Deserialize)]
    struct Allowed {
        allow: Vec<String>,
        #[serde(default)]
        exceptions: Vec<Exception>,
    }
    #[derive(Deserialize)]
    struct Exception {
        #[serde(rename = "crate")]
        package: String,
        allow: Vec<String>,
    }

    let Deny { licenses } = toml::from_str(deny).map_err(|source| NoticesError::Toml {
        file: "deny.toml".to_owned(),
        source,
    })?;
    let mut settings = toml::Table::new();
    settings.insert("accepted".to_owned(), licenses.allow.into());
    settings.insert("ignore-build-dependencies".to_owned(), true.into());
    settings.insert("ignore-dev-dependencies".to_owned(), true.into());
    let private = toml::Table::from_iter([("ignore".to_owned(), true.into())]);
    settings.insert("private".to_owned(), private.into());
    for Exception { package, allow } in licenses.exceptions {
        let accepted = toml::Table::from_iter([("accepted".to_owned(), allow.into())]);
        settings.insert(package, accepted.into());
    }
    Ok(settings.to_string())
}
