use std::{fs, path::Path};

use semver::{BuildMetadata, Prerelease, Version};

use super::{Repository, VersionError, git, run};

const MAIN: &str = "refs/remotes/origin/main";

#[derive(Debug, thiserror::Error)]
pub enum TagError {
    #[error("the tag '{0}' isn't a v and the version of a release, such as v0.2.0")]
    Name(String),
    #[error("the tag {0} isn't an annotated one, which 'git tag -a' makes")]
    Lightweight(String),
    #[error("the tag {0} is on another commit than the one that is checked out")]
    OtherCommit(String),
    #[error("the tag {0} is on a commit that isn't on main")]
    NotOnMain(String),
    #[error("the tag is {given}, but the commits since the last release lead to v{expected}")]
    OtherVersion { given: String, expected: Version },
    #[error("{0} is missing or empty, and has to say what is new")]
    NoNotes(String),
    #[error(transparent)]
    Git(#[from] VersionError),
}

/// Fails unless the checkout can be released with this tag, which can't be moved once it is published.
pub fn check_tag(checkout: impl AsRef<Path>, tag: &str) -> Result<(), TagError> {
    let checkout = checkout.as_ref();
    let version = tag
        .strip_prefix('v')
        .and_then(|version| Version::parse(version).ok())
        .filter(|version| version.pre.is_empty() && version.build.is_empty())
        .ok_or_else(|| TagError::Name(tag.to_owned()))?;

    let ask = |arguments: &[&str]| run(git(checkout).args(arguments));
    let name = format!("refs/tags/{tag}");
    if ask(&["cat-file", "-t", &name])?.trim() != "tag" {
        return Err(TagError::Lightweight(tag.to_owned()));
    }
    if ask(&["rev-parse", &format!("{name}^{{commit}}")])? != ask(&["rev-parse", "HEAD"])? {
        return Err(TagError::OtherCommit(tag.to_owned()));
    }
    ask(&["merge-base", "--is-ancestor", "HEAD", MAIN]).map_err(|error| match error {
        VersionError::Git(reason) if reason.is_empty() => TagError::NotOnMain(tag.to_owned()),
        other => other.into(),
    })?;

    let expected = Version {
        pre: Prerelease::EMPTY,
        build: BuildMetadata::EMPTY,
        ..Repository::at(checkout)?.version(Some(tag))?
    };
    let is_first_stable = version == Version::new(1, 0, 0) && expected.major == 0;
    if version != expected && !is_first_stable {
        return Err(TagError::OtherVersion {
            given: tag.to_owned(),
            expected,
        });
    }

    let notes = format!("docs/releases/{version}.md");
    match fs::read_to_string(checkout.join(&notes)) {
        Ok(text) if !text.trim().is_empty() => Ok(()),
        _ => Err(TagError::NoNotes(notes)),
    }
}
