use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;

use super::*;

const FOLDER: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents";

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(text)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl MakeWriter<'_> for Log {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

/// What a look at the scope logs above debug level.
fn logged(database: &mut Database, collector: &mut Collector, scope: Scope<'_>) -> Vec<String> {
    // Without one, a test on another thread that logs first would switch the line off for the whole process.
    let _ = tracing::subscriber::set_global_default(tracing_subscriber::fmt().with_writer(io::sink).finish());
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt().with_writer(log.clone()).finish();
    tracing::subscriber::with_default(subscriber, || database.look(collector, scope));
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    text.lines().map(str::to_owned).collect()
}

#[test]
fn a_failure_is_logged_again_only_once_it_had_passed() {
    for unreadable in [MAIN, SUBAGENT, SUBAGENT_METADATA, FOLDER] {
        let home = Home::with(MAIN, &conversation());
        home.write(SUBAGENT, text_of(&[Subagent.reply(3, "msg_sub", &text())]));
        home.write(SUBAGENT_METADATA, agent_metadata());
        let elsewhere = [home.path("projects/C--dev-hedge")];
        let mut database = home.database();
        let mut collector = database.collector();
        let mut warnings = |scope| {
            let lines = logged(&mut database, &mut collector, scope);
            assert!(
                lines
                    .iter()
                    .all(|line| !line.contains("5e550000") && !line.contains("orchard")),
                "{lines:?}"
            );
            lines.len()
        };

        for _ in 0..2 {
            let held = Unreadable::make(&home.path(unreadable));
            assert_eq!(warnings(Scope::Everything), 1, "{unreadable}");
            assert_eq!(warnings(Scope::Everything), 0, "{unreadable}");
            assert_eq!(warnings(Scope::Only(&elsewhere)), 0, "{unreadable}");
            assert_eq!(warnings(Scope::Everything), 0, "{unreadable}");
            drop(held);
            assert_eq!(warnings(Scope::Everything), 0, "{unreadable}");
            // Changed, because a file that was read before is only opened again for something new.
            if home.path(unreadable).is_file() {
                home.append(unreadable, "\n");
            }
        }
    }
}
