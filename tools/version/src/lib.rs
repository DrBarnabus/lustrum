//! Gives packages the version that the Git history of their checkout leads to.

mod tag;
#[cfg(test)]
mod tests;

use std::{
    env, io,
    path::{Path, PathBuf},
    process::Command,
};

use next_version::VersionUpdater;
use semver::{BuildMetadata, Prerelease, Version};

pub use tag::{TagError, check_tag};

const OVERRIDE: &str = "LUSTRUM_VERSION";

#[derive(Debug, thiserror::Error)]
pub enum VersionError {
    #[error("{OVERRIDE} is '{given}', which isn't a semantic version: {source}")]
    Override { given: String, source: semver::Error },
    #[error("Git is needed to work out the version, but couldn't be started: {0}. {OVERRIDE} can set it instead.")]
    NoGit(#[source] io::Error),
    #[error("Git couldn't tell the version: {0}. {OVERRIDE} can set it instead.")]
    Git(String),
    #[error("Git's answer '{0}' leads to no version. {OVERRIDE} can set it instead.")]
    Answer(String),
    #[error(
        "this clone lacks the older commits that its version depends on. Run 'git fetch --unshallow --tags', or set \
         {OVERRIDE}."
    )]
    Shallow,
    #[error("no tag of a release, such as v0.1.0, leads to this commit. Run 'git fetch --tags', or set {OVERRIDE}.")]
    NoRelease,
}

/// Makes `CARGO_PKG_VERSION` the version of the checkout, but only for the package whose build script calls this. Without a
/// version, it has told Cargo why.
pub fn set_package_version(checkout: impl AsRef<Path>) -> Option<Version> {
    println!("cargo::rerun-if-env-changed={OVERRIDE}");
    let given = env::var_os(OVERRIDE).map(|given| given.to_string_lossy().into_owned());
    match find(checkout.as_ref(), given.as_deref()) {
        Ok(found) => {
            println!("cargo::rustc-env=CARGO_PKG_VERSION={}", found.version);
            for path in found.watched {
                println!("cargo::rerun-if-changed={}", path.display());
            }
            Some(found.version)
        }
        Err(error) => {
            println!("cargo::error={error}");
            None
        }
    }
}

#[derive(Debug)]
struct Found {
    version: Version,
    /// One of these changes whenever the version may have.
    watched: Vec<PathBuf>,
}

/// Without Git's data, as in a source archive, the version is 0.0.0, which is older than every other.
fn find(checkout: &Path, given: Option<&str>) -> Result<Found, VersionError> {
    if let Some(given) = given.filter(|given| !given.is_empty()) {
        return match Version::parse(given) {
            Ok(version) => Ok(Found::unwatched(version)),
            Err(source) => Err(VersionError::Override {
                given: given.to_owned(),
                source,
            }),
        };
    }
    if !checkout.join(".git").exists() {
        return Ok(Found::unwatched(Version::new(0, 0, 0)));
    }
    let repository = Repository::at(checkout)?;
    Ok(Found {
        version: repository.version(None)?,
        watched: repository.watched,
    })
}

impl Found {
    fn unwatched(version: Version) -> Self {
        Self {
            version,
            watched: Vec::new(),
        }
    }
}

struct Repository<'a> {
    checkout: &'a Path,
    is_shallow: bool,
    watched: Vec<PathBuf>,
}

impl<'a> Repository<'a> {
    fn at(checkout: &'a Path) -> Result<Self, VersionError> {
        let answer = run(git(checkout).args([
            "rev-parse",
            "--is-shallow-repository",
            "--path-format=absolute",
            "--git-path",
            "logs/HEAD",
            "--git-path",
            "refs/tags",
        ]))?;
        let mut lines = answer.lines();
        Ok(Self {
            checkout,
            is_shallow: lines.next() == Some("true"),
            watched: lines.map(PathBuf::from).collect(),
        })
    }

    fn version(&self, ignored_tag: Option<&str>) -> Result<Version, VersionError> {
        let mut describe = git(self.checkout);
        describe.args([
            "describe",
            "--tags",
            "--long",
            "--abbrev=7",
            "--match=v[0-9]*.[0-9]*.[0-9]*",
            "--exclude=*-*",
            "--exclude=v*.*.*.*",
        ]);
        describe.args(ignored_tag.map(|tag| format!("--exclude={tag}")));
        let description = run(&mut describe).map_err(|error| match error {
            VersionError::Git(_) if self.is_shallow => VersionError::Shallow,
            VersionError::Git(_) => VersionError::NoRelease,
            other => other,
        })?;
        let unclear = || VersionError::Answer(description.trim().to_owned());
        let Description { release, count, commit } = Description::parse(description.trim()).ok_or_else(unclear)?;
        if count == 0 {
            return Ok(release);
        }
        if self.is_shallow {
            return Err(VersionError::Shallow);
        }

        let log = run(git(self.checkout).args([
            "log",
            "-z",
            "--no-show-signature",
            "--format=%s%n%n%b",
            &format!("refs/tags/v{release}..HEAD"),
        ]))?;
        let mut version = VersionUpdater::new().increment(&release, log.split_terminator('\0'));
        version.pre = Prerelease::new(&format!("preview.{count}")).map_err(|_| unclear())?;
        version.build = BuildMetadata::new(commit).map_err(|_| unclear())?;
        Ok(version)
    }
}

struct Description<'a> {
    release: Version,
    count: u64,
    commit: &'a str,
}

impl<'a> Description<'a> {
    fn parse(description: &'a str) -> Option<Self> {
        let mut parts = description.rsplitn(3, '-');
        let commit = parts.next()?.strip_prefix('g')?;
        let count = parts.next()?.parse().ok()?;
        let release = Version::parse(parts.next()?.strip_prefix('v')?).ok()?;
        Some(Self { release, count, commit })
    }
}

/// Git tells its hooks, and whatever they start, to use the repository that they are for.
fn git(folder: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(folder);
    for variable in ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE"] {
        command.env_remove(variable);
    }
    command
}

fn run(command: &mut Command) -> Result<String, VersionError> {
    let output = command.output().map_err(VersionError::NoGit)?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    let errors: Vec<_> = errors.split_whitespace().collect();
    Err(VersionError::Git(errors.join(" ")))
}
