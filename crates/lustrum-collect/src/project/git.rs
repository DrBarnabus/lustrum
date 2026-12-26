use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read},
};

use super::{
    folder::{Folder, Root},
    machine::Machine,
};

const DOT_GIT: &str = ".git";
pub const LARGEST_FILE: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// The main checkout, or the repository itself if it is bare.
    pub root: Folder,
    pub worktree: Option<Folder>,
    /// Whether the main repository is where a worktree says it is.
    pub is_confirmed: bool,
}

impl Repository {
    fn main(root: Folder) -> Self {
        Self {
            root,
            worktree: None,
            is_confirmed: true,
        }
    }
}

/// Something on disk can't be read or understood, so whether there is a repository isn't known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Git's files can't be read or understood")]
pub struct Unreadable;

impl From<io::Error> for Unreadable {
    fn from(_: io::Error) -> Self {
        Self
    }
}

/// The repository whose top folder, or whose own files, are in the folder. It doesn't look any higher.
pub fn repository_at(machine: &Machine, folder: &Folder) -> Result<Option<Repository>, Unreadable> {
    let dot_git = inside(folder, DOT_GIT)?;
    match entry(machine, &dot_git)? {
        Entry::File => return linked_from(machine, folder).map(Some),
        Entry::Folder if holds_repository(machine, &dot_git)? => return Ok(Some(Repository::main(folder.clone()))),
        Entry::Folder | Entry::Missing => {}
    }
    let is_repository = holds_repository(machine, folder)?;
    Ok(is_repository.then(|| Repository::main(main_folder(machine, folder))))
}

fn linked_from(machine: &Machine, folder: &Folder) -> Result<Repository, Unreadable> {
    let files = named_by_dot_git(machine, folder)?;
    match read(machine, &inside(&files, "commondir")?) {
        Ok(Some(common)) => {
            let common = target(machine, &files, common.trim_end())?;
            if holds_repository(machine, &common)? {
                return Ok(Repository {
                    root: main_folder(machine, &machine.locate(&common).folder),
                    worktree: Some(folder.clone()),
                    is_confirmed: true,
                });
            }
        }
        Ok(None) if holds_repository(machine, &files)? => return Ok(Repository::main(folder.clone())),
        Ok(None) | Err(Unreadable) => {}
    }
    match files.names.as_slice() {
        [common @ .., worktrees, _] if worktrees == "worktrees" => {
            let common = Folder {
                root: files.root.clone(),
                names: common.to_vec(),
            };
            Ok(Repository {
                root: main_folder(machine, &machine.locate(&common).folder),
                worktree: Some(folder.clone()),
                is_confirmed: false,
            })
        }
        _ => Err(Unreadable),
    }
}

fn main_folder(machine: &Machine, repository: &Folder) -> Folder {
    let Some(parent) = repository.parent() else {
        return repository.clone();
    };
    if repository.name() == Some(DOT_GIT) {
        return parent;
    }
    if let Some(checkout) = submodule_checkout(machine, repository) {
        return machine.locate(&checkout).folder;
    }
    let is_named_by_parent =
        named_by_dot_git(machine, &parent).is_ok_and(|named| machine.locate(&named).folder == *repository);
    if is_named_by_parent { parent } else { repository.clone() }
}

fn submodule_checkout(machine: &Machine, repository: &Folder) -> Option<Folder> {
    let config = read(machine, &repository.join("config")?).ok()??;
    let mut is_in_core = false;
    let mut checkout = None;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            is_in_core = line.eq_ignore_ascii_case("[core]");
        } else if let Some((key, value)) = line.split_once('=')
            && is_in_core
            && key.trim_end().eq_ignore_ascii_case("worktree")
        {
            checkout = Some(value.trim_start());
        }
    }
    let is_literal = |value: &&str| !value.contains(['"', '\\', '#', ';']);
    target(machine, repository, checkout.filter(is_literal)?).ok()
}

fn named_by_dot_git(machine: &Machine, folder: &Folder) -> Result<Folder, Unreadable> {
    let text = read(machine, &inside(folder, DOT_GIT)?)?.ok_or(Unreadable)?;
    let path = text.strip_prefix("gitdir: ").ok_or(Unreadable)?;
    target(machine, folder, path.trim_end_matches(['\r', '\n']))
}

/// Refuses a path on a share unless it was found on the same one, so a file can't make this machine contact another.
fn target(machine: &Machine, from: &Folder, path: &str) -> Result<Folder, Unreadable> {
    let is_rooted = path.starts_with(['/', '\\']) || path.get(1..2) == Some(":");
    let target = match machine.read(path) {
        Some(target) => target,
        None if path.is_empty() || is_rooted => return Err(Unreadable),
        None => inside(from, path)?,
    };
    let is_elsewhere = matches!(target.root, Root::Share { .. }) && target.root != from.root;
    if is_elsewhere || machine.open(&target).is_none() {
        return Err(Unreadable);
    }
    Ok(target)
}

fn inside(folder: &Folder, path: &str) -> Result<Folder, Unreadable> {
    folder.join(path).ok_or(Unreadable)
}

fn holds_repository(machine: &Machine, folder: &Folder) -> Result<bool, Unreadable> {
    Ok(entry(machine, &inside(folder, "HEAD")?)? == Entry::File
        && entry(machine, &inside(folder, "objects")?)? == Entry::Folder
        && entry(machine, &inside(folder, "refs")?)? == Entry::Folder)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Missing,
    File,
    Folder,
}

fn entry(machine: &Machine, folder: &Folder) -> Result<Entry, Unreadable> {
    let path = machine.open(folder).ok_or(Unreadable)?;
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(Entry::Folder),
        Ok(metadata) if metadata.is_file() => Ok(Entry::File),
        // Opening a pipe or a device could wait for ever.
        Ok(_) => Err(Unreadable),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(Entry::Missing),
        Err(_) => Err(Unreadable),
    }
}

fn read(machine: &Machine, file: &Folder) -> Result<Option<String>, Unreadable> {
    match entry(machine, file)? {
        Entry::Missing => return Ok(None),
        Entry::Folder => return Err(Unreadable),
        Entry::File => {}
    }
    let path = machine.open(file).ok_or(Unreadable)?;
    let mut text = String::new();
    File::open(path)?.take(LARGEST_FILE + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LARGEST_FILE {
        return Err(Unreadable);
    }
    Ok(Some(text))
}
