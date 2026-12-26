use std::{
    fs, io,
    path::{Path, PathBuf},
};

use lustrum_dataset::Spec;
use sha2::{Digest, Sha256};

use crate::error::Error;

const WORKSPACE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
/// What decides the dataset's contents and its tables.
const MADE_FROM: [&str; 4] = [
    "tools/dataset/src",
    "crates/lustrum-model/src",
    "crates/lustrum-store/migrations",
    "crates/lustrum-store/src",
];

/// The dataset's database, which is generated again if the generator or the schema has changed since.
pub fn find_or_generate(folder: &Path, spec: Spec) -> Result<PathBuf, Error> {
    fs::create_dir_all(folder)?;
    let database = folder.join(format!("{}-{}.db", spec.seed, spec.events));
    let stamp = database.with_added_extension("sha256");
    let fingerprint = fingerprint(spec)?;
    if database.try_exists()? && fs::read(&stamp).is_ok_and(|found| found == fingerprint) {
        return Ok(database);
    }
    eprintln!(
        "Generating {} events, once. This can take 10 minutes or more.",
        spec.events
    );
    for file in [
        &stamp,
        &database,
        &sqlite_file(&database, "-wal"),
        &sqlite_file(&database, "-shm"),
    ] {
        remove(file)?;
    }
    lustrum_dataset::write(&database, spec)?;
    fs::write(stamp, fingerprint)?;
    Ok(database)
}

pub fn sqlite_file(database: &Path, suffix: &str) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

pub fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// A folder that is removed again however the run ends, unless the process is killed.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(path: PathBuf) -> io::Result<Self> {
        empty_folder(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            let name = self.0.file_name().unwrap_or_default().display();
            eprintln!(
                "error: the temporary folder benches/storage/{name} in the build folder must be removed by hand: {error}"
            );
        }
    }
}

pub fn empty_folder(folder: &Path) -> io::Result<&Path> {
    if folder.try_exists()? {
        fs::remove_dir_all(folder)?;
    }
    fs::create_dir_all(folder)?;
    Ok(folder)
}

fn fingerprint(spec: Spec) -> io::Result<Vec<u8>> {
    let mut hash = Sha256::new();
    hash.update(spec.end.to_le_bytes());
    for folder in MADE_FROM {
        add(&mut hash, &Path::new(WORKSPACE).join(folder))?;
    }
    Ok(hash.finalize().to_vec())
}

fn add(hash: &mut Sha256, path: &Path) -> io::Result<()> {
    if path.is_dir() {
        let mut entries = fs::read_dir(path)?
            .map(|entry| Ok(entry?.path()))
            .collect::<io::Result<Vec<_>>>()?;
        entries.sort();
        return entries.iter().try_for_each(|entry| add(hash, entry));
    }
    let contents = fs::read(path)?;
    hash.update(contents.len().to_le_bytes());
    hash.update(contents);
    Ok(())
}
