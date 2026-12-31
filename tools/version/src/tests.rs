use std::{fs, path::Path};

use tempfile::TempDir;

use super::*;

struct Clone {
    folder: TempDir,
}

impl Clone {
    fn new() -> Self {
        let clone = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        clone.git(&["init", "--quiet"]);
        clone
    }

    fn released(tag: &str) -> Self {
        let clone = Self::new();
        clone.commit("chore: Start");
        clone.git(&["tag", tag]);
        clone
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    fn git(&self, arguments: &[&str]) -> String {
        let mut command = git(self.path());
        command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for setting in [
            "user.name=Somebody",
            "user.email=somebody@example.com",
            "commit.gpgsign=false",
            "tag.gpgsign=false",
        ] {
            command.args(["-c", setting]);
        }
        run(command.args(arguments)).unwrap()
    }

    fn commit(&self, message: &str) {
        self.git(&["commit", "--quiet", "--allow-empty", "--message", message]);
    }

    fn shallow_clone(&self, depth: u32) -> TempDir {
        let folder = tempfile::tempdir().unwrap();
        let url = format!("file://{}", self.path().display());
        let depth = format!("--depth={depth}");
        self.git(&["clone", "--quiet", &depth, &url, folder.path().to_str().unwrap()]);
        folder
    }

    /// Everything that a release needs but its tag.
    fn ready_for(version: &str) -> Self {
        let clone = after("v0.1.0", &["feat!: Rename it", "fix: Mend it"]);
        let notes = clone.path().join("docs/releases");
        fs::create_dir_all(&notes).unwrap();
        fs::write(notes.join(format!("{version}.md")), "It has another name.\n").unwrap();
        clone.publish();
        clone
    }

    fn publish(&self) {
        self.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    }

    fn tag(&self, tag: &str) {
        self.git(&["tag", "--annotate", "--message", tag, tag]);
    }

    fn hash(&self) -> String {
        self.git(&["rev-parse", "--short=7", "HEAD"]).trim().to_owned()
    }

    fn version(&self) -> Version {
        find(self.path(), None).unwrap().version
    }

    #[track_caller]
    fn assert_is(&self, expected: &str) {
        assert_eq!(self.version().to_string(), format!("{expected}+{}", self.hash()));
    }
}

fn after(release: &str, messages: &[&str]) -> Clone {
    let clone = Clone::released(release);
    for message in messages {
        clone.commit(message);
    }
    clone
}

#[test]
fn a_released_commit_has_the_version_of_its_tag() {
    let clone = Clone::released("v0.3.1");

    assert_eq!(clone.version(), Version::new(0, 3, 1));
}

#[test]
fn before_1_0_only_a_breaking_change_raises_more_than_the_patch() {
    after("v0.1.0", &["fix: Mend it"]).assert_is("0.1.1-preview.1");
    after("v0.1.0", &["docs: Describe it", "Without a type"]).assert_is("0.1.1-preview.2");
    after("v0.1.0", &["feat: Add it", "test: Check it"]).assert_is("0.1.1-preview.2");
    after("v0.1.0", &["feat!: Rename it", "fix: Mend it"]).assert_is("0.2.0-preview.2");
    after("v0.1.0", &["fix(cli)!: Rename it"]).assert_is("0.2.0-preview.1");
    after("v0.1.0", &["feat!: Rename it\nand more"]).assert_is("0.2.0-preview.1");
    after("v0.1.4", &["fix: Mend it\n\nBREAKING CHANGE: It has another name."]).assert_is("0.2.0-preview.1");
}

#[test]
fn from_1_0_on_every_kind_of_change_raises_its_own_part() {
    after("v1.2.3", &["fix: Mend it"]).assert_is("1.2.4-preview.1");
    after("v1.2.3", &["feat: Add it", "fix: Mend it"]).assert_is("1.3.0-preview.2");
    after("v1.2.3", &["feat: Add it", "refactor!: Rename it"]).assert_is("2.0.0-preview.2");
}

#[test]
fn every_commit_is_newer_than_the_one_before() {
    let clone = Clone::released("v0.1.0");
    let mut last = clone.version();
    for message in [
        "docs: Describe it",
        "feat: Add it",
        "fix: Mend it",
        "feat!: Rename it",
        "test: Check it",
        "chore: Tidy up",
        "feat: Add more",
        "fix: Mend more",
        "ci: Check more",
        "docs: Describe more",
        "perf: Speed it up",
    ] {
        clone.commit(message);
        let version = clone.version();
        assert!(version.cmp_precedence(&last).is_gt(), "{version} after {last}");
        last = version;
    }
    clone.git(&["tag", "v0.2.0"]);
    assert!(clone.version().cmp_precedence(&last).is_gt());
}

#[test]
fn only_tags_of_releases_count() {
    let clone = Clone::released("v0.1.0");
    clone.commit("feat: Add it");
    for tag in ["v0.9.0-beta.1", "0.9.0", "v9", "v0.9.0.1", "nightly"] {
        clone.git(&["tag", tag]);
    }

    clone.assert_is("0.1.1-preview.1");
}

#[test]
fn a_worktree_has_the_version_of_its_own_commit() {
    let clone = Clone::released("v0.1.0");
    let folder = tempfile::tempdir().unwrap();
    let worktree = folder.path().join("worktree");
    clone.git(&["worktree", "add", "--quiet", "--detach", worktree.to_str().unwrap()]);
    clone.commit("feat: Add it");

    assert_eq!(find(&worktree, None).unwrap().version, Version::new(0, 1, 0));
    clone.assert_is("0.1.1-preview.1");
}

#[test]
fn a_new_commit_or_tag_changes_what_is_watched() {
    let clone = Clone::released("v0.1.0");
    let watched = find(clone.path(), None).unwrap().watched;
    let [log, tags] = watched.as_slice() else {
        panic!("{watched:?}");
    };
    let log_before = fs::read(log).unwrap();

    clone.commit("feat: Add it");
    clone.git(&["tag", "v0.2.0"]);

    assert_ne!(fs::read(log).unwrap(), log_before);
    assert!(tags.join("v0.2.0").exists());
}

#[test]
fn a_source_archive_is_older_than_everything_even_inside_another_repository() {
    let clone = Clone::released("v0.1.0");
    let archive = clone.path().join("archive");
    fs::create_dir(&archive).unwrap();

    let found = find(&archive, None).unwrap();

    assert_eq!(found.version, Version::new(0, 0, 0));
    assert!(found.watched.is_empty());
}

#[test]
fn an_incomplete_clone_is_refused_with_the_way_to_complete_it() {
    let origin = Clone::new();
    origin.commit("chore: Start");
    origin.commit("chore: Release");
    origin.git(&["tag", "v0.1.0"]);
    let released = origin.shallow_clone(1);
    origin.commit("feat: Add it");

    for depth in [1, 2] {
        let error = find(origin.shallow_clone(depth).path(), None).unwrap_err();

        assert!(matches!(error, VersionError::Shallow), "{error}");
        assert!(error.to_string().contains("git fetch --unshallow --tags"), "{error}");
    }
    assert_eq!(find(released.path(), None).unwrap().version, Version::new(0, 1, 0));
}

#[test]
fn a_history_without_a_release_is_refused() {
    let clone = Clone::new();
    clone.commit("feat: Add it");

    let error = find(clone.path(), None).unwrap_err();

    assert!(matches!(error, VersionError::NoRelease), "{error}");
}

#[test]
fn a_damaged_repository_is_refused_with_what_git_says() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join(".git"), "gitdir: nowhere").unwrap();

    let error = find(folder.path(), None).unwrap_err();

    assert!(matches!(&error, VersionError::Git(reason) if !reason.is_empty()));
}

#[test]
fn a_version_set_by_hand_wins() {
    let clone = Clone::released("v0.1.0");

    let found = find(clone.path(), Some("2.0.0-preview.7+abc")).unwrap();

    assert_eq!(found.version.to_string(), "2.0.0-preview.7+abc");
    assert_eq!(find(clone.path(), Some("")).unwrap().version, Version::new(0, 1, 0));
    let error = find(clone.path(), Some("v2")).unwrap_err();
    assert!(error.to_string().starts_with("LUSTRUM_VERSION is 'v2'"), "{error}");
}

#[test]
fn a_release_has_the_version_that_its_previews_have_named() {
    let clone = Clone::ready_for("0.2.0");
    clone.assert_is("0.2.0-preview.2");
    clone.tag("v0.2.0");

    check_tag(clone.path(), "v0.2.0").unwrap();
    assert_eq!(clone.version(), Version::new(0, 2, 0));
}

#[test]
fn a_release_with_another_version_is_refused() {
    for version in ["0.1.1", "0.2.1", "0.3.0", "2.0.0"] {
        let clone = Clone::ready_for(version);
        let tag = format!("v{version}");
        clone.tag(&tag);

        let error = check_tag(clone.path(), &tag).unwrap_err();

        assert!(
            matches!(&error, TagError::OtherVersion { expected, .. } if *expected == Version::new(0, 2, 0)),
            "{error}"
        );
    }
}

#[test]
fn only_its_tag_brings_1_0_0() {
    let clone = Clone::ready_for("1.0.0");
    clone.tag("v1.0.0");

    check_tag(clone.path(), "v1.0.0").unwrap();
}

#[test]
fn a_tag_that_is_no_release_is_refused() {
    let clone = Clone::ready_for("0.2.0");
    for tag in ["0.2.0", "v0.2", "v0.2.0-beta.1", "v0.2.0+build", "v*", "version"] {
        let error = check_tag(clone.path(), tag).unwrap_err();
        assert!(matches!(error, TagError::Name(_)), "{error}");
    }
    let error = check_tag(clone.path(), "v0.2.0").unwrap_err();
    assert!(matches!(error, TagError::Git(_)), "{error}");

    clone.git(&["tag", "v0.2.0"]);
    let error = check_tag(clone.path(), "v0.2.0").unwrap_err();
    assert!(matches!(error, TagError::Lightweight(_)), "{error}");
}

#[test]
fn a_release_comes_from_main() {
    let clone = Clone::ready_for("0.2.0");
    clone.commit("fix: Mend more");
    clone.tag("v0.2.0");
    let error = check_tag(clone.path(), "v0.2.0").unwrap_err();
    assert!(matches!(error, TagError::NotOnMain(_)), "{error}");

    clone.publish();
    clone.commit("fix: Mend even more");
    let error = check_tag(clone.path(), "v0.2.0").unwrap_err();
    assert!(matches!(error, TagError::OtherCommit(_)), "{error}");
}

#[test]
fn a_release_without_notes_is_refused() {
    let clone = Clone::ready_for("0.2.0");
    clone.tag("v0.2.0");
    fs::write(clone.path().join("docs/releases/0.2.0.md"), "\n").unwrap();

    let error = check_tag(clone.path(), "v0.2.0").unwrap_err();

    assert!(
        error.to_string().starts_with("docs/releases/0.2.0.md is missing"),
        "{error}"
    );
}
