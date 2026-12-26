use proptest::{collection::vec, prelude::*, sample::Index};

use super::*;
use crate::claude_code::tests::splitting::{any_record, any_request_record};

#[derive(Debug, Clone)]
struct Transcripts {
    /// In the order of [`FILES`].
    contents: Vec<String>,
    /// In the order of [`DESCRIBED`], with how much of each is there in the end.
    metadata: Vec<(String, Metadata)>,
    steps: Vec<Step>,
}

#[derive(Debug, Clone)]
struct Step {
    file: usize,
    /// How much of the file is there after this step, unless it already had more.
    cut: Index,
    /// Of the same file, unless there already was more.
    metadata: Metadata,
    is_restarted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Metadata {
    Missing,
    HalfWritten,
    Complete,
}

/// A subagent of the workflow run that the first file starts.
const WORKER: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/workflows/wf_1a2b-3c/\
                      agent-a1c2e3a4c5e6a7c8e.jsonl";

const FILES: [(&str, Writer); 5] = [
    (MAIN, Main),
    (SUBAGENT, Subagent),
    (WORKER, Subagent),
    ("projects/C--dev-hedge/5e550000-0000-4000-8000-000000000002.jsonl", Main),
    (CLIENT_REQUESTS, Main),
];

/// The files that have metadata.
const DESCRIBED: [usize; 2] = [1, 2];

/// Gives every message its own call.
fn with_own_call(record: String) -> String {
    (0..3).fold(record, |record, number| {
        if record.contains(&format!("msg_{number}")) {
            (0..4).fold(record, |record, call| {
                record.replace(&format!("toolu_{call}"), &format!("toolu_{number}"))
            })
        } else {
            record
        }
    })
}

/// IDs belong to one file, and only main threads start others, as in real transcripts.
fn any_content(file: usize) -> impl Strategy<Value = String> {
    let (path, writer) = FILES[file];
    let record = if path == CLIENT_REQUESTS {
        any_request_record().boxed()
    } else {
        any_record(writer).boxed()
    };
    let records = (vec(record, 0..12), any::<Index>());
    (records, any::<bool>()).prop_map(move |((records, start), is_complete)| {
        let mut records: Vec<_> = records.into_iter().map(with_own_call).collect();
        if file == 0 {
            let start = start.index(records.len() + 1);
            let call = tool_use("toolu_9", "Workflow", "{}");
            let started = [
                writer.reply(5, "msg_9", &call),
                writer.spawn_result(6, "p1", "toolu_9", &workflow("wf_1")),
            ];
            records.splice(start..start, started);
        }
        let mut text = text_of(&records)
            .replace("msg_", &format!("msg_{file}_"))
            .replace("toolu_", &format!("toolu_{file}_"))
            .replace("00000000-0000-", &format!("0000000{file}-0000-"));
        text = if file == 0 {
            text.replace("wf_1", RUN)
        } else {
            text.replace(OTHER_AGENT, &format!("a{file}"))
        };
        if !is_complete {
            text.pop();
        }
        text
    })
}

fn any_metadata() -> impl Strategy<Value = Metadata> {
    prop::sample::select(vec![Metadata::Missing, Metadata::HalfWritten, Metadata::Complete])
}

fn write_metadata(home: &Home, file: usize, text: &str, metadata: Metadata) {
    let (path, _) = FILES[file];
    let path = transcript::metadata_of(path);
    match metadata {
        Metadata::Missing => {}
        Metadata::HalfWritten => home.write(&path, &text[..text.len() / 2]),
        Metadata::Complete => home.write(&path, text),
    }
}

fn any_transcripts() -> impl Strategy<Value = Transcripts> {
    let contents: Vec<_> = (0..FILES.len()).map(any_content).collect();
    // One names a call that sorts before that of the run, so a wrong link to the run's call would stay.
    let own_call = nested_agent_metadata().but("toolu_nested", "toolu_");
    let texts = prop::sample::select(vec![agent_metadata(), workflow_metadata(), own_call]);
    let metadata = vec((texts, any_metadata()), DESCRIBED.len());
    let step = (0..FILES.len(), any::<Index>(), any_metadata(), any::<bool>()).prop_map(
        |(file, cut, metadata, is_restarted)| Step {
            file,
            cut,
            metadata,
            is_restarted,
        },
    );
    (contents, metadata, vec(step, 0..10)).prop_map(|(contents, metadata, steps)| Transcripts {
        contents,
        metadata,
        steps,
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn reading_in_any_number_of_steps_stores_the_same_facts(transcripts in any_transcripts()) {
        let home = Home::new();
        let mut database = home.database();
        let mut collector = database.collector();
        let mut lengths = vec![None; FILES.len()];
        let mut described = [Metadata::Missing; DESCRIBED.len()];
        for step in &transcripts.steps {
            let content = &transcripts.contents[step.file];
            let (path, _) = FILES[step.file];
            let length = step.cut.index(content.len() + 1);
            let known = lengths[step.file].unwrap_or(0);
            if lengths[step.file].is_none() {
                home.write(path, "");
            }
            home.append(path, &content.as_bytes()[known..length.max(known)]);
            lengths[step.file] = Some(length.max(known));
            if let Some(index) = DESCRIBED.iter().position(|file| *file == step.file) {
                described[index] = step.metadata.max(described[index]);
                write_metadata(&home, step.file, &transcripts.metadata[index].0, described[index]);
            }
            if step.is_restarted {
                collector = database.collector();
            }
            let look = database.look(&mut collector, Scope::Everything);
            prop_assert_eq!(look.failures, []);
        }
        for ((path, _), content) in FILES.iter().zip(&transcripts.contents) {
            home.write(path, content);
        }
        for ((file, (text, metadata)), known) in DESCRIBED.iter().zip(&transcripts.metadata).zip(described) {
            write_metadata(&home, *file, text, known.max(*metadata));
        }
        database.look(&mut collector, Scope::Everything);

        prop_assert!(database.items().iter().all(|item| item.reading == 1));
        prop_assert_eq!(database.facts(), home.facts_when_imported_at_once());

        let before = database.contents();
        prop_assert!(database.import().read.is_empty());
        let mut collector = database.collector();
        collector.read_again(..);
        prop_assert_eq!(database.look(&mut collector, Scope::Everything).read.len(), FILES.len());
        prop_assert_eq!(database.contents(), before);
    }
}
