//! Runs `draft.sh` against a made-up GitHub.

#![allow(
    clippy::unwrap_used,
    reason = "clippy.toml allows it only in test functions, not in their helpers"
)]

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use tempfile::TempDir;

const TRIAL: &str = "trial-1234-1";
const TAG: &str = "v0.2.0";
const VERSION: &str = "0.2.0-preview.7+b5bcc5f";

/// Runs a script whose pauses take no time.
const WITHOUT_WAITING: &str = r#"sleep() { :; }; export -f sleep; exec bash "$0" "$@""#;

struct GitHub {
    folder: TempDir,
}

impl GitHub {
    fn new() -> Self {
        let github = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        for name in ["bin", "releases", "files", "notes"] {
            fs::create_dir(github.path(name)).unwrap();
        }
        let gh = github.path("bin/gh");
        fs::copy(source("tests/made-up-gh.sh"), &gh).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(gh, fs::Permissions::from_mode(0o755)).unwrap();
        }
        for name in ["SHA256SUMS", "install.sh"] {
            fs::write(github.path("files").join(name), name).unwrap();
        }
        github
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// For the next questions of a kind, and not after them.
    fn has_fault(&self, fault: &str, times: u32) {
        fs::write(self.path(fault), times.to_string()).unwrap();
    }

    fn write_notes(&self) {
        fs::write(self.path("notes/0.2.0.md"), "It has another name.\n").unwrap();
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(if cfg!(windows) {
            r"C:\Program Files\Git\bin\bash.exe"
        } else {
            "bash"
        });
        let folders = env::var_os("PATH").unwrap();
        let folders = [self.path("bin")].into_iter().chain(env::split_paths(&folders));
        command
            .args(["-c", WITHOUT_WAITING])
            .arg(source("draft.sh"))
            .args(arguments)
            .current_dir(self.folder.path())
            .env("PATH", env::join_paths(folders).unwrap())
            .env("GH_REPO", "made-up/lustrum")
            .env("MADE_UP_GITHUB", ".");
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }

    fn make(&self, name: &str) -> Output {
        self.run(&["make", name, VERSION, "files", "notes"])
    }

    fn release(&self, name: &str) -> PathBuf {
        self.path("releases").join(name)
    }

    fn detail(&self, name: &str, detail: &str) -> String {
        fs::read_to_string(self.release(name).join(detail)).unwrap()
    }
}

fn source(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(name)
}

#[track_caller]
fn assert_succeeded(output: &Output) {
    assert!(output.status.success(), "{output:?}");
}

#[track_caller]
fn assert_refused(output: &Output, reason: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains(reason), "{output:?}");
}

#[test]
fn a_trial_makes_a_draft_and_deletes_only_that() {
    let github = GitHub::new();
    let other = "trial-1233-1";
    assert_succeeded(&github.make(other));

    assert_succeeded(&github.run(&["check-unused", TRIAL]));
    assert_succeeded(&github.make(TRIAL));
    assert!(!github.release(TRIAL).join("published").exists());
    let title = format!("Trial of {VERSION}, which isn't a release\n");
    assert_eq!(github.detail(TRIAL, "title"), title);
    assert!(github.release(TRIAL).join("prerelease").exists());

    assert_succeeded(&github.run(&["delete", TRIAL]));
    assert!(!github.release(TRIAL).exists());
    assert!(github.release(other).exists());
    assert_succeeded(&github.run(&["delete", TRIAL]));
}

#[test]
fn a_release_has_its_own_notes_and_needs_its_tag() {
    let github = GitHub::new();
    assert_refused(&github.make(TAG), "0.2.0.md is missing");
    assert!(!github.release(TAG).exists());

    github.write_notes();
    assert_succeeded(&github.make(TAG));

    assert_eq!(github.detail(TAG, "notes"), "It has another name.\n");
    assert_eq!(github.detail(TAG, "title"), format!("Lustrum {VERSION}\n"));
    assert!(github.release(TAG).join("tag-was-verified").exists());
    assert!(!github.release(TAG).join("prerelease").exists());
}

#[test]
fn a_release_that_exists_is_noticed_and_a_published_one_never_deleted() {
    let github = GitHub::new();
    github.write_notes();
    assert_succeeded(&github.make(TAG));
    assert_refused(&github.run(&["check-unused", TAG]), "which is draft");

    fs::write(github.release(TAG).join("published"), "").unwrap();

    assert_refused(&github.run(&["check-unused", TAG]), "which is published");
    assert_refused(&github.run(&["delete", TAG]), "so it stays");
    assert!(github.release(TAG).exists());
}

#[test]
fn a_draft_with_other_files_is_noticed() {
    let github = GitHub::new();

    let mut make = github.command(&["make", TRIAL, VERSION, "files", "notes"]);
    let output = make.env("MADE_UP_DAMAGE", "yes").output().unwrap();

    assert_refused(&output, "doesn't have the files");
}

#[test]
fn a_failed_question_is_asked_again_and_not_taken_for_no_release() {
    let github = GitHub::new();
    assert_succeeded(&github.make(TRIAL));

    github.has_fault("list-fails", 2);
    assert_refused(&github.run(&["check-unused", TRIAL]), "which is draft");
    for task in ["check-unused", "delete"] {
        github.has_fault("list-fails", 99);
        assert_refused(&github.run(&[task, TRIAL]), "HTTP 502");
    }
    assert!(github.release(TRIAL).exists());
}

#[test]
fn a_draft_is_deleted_also_if_github_shows_it_late_or_fails_at_first() {
    let github = GitHub::new();
    for (fault, times) in [("list-is-late", 3), ("deletion-fails", 2), ("answer-is-lost", 1)] {
        assert_succeeded(&github.make(TRIAL));
        github.has_fault(fault, times);

        assert_succeeded(&github.run(&["delete", TRIAL]));

        assert!(!github.release(TRIAL).exists(), "{fault}");
        assert_eq!(fs::read_to_string(github.path(fault)).unwrap().trim(), "0", "{fault}");
    }

    assert_succeeded(&github.make(TRIAL));
    github.has_fault("deletion-fails", 99);
    assert_refused(&github.run(&["delete", TRIAL]), "can't be deleted");
}

#[test]
fn of_two_releases_with_the_same_name_none_is_deleted() {
    let github = GitHub::new();
    assert_succeeded(&github.make(TRIAL));
    let second = github.release("second");
    fs::create_dir(&second).unwrap();
    fs::write(second.join("tag"), TRIAL).unwrap();

    for task in ["check-unused", "delete"] {
        assert_refused(&github.run(&[task, TRIAL]), "more than one release");
    }
    assert!(github.release(TRIAL).exists() && second.exists());
}

#[test]
fn a_trial_says_which_notes_a_tag_would_lack() {
    let github = GitHub::new();
    let warning = "::warning::notes/0.2.0.md is missing or empty";
    let is_warned = |output: &Output| String::from_utf8_lossy(&output.stdout).contains(warning);

    let output = github.make("trial-1-1");
    assert_succeeded(&output);
    assert!(is_warned(&output), "{output:?}");
    assert!(github.detail("trial-1-1", "notes").contains("no notes"));

    fs::write(github.path("notes/0.2.0.md"), "\n").unwrap();
    assert!(is_warned(&github.make("trial-1-2")));
    assert_refused(&github.make(TAG), "0.2.0.md is missing");

    github.write_notes();
    let output = github.make("trial-1-3");
    assert_succeeded(&output);
    assert!(!is_warned(&output), "{output:?}");
    assert_eq!(github.detail("trial-1-3", "notes"), "It has another name.\n");
}
