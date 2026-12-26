#[allow(dead_code)]
#[path = "../../../../crates/lustrum-collect/src/claude_code/tests/fixtures.rs"]
mod fixtures;
#[path = "../../../../crates/lustrum-collect/src/claude_code/collector/tests/unreadable.rs"]
mod unreadable;

use std::{
    collections::BTreeMap,
    env,
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
    thread,
    time::SystemTime,
};

use tempfile::TempDir;

use super::*;
use fixtures::{AGENT, Main, SESSION, Subagent, agent_metadata, shell_input, text, tool_use};
use steps::Amount;
use unreadable::Unreadable;

const FILES: usize = 6;
const EVENTS: u32 = 3 * FILES as u32;

/// A made-up Claude Code folder whose name needs escaping, and somewhere to import it to.
struct Folders {
    folder: TempDir,
    claude: PathBuf,
    project: PathBuf,
}

impl Folders {
    /// The higher the number of a session, the more recent it is. The first has a subagent.
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let claude = folder.path().join("sam's claude");
        let project = claude.join("projects").join("C--dev-orchard");
        let folders = Self {
            folder,
            claude,
            project,
        };
        let subagents = folders.project.join("0").join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        fs::write(folders.claude.join("history.jsonl"), "{}\n").unwrap();
        fs::write(subagents.join(format!("agent-{AGENT}.meta.json")), agent_metadata()).unwrap();
        folders.write(&subagents.join(format!("agent-{AGENT}.jsonl")), "agent", Subagent, 0);
        for session in 0..FILES - 1 {
            folders.write(
                &folders.session(session),
                &session.to_string(),
                Main,
                session as u64 + 1,
            );
        }
        folders
    }

    fn session(&self, number: usize) -> PathBuf {
        self.project.join(format!("{number}.jsonl"))
    }

    fn write(&self, path: &Path, name: &str, writer: fixtures::Writer, hours: u64) {
        let call = tool_use(&format!("toolu_{name}"), "Bash", &shell_input());
        let lines = [
            writer.prompt(1, &format!("p_{name}")),
            writer.reply(2, &format!("msg_{name}_1"), &call),
            writer.reply(3, &format!("msg_{name}_2"), &text()),
        ];
        let lines = lines.map(|line| line.replace(SESSION, name) + "\n").concat();
        fs::write(path, lines).unwrap();
        let modified_at = SystemTime::now() - Duration::from_hours(100 - hours);
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(modified_at).unwrap();
    }

    fn append(&self, session: usize, text: &str) {
        let mut file = OpenOptions::new().append(true).open(self.session(session)).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn source(&self) -> Source {
        source_at(Some(&self.claude), self.folder.path()).unwrap()
    }

    fn scratch(&self) -> PathBuf {
        let scratch = self.folder.path().join("scratch");
        fs::create_dir_all(&scratch).unwrap();
        scratch
    }

    fn contents(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut folders = vec![self.claude.clone()];
        let mut contents = BTreeMap::new();
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    contents.insert(path.clone(), fs::read(path).unwrap());
                }
            }
        }
        contents
    }
}

/// Built together with the tests of the whole workspace. Where the tests themselves are is up to Cargo.
fn lustrumd() -> PathBuf {
    let test = env::current_exe().unwrap();
    let mut programs = test.ancestors().map(|folder| Programs(folder.to_owned()).lustrumd());
    programs
        .find(|program| program.exists())
        .expect("lustrumd isn't built. Test the whole workspace")
}

#[test]
fn every_transcript_is_found_the_newest_first() {
    let folders = Folders::new();

    let transcripts = Transcripts::find(&folders.source(), &Interruption::default()).unwrap();

    let items = transcripts.all().iter().map(|transcript| transcript.item.as_str());
    let sessions = (0..FILES - 1).rev();
    let mut expected: Vec<_> = sessions
        .map(|session| format!("projects/C--dev-orchard/{session}.jsonl"))
        .collect();
    expected.push(format!("projects/C--dev-orchard/0/subagents/agent-{AGENT}.jsonl"));
    assert_eq!(items.collect::<Vec<_>>(), expected);
}

#[test]
fn a_folder_without_transcripts_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let source = source_at(Some(folder.path()), folder.path()).unwrap();

    assert!(matches!(
        Transcripts::find(&source, &Interruption::default()),
        Err(Error::Unexpected(_))
    ));
}

#[test]
fn only_what_a_file_held_at_first_is_read() {
    let folders = Folders::new();
    let interruption = Interruption::default();
    let transcripts = Transcripts::find(&folders.source(), &interruption).unwrap();
    let size = transcripts.size();

    folders.append(1, "more\n");
    let amount = steps::read_all(&transcripts, &interruption).unwrap();
    assert_eq!(amount, Amount { read: size, gone: 0 });

    let gone = fs::metadata(folders.session(0)).unwrap().len();
    fs::remove_file(folders.session(0)).unwrap();
    let amount = steps::read_all(&transcripts, &interruption).unwrap();
    assert_eq!(
        amount,
        Amount {
            read: size - gone,
            gone
        }
    );
    steps::read(&transcripts, &interruption).unwrap();

    fs::write(folders.session(1), "less\n").unwrap();
    assert!(matches!(
        steps::read(&transcripts, &interruption),
        Err(Error::Unexpected(_))
    ));
}

#[test]
fn only_files_that_are_still_there_can_be_refused_to_be_dropped_from_the_cache() {
    let folders = Folders::new();
    let transcripts = Transcripts::find(&folders.source(), &Interruption::default()).unwrap();
    fs::remove_dir_all(folders.project.join("0")).unwrap();

    if CAN_DROP_FROM_CACHE {
        assert_eq!(transcripts.drop_from_cache().unwrap(), 0);
        let _unreadable = Unreadable::make(&folders.session(1));
        assert_eq!(transcripts.drop_from_cache().unwrap(), 1);
    }
}

#[test]
fn only_what_was_written_counts_as_added() {
    let folders = Folders::new();
    let interruption = Interruption::default();
    let earlier = Transcripts::find(&folders.source(), &interruption).unwrap();
    assert_eq!(earlier.added_since(&earlier), 0);

    folders.append(1, "more\n");
    fs::remove_file(folders.session(2)).unwrap();
    fs::write(folders.session(FILES), "new\n").unwrap();

    let later = Transcripts::find(&folders.source(), &interruption).unwrap();
    assert_eq!(later.added_since(&earlier), 9);
}

#[test]
fn a_transcript_that_can_not_be_read_is_an_error_that_does_not_name_it() {
    let folders = Folders::new();
    let _unreadable = Unreadable::make(&folders.session(1));

    let Err(error) = Transcripts::find(&folders.source(), &Interruption::default()) else {
        panic!("it was left out silently");
    };

    assert!(matches!(error, Error::Unreadable(1)), "{error}");
}

#[test]
fn an_interrupted_run_stops_lustrumd_and_leaves_nothing_behind() {
    let folders = Folders::new();
    let path = folders.scratch();
    let interruption = Interruption::default();
    let (interrupted, database) = (interruption.clone(), path.join("home").join("data").join("lustrum.db"));
    thread::spawn(move || {
        while !database.exists() {
            thread::sleep(Duration::from_millis(1));
        }
        interrupted.interrupt();
    });

    let scratch = Scratch::new(path.clone()).unwrap();
    let result = measure_all(&lustrumd(), &scratch, Some(&folders.claude), 1_000, &interruption);
    drop(scratch);

    assert!(matches!(result, Err(Error::Interrupted)));
    assert!(!path.exists());
}

#[test]
fn a_database_that_can_not_be_opened_is_not_named() {
    let folder = tempfile::tempdir().unwrap();
    let name = folder.path().file_name().unwrap().to_str().unwrap();
    let missing = whole::open(&folder.path().join("lustrum.db")).unwrap_err();
    let not_a_file = Error::from(lustrum_store::Store::open(folder.path()).unwrap_err());

    for error in [missing, not_a_file] {
        let messages = error.messages().concat();
        assert!(messages.contains("Error code "), "{messages}");
        assert!(!messages.contains(name), "{messages}");
    }
}

#[test]
fn a_sample_stores_everything_and_leaves_the_folder_as_it_was() {
    let folders = Folders::new();
    let source = folders.source();
    let before = folders.contents();
    let transcripts = Transcripts::find(&source, &Interruption::default()).unwrap();

    let sample = measure(
        &lustrumd(),
        &folders.scratch(),
        &source,
        &transcripts,
        &Interruption::default(),
    )
    .unwrap();

    assert_eq!(sample.files, FILES);
    assert_eq!(sample.bytes, transcripts.size());
    assert_eq!(sample.from_memory.events, EVENTS);
    assert_eq!(sample.from_disk.is_some(), CAN_DROP_FROM_CACHE);
    assert!(
        sample
            .from_disk
            .is_none_or(|from_disk| from_disk.whole.events == EVENTS)
    );
    assert!(sample.storing.commits <= sample.storing.step.time);
    assert_eq!(folders.contents(), before);
}

#[test]
fn a_transcript_that_is_deleted_or_grows_does_not_keep_an_import_from_ending() {
    let folders = Folders::new();
    let source = folders.source();
    let transcripts = Transcripts::find(&source, &Interruption::default()).unwrap();
    fs::remove_file(folders.session(0)).unwrap();
    folders.append(1, "{\"type\":\"unfinished");

    let whole = whole::import(
        &lustrumd(),
        &folders.scratch().join("home"),
        &source,
        &transcripts,
        &Interruption::default(),
    )
    .unwrap();

    assert_eq!(whole.events, EVENTS - 3);
}
