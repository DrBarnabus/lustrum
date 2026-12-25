mod changes;
mod database;
mod failing;
mod finding;
mod first_import;
mod runs;
mod splitting;

use std::{
    convert::Infallible,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use lustrum_model::{SourceMode, SourceState};
use lustrum_store::{Store, WriteError};
use tempfile::TempDir;

use super::*;
use crate::claude_code::tests::fixtures::*;

pub const MAIN: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001.jsonl";
pub const SUBAGENT: &str =
    "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/agent-a0b1c2d3e4f5a6b7c.jsonl";
pub const SUBAGENT_METADATA: &str =
    "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/agent-a0b1c2d3e4f5a6b7c.meta.json";
const RUN: &str = "wf_1a2b-3c";
const IN_RUN: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/workflows/wf_1a2b-3c/\
                      agent-a0b1c2d3e4f5a6b7c.jsonl";
const IN_RUN_METADATA: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/subagents/workflows/\
                               wf_1a2b-3c/agent-a0b1c2d3e4f5a6b7c.meta.json";

/// A made-up `~/.claude`, and a database to import it into.
pub struct Home {
    folder: TempDir,
}

pub fn text_of(lines: &[String]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

impl Home {
    pub fn new() -> Self {
        let home = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(home.path("projects")).unwrap();
        home
    }

    pub fn with(path: &str, lines: &[String]) -> Self {
        let home = Self::new();
        home.write(path, text_of(lines));
        home
    }

    pub fn root(&self) -> PathBuf {
        self.folder.path().join("claude")
    }

    pub fn path(&self, path: &str) -> PathBuf {
        let mut full = self.root();
        full.extend(path.split('/'));
        full
    }

    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub fn append(&self, path: &str, content: impl AsRef<[u8]>) {
        let mut file = OpenOptions::new().append(true).open(self.path(path)).unwrap();
        file.write_all(content.as_ref()).unwrap();
    }

    pub fn remove(&self, path: &str) {
        let path = self.path(path);
        if path.is_dir() {
            fs::remove_dir_all(path).unwrap();
        } else {
            fs::remove_file(path).unwrap();
        }
    }

    /// Changes the modified time and nothing else.
    pub fn touch(&self, path: &str, hours_ago: u64) {
        let file = File::options().write(true).open(self.path(path)).unwrap();
        file.set_modified(hours_before_now(hours_ago)).unwrap();
    }

    pub fn source(&self) -> Source {
        Source {
            name: "home".to_owned(),
            path: self.root().to_str().unwrap().to_owned(),
            agent_type: "claude-code".to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        }
    }

    pub fn database(&self) -> Database {
        self.database_named("lustrum.db")
    }

    fn database_named(&self, name: &str) -> Database {
        let path = self.folder.path().join(name);
        let mut store = Store::open(&path).unwrap();
        store.register_source(&self.source()).unwrap();
        Database {
            source: self.source(),
            store,
            path,
        }
    }

    /// What importing the files as they are now into an empty database gives.
    pub fn facts_when_imported_at_once(&self) -> Vec<String> {
        let mut database = self.database_named("at-once.db");
        assert_eq!(database.items(), [], "only once for each home");
        database.import();
        database.facts()
    }
}

fn hours_before_now(hours: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(hours * 60 * 60)
}

fn milliseconds(time: SystemTime) -> Timestamp {
    jiff::Timestamp::try_from(time).unwrap().as_millisecond()
}

pub struct Database {
    source: Source,
    store: Store,
    path: PathBuf,
}

/// What one look handed over.
#[derive(Debug, Default)]
pub struct Look {
    read: Vec<Item>,
    gone: Vec<String>,
    failures: Vec<Failure>,
}

impl Look {
    fn is_empty(&self) -> bool {
        self.read.is_empty() && self.gone.is_empty() && self.failures.is_empty()
    }

    fn names(&self) -> Vec<&str> {
        let mut names: Vec<_> = self.read.iter().map(|item| item.batch.item.as_str()).collect();
        names.sort_unstable();
        names
    }

    fn only(&self) -> &Item {
        assert_eq!(self.read.len(), 1, "{:?}", self.names());
        &self.read[0]
    }

    fn messages(&self) -> Vec<&str> {
        let messages = self.read.iter().flat_map(|item| &item.batch.messages);
        messages.map(|message| message.id.as_str()).collect()
    }
}

impl Database {
    pub fn items(&self) -> Vec<SourceItem> {
        self.store.source_items(&self.source.name).unwrap()
    }

    /// Knows only what is stored, as after a restart.
    fn collector(&self) -> Collector {
        Collector::new(&self.source, self.items())
    }

    pub fn store(&mut self, collected: &Collected) -> Result<(), WriteError> {
        match collected {
            Collected::Read(items) => self.store.apply_all(items.iter().map(|item| &item.batch)),
            Collected::Gone(names) => names
                .iter()
                .try_for_each(|name| self.store.mark_expired(&self.source.name, name)),
        }
    }

    fn look(&mut self, collector: &mut Collector, scope: Scope<'_>) -> Look {
        let mut look = Look::default();
        look.failures = collector
            .collect(scope, |collected| {
                self.store(&collected).unwrap();
                match collected {
                    Collected::Read(items) => look.read.extend(items),
                    Collected::Gone(names) => look.gone.extend(names),
                }
                Ok::<_, Infallible>(())
            })
            .unwrap();
        look
    }

    pub fn import(&mut self) -> Look {
        self.look(&mut self.collector(), Scope::Everything)
    }

    fn reading(&self, item: &str) -> u32 {
        self.item(item).reading
    }

    fn item(&self, item: &str) -> SourceItem {
        self.store.source_item(&self.source.name, item).unwrap().unwrap()
    }

    fn contents(&self) -> Vec<String> {
        database::contents(&self.path)
    }

    pub fn facts(&self) -> Vec<String> {
        database::facts(&self.path)
    }

    fn text(&self, query: &str) -> Option<String> {
        let connection = rusqlite::Connection::open(&self.path).unwrap();
        connection.query_row(query, [], |row| row.get(0)).unwrap()
    }

    /// The parent of the only linked subagent, which is empty for the main thread, and the call that spawned it.
    fn link(&self) -> Option<(String, String)> {
        let text = self.text(
            "SELECT max(parent.external_id || ' ' || tool_call.external_id) FROM thread
             JOIN thread AS parent ON parent.id = thread.parent_thread_id
             JOIN tool_call ON tool_call.id = thread.spawning_tool_call_id",
        )?;
        let (parent, call) = text.split_once(' ').unwrap();
        Some((parent.to_owned(), call.to_owned()))
    }
}

/// Stops other programs from reading a file or folder for as long as it is held.
pub struct Unreadable {
    #[cfg(windows)]
    _file: File,
    #[cfg(unix)]
    path: PathBuf,
    #[cfg(unix)]
    permissions: fs::Permissions,
}

impl Unreadable {
    #[cfg(windows)]
    pub fn make(path: &Path) -> Self {
        use std::os::windows::fs::OpenOptionsExt;

        /// Without it, Windows refuses to open a folder.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

        Self {
            _file: OpenOptions::new()
                .read(true)
                .share_mode(0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
                .unwrap(),
        }
    }

    #[cfg(unix)]
    pub fn make(path: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;

        let permissions = fs::metadata(path).unwrap().permissions();
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        Self {
            path: path.to_owned(),
            permissions,
        }
    }
}

#[cfg(unix)]
impl Drop for Unreadable {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, self.permissions.clone());
    }
}

/// A conversation of two turns, longer than the ends that are compared.
fn conversation() -> Vec<String> {
    let mut lines = vec![Main.prompt(1, "p1")];
    for second in 2..8 {
        lines.push(Main.reply(second, &format!("msg_{second}"), &text()));
    }
    lines.push(Main.prompt(10, "p2"));
    lines.push(Main.reply(11, "msg_11", &tool_use("toolu_1", "Bash", &shell_input())));
    lines.push(Main.shell_result(12, "p2", "toolu_1"));
    lines.push(title("Pears"));
    lines.push(cost_state());
    lines
}
