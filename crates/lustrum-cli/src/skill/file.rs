//! The skill's file in the folder of a source, which holds somebody's own work beside it. Nothing here changes anything
//! but that file, the folder that is only for it, and the folder of all skills if there is none.

use std::{
    borrow::Cow,
    fmt,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use tempfile::TempPath;

use super::text;
use crate::{agents, paths};

const OWN_FOLDER: &str = "lustrum";
const FILE_NAME: &str = "SKILL.md";

/// What the name of a new file has around its random part, until it takes the place of the skill.
const UNFINISHED: (&str, &str) = (".lustrum-", ".new");
const RANDOM_LENGTH: usize = 6;

/// Far more than any version of the skill has.
const MOST_BYTES: u64 = 1 << 20;

/// A share or a mount that is out of reach may never answer, and a WSL distribution takes a while to start.
const TIME_TO_ANSWER: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    Updated,
    UpToDate,
    Removed,
    NotInstalled,
}

#[derive(Debug)]
pub enum Problem {
    /// The source's own folder can't be used.
    Source(PathBuf, io::Error),
    InTheWay(PathBuf, Obstacle),
    /// A link inside WSL that Windows can't follow, so nothing behind it can be seen. It may also lead nowhere.
    LinkInWsl {
        link: PathBuf,
        /// The skill's own folder, as it is written inside WSL.
        own_folder: String,
        goal: Goal,
    },
    /// Something couldn't be done to this path.
    Failed(&'static str, PathBuf, io::Error),
}

/// What was to be done with the skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    Install,
    Uninstall,
}

/// Why something is left as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    Link,
    DeadLink,
    NotAFolder,
    NotAFile,
    NotOwnOrEdited,
    ReadOnly,
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Source(path, error) => write!(formatter, "{} can't be reached: {error}", path.display()),
            Self::InTheWay(path, obstacle) => {
                let what = match obstacle {
                    Obstacle::Link => "is a link",
                    Obstacle::DeadLink => "is a link that leads nowhere",
                    Obstacle::NotAFolder => "isn't a folder",
                    Obstacle::NotAFile => "isn't a file",
                    Obstacle::NotOwnOrEdited => "wasn't written by Lustrum, or was edited since",
                    Obstacle::ReadOnly => "is read-only",
                };
                write!(formatter, "{} {what}, so it was left as it is", path.display())
            }
            Self::LinkInWsl { link, .. } => write!(
                formatter,
                "{} is a link inside WSL that Windows programs can't follow, so it was left as it is",
                link.display()
            ),
            Self::Failed(what, path, error) => write!(formatter, "{} can't be {what}: {error}", path.display()),
        }
    }
}

impl Problem {
    pub fn next_step(&self) -> Cow<'static, str> {
        let step = match self {
            Self::Source(..) => "Check the source's path, and that what it is on is running, then run this again.",
            Self::InTheWay(_, Obstacle::ReadOnly) => "Make it writable, then run this again.",
            Self::InTheWay(..) => "Move it away or delete it, then run this again.",
            Self::Failed(..) => {
                "Check who may use it, and that no other program has it open, or move it away. Then run this again."
            }
            Self::LinkInWsl { own_folder, goal, .. } => return Cow::Owned(step_inside_wsl(own_folder, *goal)),
        };
        Cow::Borrowed(step)
    }
}

fn step_inside_wsl(own_folder: &str, goal: Goal) -> String {
    let file = quoted_for_shell(&format!("{own_folder}/{FILE_NAME}"));
    match goal {
        Goal::Install => {
            let folder = quoted_for_shell(own_folder);
            // The redirection empties the file, so it may only come after the skill has been printed.
            format!(
                "To install or update the skill, run this inside WSL. It replaces any {FILE_NAME} that is there, \
                 because Lustrum can't see whether that was edited: skill=$(lustrum.exe skill print) && \
                 mkdir -p {folder} && printf '%s\\n' \"$skill\" > {file}"
            )
        }
        Goal::Uninstall => format!("To remove the skill, delete {file} inside WSL, if it is there."),
    }
}

fn quoted_for_shell(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

pub fn path_in(source: &Path) -> PathBuf {
    agents::skills_folder(source).join(OWN_FOLDER).join(FILE_NAME)
}

/// The folder of a source that has answered.
#[derive(Debug)]
pub struct SourceFolder {
    path: PathBuf,
    real: PathBuf,
}

impl SourceFolder {
    fn find(path: PathBuf) -> io::Result<Self> {
        if !fs::metadata(&path)?.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
        // Some drives can be used, but can't say where they lead.
        let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        Ok(Self { path, real })
    }

    /// For a source inside WSL, fails on a link on the way to the skill that can't be followed from here.
    fn check_links_in_wsl(&self, goal: Goal) -> Result<(), Problem> {
        let Some(source) = paths::path_in_wsl(&self.real.to_string_lossy()) else {
            return Ok(());
        };
        let file = path_in(&self.path);
        let mut on_the_way: Vec<_> = file.ancestors().take_while(|path| *path != self.path).collect();
        on_the_way.reverse();
        let unfollowable = on_the_way
            .into_iter()
            .find(|path| path.is_symlink() && fs::metadata(path).is_err());
        match unfollowable {
            Some(link) => {
                let skills = agents::skills_folder(Path::new(""));
                let own_folder = format!("{}/{}/{OWN_FOLDER}", source.trim_end_matches('/'), skills.display());
                Err(Problem::LinkInWsl {
                    link: link.to_owned(),
                    own_folder,
                    goal,
                })
            }
            None => Ok(()),
        }
    }
}

/// Looks for all of them at the same time, so that several which don't answer take no longer than one.
pub fn reach(sources: Vec<PathBuf>) -> Vec<Result<SourceFolder, Problem>> {
    reach_within(TIME_TO_ANSWER, sources, SourceFolder::find)
}

fn reach_within(
    time: Duration,
    sources: Vec<PathBuf>,
    find: impl Fn(PathBuf) -> io::Result<SourceFolder> + Clone + Send + 'static,
) -> Vec<Result<SourceFolder, Problem>> {
    let deadline = Instant::now() + time;
    let asked: Vec<_> = sources
        .into_iter()
        .map(|source| {
            let (sender, answer) = mpsc::channel();
            let (find, path) = (find.clone(), source.clone());
            let asking = thread::Builder::new().spawn(move || {
                let _ = sender.send(find(path));
            });
            (source, asking.map(|_| answer))
        })
        .collect();
    asked
        .into_iter()
        .map(|(source, answer)| {
            let time_left = deadline.saturating_duration_since(Instant::now());
            answer
                .and_then(|answer| {
                    let found = answer.recv_timeout(time_left);
                    found.unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
                })
                .map_err(|error| Problem::Source(source, error))
        })
        .collect()
}

pub fn install(source: &SourceFolder, text: &str) -> Result<Outcome, Problem> {
    install_with(source, text, write_beside)
}

/// `write` puts the text into a new file in a folder.
fn install_with(
    source: &SourceFolder,
    text: &str,
    write: impl FnOnce(&Path, &str) -> io::Result<TempPath>,
) -> Result<Outcome, Problem> {
    let skills = agents::skills_folder(&source.path);
    let folder = skills.join(OWN_FOLDER);
    let file = folder.join(FILE_NAME);
    source.check_links_in_wsl(Goal::Install)?;

    // If this fails, they are removed again, the inner one first.
    let _new_skills = NewFolder::unless(&skills, is_skills_folder)?;
    let _new_folder = NewFolder::unless(&folder, is_own_folder)?;
    let old = own_copy(&file)?;
    if let Some(old) = &old {
        if old.text == text.as_bytes() {
            return Ok(Outcome::UpToDate);
        }
        old.check_writable(&file)?;
    }
    let failed = |error| Problem::Failed("written", file.clone(), error);
    let mut new = write(&folder, text).map_err(failed)?;
    if old.is_none() {
        match new.persist_noclobber(&file) {
            Ok(()) => return Ok(Outcome::Installed),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => new = error.path,
            Err(error) => return Err(failed(error.error)),
        }
    }
    // Writing took time, in which somebody may have written or edited the file, or installed the skill.
    match own_copy(&file)? {
        Some(own) if own.text == text.as_bytes() => return Ok(Outcome::UpToDate),
        Some(own) => own.check_writable(&file)?,
        None => return Err(failed(ErrorKind::NotFound.into())),
    }
    // `tempfile`'s own `persist` fails on Windows while anyone has the target open.
    fs::rename(&new, &file).map_err(failed)?;
    new.disable_cleanup(true);
    Ok(Outcome::Updated)
}

pub fn uninstall(source: &SourceFolder) -> Result<Outcome, Problem> {
    let folder = agents::skills_folder(&source.path).join(OWN_FOLDER);
    let file = folder.join(FILE_NAME);
    source.check_links_in_wsl(Goal::Uninstall)?;
    if !is_own_folder(&folder)? {
        return Ok(Outcome::NotInstalled);
    }
    let Some(own) = own_copy(&file)? else {
        if delete_unfinished(&folder) {
            let _ = fs::remove_dir(&folder);
        }
        return Ok(Outcome::NotInstalled);
    };
    own.check_writable(&file)?;
    fs::remove_file(&file).map_err(|error| Problem::Failed("deleted", file, error))?;
    delete_unfinished(&folder);
    match fs::remove_dir(&folder) {
        Err(error) if error.kind() != ErrorKind::DirectoryNotEmpty => {
            Err(Problem::Failed("deleted, although the skill in it was", folder, error))
        }
        _ => Ok(Outcome::Removed),
    }
}

/// Deletes what an install that was cut short has left, and says whether there was any.
fn delete_unfinished(folder: &Path) -> bool {
    let mut has_deleted = false;
    for entry in fs::read_dir(folder).into_iter().flatten().map_while(Result::ok) {
        let is_unfinished = entry.file_name().to_str().is_some_and(is_name_of_unfinished)
            && entry.file_type().is_ok_and(|kind| kind.is_file());
        has_deleted |= is_unfinished && fs::remove_file(entry.path()).is_ok();
    }
    has_deleted
}

fn is_name_of_unfinished(name: &str) -> bool {
    let (prefix, suffix) = UNFINISHED;
    let random = name.strip_prefix(prefix).and_then(|name| name.strip_suffix(suffix));
    random
        .is_some_and(|random| random.len() == RANDOM_LENGTH && random.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

/// A folder that this has created. It is deleted when it is dropped, if it is empty.
struct NewFolder(PathBuf);

impl NewFolder {
    /// `None` if it is there already.
    fn unless(path: &Path, is_there: impl Fn(&Path) -> Result<bool, Problem>) -> Result<Option<Self>, Problem> {
        if is_there(path)? {
            return Ok(None);
        }
        match fs::create_dir(path) {
            Ok(()) => Ok(Some(Self(path.to_owned()))),
            // Another install may have been quicker.
            Err(error) if error.kind() == ErrorKind::AlreadyExists && is_there(path)? => Ok(None),
            Err(error) => Err(Problem::Failed("created", path.to_owned(), error)),
        }
    }
}

impl Drop for NewFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

/// `false` if there is none. It may be a link, because people keep it with their other settings.
fn is_skills_folder(path: &Path) -> Result<bool, Problem> {
    let in_the_way = |obstacle| Err(Problem::InTheWay(path.to_owned(), obstacle));
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => in_the_way(Obstacle::NotAFolder),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if path.is_symlink() {
                in_the_way(Obstacle::DeadLink)
            } else {
                Ok(false)
            }
        }
        Err(error) => Err(Problem::Failed("read", path.to_owned(), error)),
    }
}

/// What is at a path itself, even if that is a link.
fn found_at(path: &Path) -> Result<Option<fs::Metadata>, Problem> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_symlink() => Err(Problem::InTheWay(path.to_owned(), Obstacle::Link)),
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(error) => Err(Problem::Failed("read", path.to_owned(), error)),
    }
}

/// `false` if there is none.
fn is_own_folder(path: &Path) -> Result<bool, Problem> {
    match found_at(path)? {
        Some(metadata) if !metadata.is_dir() => Err(Problem::InTheWay(path.to_owned(), Obstacle::NotAFolder)),
        found => Ok(found.is_some()),
    }
}

/// A copy of the skill that some version of Lustrum wrote and nobody edited.
struct OwnCopy {
    /// As it was written.
    text: Vec<u8>,
    is_read_only: bool,
}

impl OwnCopy {
    /// Whoever made it read-only wants to keep it. Some systems would replace or delete it all the same.
    fn check_writable(&self, file: &Path) -> Result<(), Problem> {
        if self.is_read_only {
            Err(Problem::InTheWay(file.to_owned(), Obstacle::ReadOnly))
        } else {
            Ok(())
        }
    }
}

/// `None` if there is no file.
fn own_copy(file: &Path) -> Result<Option<OwnCopy>, Problem> {
    let Some(metadata) = found_at(file)? else {
        return Ok(None);
    };
    let in_the_way = |obstacle| Problem::InTheWay(file.to_owned(), obstacle);
    // Opening a pipe would wait for whoever writes to it.
    if !metadata.is_file() {
        return Err(in_the_way(Obstacle::NotAFile));
    }
    let mut content = Vec::new();
    File::open(file)
        .and_then(|file| file.take(MOST_BYTES).read_to_end(&mut content))
        .map_err(|error| Problem::Failed("read", file.to_owned(), error))?;
    let text = text::normalised(&content);
    // Reading stops at the limit, so what comes after it would go unnoticed.
    if metadata.len() > MOST_BYTES || !text::is_own(&text) {
        return Err(in_the_way(Obstacle::NotOwnOrEdited));
    }
    Ok(Some(OwnCopy {
        text,
        is_read_only: metadata.permissions().readonly(),
    }))
}

/// A new file in the folder, which is deleted again when it is dropped.
fn write_beside(folder: &Path, text: &str) -> io::Result<TempPath> {
    // Without the options, only this user could read it.
    let (mut file, new) = tempfile::Builder::new()
        .prefix(UNFINISHED.0)
        .suffix(UNFINISHED.1)
        .rand_bytes(RANDOM_LENGTH)
        .make_in(folder, |new| File::options().write(true).create_new(true).open(new))?
        .into_parts();
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(new)
}

#[cfg(test)]
mod tests;
