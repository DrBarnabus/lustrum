use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

use flate2::read::GzDecoder;

use crate::{
    CHECKOUT, NoticesError,
    collected::{Collected, Marks, cut, text},
    crates::{Found, Package, names_in, settings_from},
    document::{APACHE, Document, words},
    output, read, write,
};

const MIT: &str = "Permission is hereby granted, free of charge, to any person";

fn collected() -> Collected {
    Collected::read().unwrap()
}

fn toml_of(file: &str) -> toml::Table {
    read(&Path::new(CHECKOUT).join(file)).unwrap().parse().unwrap()
}

/// The name of each crate in `Cargo.lock`, with its versions.
fn locked() -> BTreeMap<String, BTreeSet<String>> {
    let mut locked = BTreeMap::<_, BTreeSet<_>>::new();
    for package in toml_of("Cargo.lock")["package"].as_array().unwrap() {
        let text = |key: &str| package[key].as_str().unwrap().to_owned();
        locked.entry(text("name")).or_default().insert(text("version"));
    }
    locked
}

fn sources_of_duckdb() -> tar::Archive<GzDecoder<File>> {
    let mut metadata = Command::new("cargo");
    metadata.args(["metadata", "--format-version", "1", "--locked", "--manifest-path"]);
    let answer = output(metadata.arg(Path::new(CHECKOUT).join("Cargo.toml"))).unwrap();
    let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
    let mut packages = answer["packages"].as_array().unwrap().iter();
    let package = packages.find(|package| package["name"] == "libduckdb-sys").unwrap();
    let manifest = PathBuf::from(package["manifest_path"].as_str().unwrap());
    let archive = File::open(manifest.with_file_name("duckdb.tar.gz")).unwrap();
    tar::Archive::new(GzDecoder::new(archive))
}

#[test]
fn every_library_in_duckdb_has_its_licence() {
    let collected = collected();
    let version = &collected.looked_through.duckdb;
    let tag = format!("https://raw.githubusercontent.com/duckdb/duckdb/{version}/");
    // The archive has its sources, but no licence files.
    let mut from_sources = BTreeMap::new();
    for library in &collected.duckdb {
        let source = library.source.as_deref().unwrap_or_default();
        if !source.contains("/duckdb/duckdb/") {
            continue;
        }
        let file = source.strip_prefix(&tag).unwrap();
        if file.ends_with("pp") || file.ends_with(".h") || file.ends_with(".cc") {
            from_sources.insert(format!("duckdb/{file}"), library);
        }
    }
    assert!(!from_sources.is_empty());

    let mut folders = BTreeSet::new();
    let mut is_version = false;
    for entry in sources_of_duckdb().entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let library = path.strip_prefix("duckdb/third_party/");
        if let Some((folder, _)) = library.and_then(|rest| rest.split_once('/')) {
            folders.insert(folder.to_owned());
        }
        if from_sources.contains_key(&path) || path.ends_with("/pragma_version.cpp") {
            let mut content = String::new();
            entry.read_to_string(&mut content).unwrap();
            is_version |= content.contains(&format!("DUCKDB_VERSION \"{version}\""));
            from_sources.retain(|file, library| *file != path || !says(&content, &library.between, &library.text));
        }
    }

    let known = collected.duckdb.iter().filter_map(|library| library.folder.clone());
    assert_eq!(known.collect::<BTreeSet<_>>(), folders);
    assert!(is_version, "this isn't DuckDB {version}");
    assert_eq!(from_sources.into_keys().collect::<Vec<_>>(), Vec::<String>::new());
    let crates = collected.crates.iter().filter_map(|entry| entry.source.as_ref());
    let mut crates = crates.filter(|source| source.contains("/duckdb/duckdb/"));
    assert!(crates.all(|source| source.starts_with(&tag)));
}

#[test]
fn what_was_collected_is_for_the_versions_in_use() {
    let collected = collected();
    let locked = locked();
    for (name, versions) in &collected.looked_through.crates {
        assert_eq!(locked[name], versions.iter().cloned().collect(), "{name}");
    }
    let toolchain = toml_of("rust-toolchain.toml");
    assert_eq!(
        toolchain["toolchain"]["channel"].as_str(),
        Some(&*collected.looked_through.rust)
    );
    let tag = format!("/rust-lang/rust/{}/", collected.looked_through.rust);
    for library in &collected.rust {
        let source = library.source.as_ref().unwrap();
        assert!(!source.contains("/rust-lang/rust/") || source.contains(&tag));
    }
}

#[test]
fn every_crate_that_is_named_is_a_dependency() {
    let locked = locked();
    for name in collected().crates_named() {
        let (name, version) = name.split_once(' ').unwrap_or((name, ""));
        let versions = locked.get(name).unwrap_or_else(|| panic!("{name}"));
        assert!(version.is_empty() || versions.contains(version), "{name} {version}");
    }
}

#[test]
fn every_text_is_used() {
    let collected = collected();
    let libraries = collected.libraries().map(|library| &library.text);
    let named = libraries.chain(collected.crates.iter().map(|entry| &entry.text));
    let named = named.cloned().collect::<BTreeSet<_>>();
    let folder = Path::new(CHECKOUT).join("tools/notices/texts");
    let mut there = BTreeSet::new();
    for kind in fs::read_dir(folder).unwrap() {
        let kind = kind.unwrap();
        for file in fs::read_dir(kind.path()).unwrap() {
            let name = file.unwrap().file_name();
            there.insert(format!("{}/{}", kind.file_name().display(), name.display()));
        }
    }
    assert_eq!(named, there);
}

/// Whether a file, or what stands between the marks in it, is one of the collected texts and nothing more or less.
fn says(file: &str, between: &Marks, name: &str) -> bool {
    cut(file, between).is_some_and(|there| words(&there) == words(&text(name).unwrap()))
}

/// What is at an address, without the tags of a page. If names of files follow after `#`, it is an archive with them, and each
/// of them comes with its name below it.
fn download(source: &str) -> Result<String, NoticesError> {
    let mut parts = source.split('#');
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut curl = Command::new("curl");
    curl.args(["--fail", "--silent", "--show-error", "--location", "--retry", "3"]);
    output(curl.arg("--output").arg(file.path()).arg(parts.next().unwrap()))?;
    let names = parts.collect::<Vec<_>>();
    if names.is_empty() {
        let content = read(file.path())?;
        let is_page = content.to_lowercase().starts_with("<!doctype html");
        return Ok(if is_page { without_tags(&content) } else { content });
    }
    let mut files = BTreeMap::new();
    let mut archive = tar::Archive::new(GzDecoder::new(File::open(file.path()).unwrap()));
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        if names.contains(&name.as_str()) {
            let mut content = String::new();
            entry.read_to_string(&mut content).unwrap();
            files.insert(name, content);
        }
    }
    let files = names.iter().map(|name| format!("{}\n#{name}\n", files[*name]));
    Ok(files.collect())
}

fn without_tags(page: &str) -> String {
    let parts = page
        .split('<')
        .map(|part| part.split_once('>').map_or(part, |(_, text)| text));
    parts.collect()
}

/// It needs the network, so it only runs when it is asked for.
#[test]
#[ignore = "downloads every text again"]
fn every_text_is_what_its_source_says() {
    let collected = collected();
    let libraries = collected
        .libraries()
        .map(|library| (&library.source, &library.between, &library.text));
    let crates = collected.crates.iter();
    let crates = crates.map(|entry| (&entry.source, &entry.between, &entry.text));
    let mut unlike = Vec::new();
    for (source, between, name) in libraries.chain(crates) {
        if let Some(source) = source
            && !download(source).is_ok_and(|there| says(&there, between, name))
        {
            unlike.push(source);
        }
    }
    assert_eq!(unlike, Vec::<&String>::new());
}

#[test]
fn only_these_texts_are_our_own() {
    let collected = collected();
    let libraries = collected.libraries().map(|library| (&library.source, &library.text));
    let all = libraries.chain(collected.crates.iter().map(|entry| (&entry.source, &entry.text)));
    let own = all
        .filter(|(source, _)| source.is_none())
        .map(|(_, name)| name.as_str());
    assert_eq!(
        own.collect::<Vec<_>>(),
        ["duckdb/levenshtein.txt", "crates/kutskir.txt", "crates/atspi.txt"]
    );
}

#[test]
fn a_part_of_a_file_loses_the_signs_of_its_comment_but_not_those_of_a_list() {
    let marks = |marks: &[(&str, &str)]| {
        let marks = marks
            .iter()
            .map(|(start, end)| ((*start).to_owned(), (*end).to_owned()));
        marks.collect::<Marks>()
    };
    let file = "/*\n * Copyright A &lt;a@b&gt;\r\n *\n * Terms\n */\ncode\n/*\nTerms\nof B:\n* One\n*/";
    let both = marks(&[("/*", "*/"), ("/*", "*/")]);
    let expected = "\nCopyright A <a@b>\n\nTerms\n\n\n\nTerms\nof B:\n* One";
    assert_eq!(cut(file, &both).as_deref(), Some(expected));
    assert_eq!(cut(file, &marks(&[("/*", "*/"), ("/*", "*/"), ("/*", "*/")])), None);
    assert_eq!(cut("/**/", &marks(&[("/*", "*/")])), None);
}

#[test]
fn cargo_about_accepts_what_cargo_deny_allows() {
    let deny = read(&Path::new(CHECKOUT).join("deny.toml")).unwrap();
    let settings: toml::Table = settings_from(&deny).unwrap().parse().unwrap();
    let deny: toml::Table = deny.parse().unwrap();
    assert_eq!(settings["accepted"], deny["licenses"]["allow"]);
    let exceptions = deny["licenses"]["exceptions"].as_array().unwrap();
    assert!(!exceptions.is_empty());
    for exception in exceptions {
        let name = exception["crate"].as_str().unwrap();
        assert_eq!(settings[name]["accepted"], exception["allow"]);
    }
}

#[test]
fn only_the_crates_of_others_need_notices() {
    let tree = "lustrum-cli v0.0.0 (C:\\a folder\\lustrum-cli)\nserde v1.0.230\nlustrum-model v0.0.0 (/home/a/lustrum-model)\n\
                serde v1.0.230 (*)\nspirv v0.4.0+sdk-1.4.341.0\n\n";
    let names = [("serde", "1.0.230"), ("spirv", "0.4.0+sdk-1.4.341.0")];
    let names = names.map(|(name, version)| (name.to_owned(), version.to_owned()));
    assert_eq!(names_in(tree), BTreeSet::from(names));
}

#[test]
fn a_text_that_comes_twice_is_there_once() {
    let mut document = Document::default();
    document.add("MIT", "b 1.0.0".to_owned(), "Copyright A\n\nPermission is\ngranted");
    document.add(
        "MIT",
        "a 1.0.0".to_owned(),
        "// Copyright A\n// Permission is granted\n",
    );
    document.add("MIT", "c 1.0.0".to_owned(), "Copyright C\n\nPermission is\ngranted");
    document.add("Apache-2.0", "c 1.0.0".to_owned(), "Terms");
    let written = document.write("x86_64-unknown-linux-gnu");
    assert_eq!(document.len(), 3);
    assert_eq!(written.matches("Copyright A").count(), 1);
    let place = |text| written.find(text).unwrap();
    assert!(place("\nTerms\n") < place("\na 1.0.0, b 1.0.0\n"));
    assert!(place("\na 1.0.0, b 1.0.0\n") < place("Copyright C"));
    assert!(written.contains("    1  Apache-2.0\n    3  MIT\n"));
}

#[test]
fn the_apache_licence_is_there_once_for_all_that_name_nobody() {
    let (terms, _) = APACHE.split_once("APPENDIX").unwrap();
    let named = APACHE.replace("[name of copyright owner]", "A");
    assert_ne!(named, APACHE);
    let mut document = Document::default();
    for (covers, text) in [
        ("a 1.0.0", APACHE),
        ("b 1.0.0", terms),
        ("c 1.0.0", &named),
        ("d 1.0.0", "See LICENSE"),
    ] {
        document.add("Apache-2.0", covers.to_owned(), text);
    }
    let written = document.write("");
    assert_eq!(document.len(), 3);
    assert!(written.contains("\na 1.0.0, b 1.0.0\n") && written.contains("See LICENSE"));
}

#[test]
fn a_file_that_cannot_be_written_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("file");
    write(&file, "").unwrap();
    let below = write(&file.join("folder/notices"), "").unwrap_err().to_string();
    assert!(below.contains("folder couldn't be written"), "{below}");
    let folder = write(folder.path(), "").unwrap_err().to_string();
    assert!(folder.contains("couldn't be written"), "{folder}");
}

struct MadeUp {
    folder: tempfile::TempDir,
    package: Package,
}

impl MadeUp {
    /// A crate under the MIT licence, for which `cargo-about` has found no text but the general one.
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let file = folder.path().join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        let general = Found {
            file: None,
            text: format!("Copyright (c) <year> <copyright holders>\n{MIT}"),
        };
        let package = Package {
            name: "made-up".to_owned(),
            version: "1.0.0".to_owned(),
            folder: folder.path().to_owned(),
            expression: "MIT OR Apache-2.0".to_owned(),
            found: BTreeMap::from([("MIT".to_owned(), vec![general])]),
        };
        Self { folder, package }
    }

    fn found_in(mut self, file: &str) -> Self {
        let text = read(&self.folder.path().join(file)).unwrap();
        let file = Some(self.folder.path().join(file));
        self.package.found.insert("MIT".to_owned(), vec![Found { file, text }]);
        self
    }

    fn written(&self) -> Result<String, String> {
        let mut document = Document::default();
        let mut unclear = Vec::new();
        self.package.add_to(&mut document, &collected(), &mut unclear).unwrap();
        if unclear.is_empty() {
            Ok(document.write(""))
        } else {
            Err(unclear.join("\n"))
        }
    }
}

#[test]
fn a_crate_without_the_names_for_its_licence_is_reported() {
    assert_eq!(
        MadeUp::new(&[]).written().unwrap_err(),
        "  made-up 1.0.0: no text for MIT"
    );
}

#[test]
fn a_licence_that_names_nobody_can_be_the_general_one() {
    let mut made_up = MadeUp::new(&[]);
    let general = made_up.package.found.remove("MIT").unwrap();
    made_up.package.found.insert("Apache-2.0".to_owned(), general);
    assert!(made_up.written().unwrap().contains("\nApache-2.0\n\nmade-up 1.0.0\n"));
}

#[test]
fn a_file_that_cargo_about_did_not_recognise_is_used() {
    let made_up = MadeUp::new(&[("license-mit", "Copyright A"), ("license-apache-2.0", "Terms")]);
    let written = made_up.written().unwrap();
    assert!(written.contains("\nMIT\n\nmade-up 1.0.0\n") && written.contains("Copyright A"));
    assert!(!written.contains("Terms") && !written.contains("<year>"));

    let written = MadeUp::new(&[("LICENSE.txt", "Copyright A\n\nTerms")])
        .written()
        .unwrap();
    assert!(written.contains("\nMIT OR Apache-2.0\n\nmade-up 1.0.0\n") && written.contains("Terms"));
}

#[test]
fn notices_and_what_a_crate_has_from_others_are_added() {
    let files = [
        ("LICENSE-MIT", MIT),
        ("NOTICE.txt", "Thanks to A"),
        ("LICENSE-THIRD-PARTY", "Copyright B"),
    ];
    let written = MadeUp::new(&files).found_in("LICENSE-MIT").written().unwrap();
    assert!(written.contains("Thanks to A") && written.contains("Copyright B"));
    assert!(written.contains("\nMIT OR Apache-2.0 (notice)\n"));
}

#[test]
fn a_licence_that_nobody_has_looked_at_is_reported() {
    let files = [
        ("LICENSE-MIT", MIT),
        ("LICENSE-APACHE", "Terms"),
        ("LICENSE-FEATHER", "Copyright B"),
        ("LICENSE.md", "Copyright F"),
        ("src/copied.rs", "// Copyright C"),
        ("tests/LICENSE", "Copyright D"),
        ("vendor/LICENSE", "Copyright E"),
    ];
    let made_up = MadeUp::new(&files).found_in("LICENSE-MIT");
    let unclear = made_up.written().unwrap_err();
    let files = unclear
        .lines()
        .map(|line| line.split_once(", with the SHA-256 ").unwrap().0);
    let expected = ["LICENSE-FEATHER", "LICENSE.md", "vendor/LICENSE"].map(|file| format!("  made-up 1.0.0: {file}"));
    assert_eq!(files.collect::<Vec<_>>(), expected);
    let unclear = made_up.found_in("src/copied.rs").written().unwrap_err();
    assert!(unclear.contains("made-up 1.0.0: src/copied.rs"));
}

#[test]
fn a_settled_file_is_reported_once_its_content_changes() {
    let mut made_up = MadeUp::new(&[
        ("LICENSE-MIT", MIT),
        ("LICENSE-APACHE", "Terms"),
        ("LICENSE", "MIT OR Apache-2.0"),
    ]);
    made_up.package.name = "typenum".to_owned();
    let made_up = made_up.found_in("LICENSE-MIT");
    made_up.written().unwrap();
    fs::write(made_up.folder.path().join("LICENSE"), "MIT OR Apache-2.0, and more").unwrap();
    let unclear = made_up.written().unwrap_err();
    assert!(unclear.contains("typenum 1.0.0: LICENSE, "), "{unclear}");
}

#[test]
fn a_failed_program_says_why() {
    let error = output(Command::new("cargo").args(["tree", "--package", "made-up"])).unwrap_err();
    assert!(matches!(error, NoticesError::Command { message, .. } if message.contains("made-up")));
}
