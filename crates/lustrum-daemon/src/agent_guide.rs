//! The copy of the guide in the configuration folder, where agents can read it without running a program.

use std::{
    fs::File,
    io::{self, ErrorKind, Read},
    path::Path,
};

use lustrum_guide::GUIDE;
use lustrum_log::create_private_folder;

use crate::platform;

const FILE_NAME: &str = "AGENTS.md";

/// It is how a later version and the uninstall scripts know Lustrum's own file, so it must stay as it is.
const OWN_FIRST_LINE: &str = "<!-- Lustrum writes this file at every start, so changes to it are lost. -->";

/// Some editors add one.
const BYTE_ORDER_MARK: &[u8] = b"\xef\xbb\xbf";

enum Found {
    Current,
    Outdated,
    SomebodyElses,
}

/// Writes the guide of this version as `AGENTS.md`, unless somebody else has a file of that name there. Whatever goes
/// wrong is only logged, because nothing else depends on the file.
pub fn write_agent_guide(config_folder: &Path) {
    let file = config_folder.join(FILE_NAME);
    match write(config_folder, &file) {
        Ok(true) => {}
        Ok(false) => {
            tracing::warn!(
                "the configuration folder has an {FILE_NAME} that Lustrum didn't write, so the agent guide isn't \
                 written there"
            );
            tracing::debug!(file = %file.display(), "this file was left as it is");
        }
        Err(error) => {
            tracing::warn!("the agent guide can't be written to the configuration folder: {error}");
            tracing::debug!(file = %file.display(), "this file couldn't be written");
        }
    }
}

/// `false` if the file is somebody else's.
fn write(folder: &Path, file: &Path) -> io::Result<bool> {
    let guide = own_copy();
    match found(file, &guide)? {
        Found::Current => {}
        Found::Outdated => {
            create_private_folder(folder)?;
            platform::replace_file(file, &guide)?;
        }
        Found::SomebodyElses => return Ok(false),
    }
    Ok(true)
}

fn own_copy() -> String {
    format!("{OWN_FIRST_LINE}\n{GUIDE}")
}

/// Whatever its line ends with.
fn has_own_first_line(content: &[u8]) -> bool {
    let content = content.strip_prefix(BYTE_ORDER_MARK).unwrap_or(content);
    let first = content.split(|byte| *byte == b'\n').next().unwrap_or_default();
    first.strip_suffix(b"\r").unwrap_or(first) == OWN_FIRST_LINE.as_bytes()
}

/// A missing file is as outdated as an old one.
fn found(file: &Path, guide: &str) -> io::Result<Found> {
    let metadata = match file.symlink_metadata() {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Found::Outdated),
        metadata => metadata?,
    };
    // Opening a pipe would wait for whoever writes to it, and replacing a link would lose it.
    if !metadata.is_file() {
        return Ok(Found::SomebodyElses);
    }
    let mut content = Vec::new();
    File::open(file)?
        .take(guide.len() as u64 + 1)
        .read_to_end(&mut content)?;
    Ok(if content == guide.as_bytes() {
        Found::Current
    } else if has_own_first_line(&content) {
        Found::Outdated
    } else {
        Found::SomebodyElses
    })
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{Duration, SystemTime},
    };

    use tempfile::TempDir;

    use super::*;
    use crate::captured_log::CapturedLog;

    fn written(folder: &Path) -> String {
        let log = CapturedLog::default();
        log.during(|| write_agent_guide(folder));
        log.text()
    }

    fn guide_in(folder: &TempDir) -> String {
        fs::read_to_string(folder.path().join(FILE_NAME)).unwrap()
    }

    #[test]
    fn the_guide_is_written_under_a_line_that_says_who_writes_it() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("config");

        assert_eq!(written(&config), "");

        let text = fs::read_to_string(config.join(FILE_NAME)).unwrap();
        assert_eq!(text, own_copy());
        assert_eq!(fs::read_dir(config).unwrap().count(), 1);
    }

    #[test]
    fn a_guide_that_is_current_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        written(folder.path());
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let file = File::options().write(true).open(folder.path().join(FILE_NAME)).unwrap();
        file.set_modified(long_ago).unwrap();
        drop(file);

        assert_eq!(written(folder.path()), "");

        let metadata = folder.path().join(FILE_NAME).metadata().unwrap();
        assert_eq!(metadata.modified().unwrap(), long_ago);
    }

    #[test]
    fn an_outdated_guide_is_replaced() {
        let folder = tempfile::tempdir().unwrap();
        for outdated in [
            OWN_FIRST_LINE.to_owned(),
            format!("{OWN_FIRST_LINE}\nold\n"),
            format!("{}one more line\n", own_copy()),
            own_copy().replace('\n', "\r\n"),
            format!("\u{feff}{}", own_copy()),
        ] {
            fs::write(folder.path().join(FILE_NAME), &outdated).unwrap();

            assert_eq!(written(folder.path()), "");

            assert_eq!(guide_in(&folder), own_copy(), "{outdated:?}");
        }
    }

    #[test]
    fn a_file_by_somebody_else_stays_and_only_debug_logs_name_it() {
        let folder = tempfile::Builder::new().prefix("orchard").tempdir().unwrap();
        let longer = format!("{OWN_FIRST_LINE} But this is mine.\n");
        for theirs in ["# My own notes\n", "", &longer] {
            fs::write(folder.path().join(FILE_NAME), theirs).unwrap();

            let log = written(folder.path());

            assert_eq!(guide_in(&folder), theirs);
            let warnings: Vec<_> = log.lines().filter(|line| line.contains("WARN")).collect();
            assert!(
                matches!(warnings.as_slice(), [warning] if warning.contains("didn't write")),
                "{log}"
            );
            assert!(warnings.iter().all(|warning| !warning.contains("orchard")), "{log}");
        }
    }

    #[test]
    fn a_file_beside_the_guide_that_is_somebody_elses_stays() {
        let folder = tempfile::tempdir().unwrap();
        let theirs = folder.path().join("AGENTS.md.new");
        fs::write(&theirs, "theirs").unwrap();

        assert_eq!(written(folder.path()), "");

        assert_eq!(fs::read_to_string(theirs).unwrap(), "theirs");
    }

    #[test]
    fn the_uninstall_scripts_know_the_guide_by_the_same_line() {
        let shell = include_str!("../../../scripts/uninstall.sh");
        let powershell = include_str!("../../../scripts/uninstall.ps1");

        assert!(shell.contains(&format!("\nguide_line='{OWN_FIRST_LINE}'\n")));
        assert!(powershell.contains(&format!("\n    $guideLine = '{OWN_FIRST_LINE}'\n")));
    }

    #[test]
    fn a_file_that_cannot_be_looked_at_is_not_taken_for_a_missing_one() {
        // No system can look for a name with this character.
        assert!(found(Path::new("made\0up"), GUIDE).is_err());
    }

    #[test]
    fn a_folder_of_that_name_is_somebody_elses() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join(FILE_NAME)).unwrap();

        assert!(written(folder.path()).contains("didn't write"));

        assert!(folder.path().join(FILE_NAME).is_dir());
    }

    #[test]
    fn a_folder_that_cannot_be_written_gives_a_warning_without_its_path() {
        let folder = tempfile::tempdir().unwrap();
        let in_the_way = folder.path().join("orchard");
        fs::write(&in_the_way, "not a folder").unwrap();

        let log = written(&in_the_way);

        assert!(log.contains("WARN") && log.contains("can't be written"), "{log}");
        assert!(!log.contains("orchard"), "{log}");
        assert_eq!(fs::read_to_string(in_the_way).unwrap(), "not a folder");
    }
}
