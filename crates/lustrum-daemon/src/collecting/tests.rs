mod prices;
mod updates;

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
};

use fixtures::*;
use lustrum_download::DownloadError;
use lustrum_model::{
    DateRange, LiveUpdate, ReindexRequest, ServiceStatus, SessionRequest, SourceMode, SourceStatus,
    StoringFailureReason, WaitingReason,
};
use lustrum_protocol::{Client, Home};
use rusqlite::{Connection, types::FromSql};
use tempfile::TempDir;
use unreadable::Unreadable;

use super::*;
use crate::{
    Claim, Environment, Limits, UnknownKey, Warning,
    captured_log::CapturedLog,
    reindex,
    same_folder::tests::HANGING,
    server::{Known, LiveFeed},
};

#[allow(dead_code)]
#[path = "../../../lustrum-collect/src/claude_code/tests/fixtures.rs"]
mod fixtures;
#[path = "../../../lustrum-collect/src/claude_code/collector/tests/unreadable.rs"]
mod unreadable;

/// Only a broken test waits for this long.
const PATIENCE: Duration = Duration::from_secs(60);

const MAIN: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001.jsonl";
const OTHER_MAIN: &str = "projects/C--dev-hedge/5e550000-0000-4000-8000-000000000002.jsonl";
const MESSAGES: &str = "SELECT coalesce(group_concat(external_id, ' '), '')
                        FROM (SELECT external_id FROM message ORDER BY external_id)";
const READ_IN: &str = "SELECT coalesce(group_concat(place, ' '), '') FROM (
                           SELECT source.name || ':' || substr(source_item.name, 17, 5) AS place
                           FROM source_item JOIN source ON source.id = source_id WHERE NOT expired ORDER BY place)";
const COSTS: &str = "SELECT coalesce(group_concat(cost, ' '), '') FROM (
                         SELECT coalesce(cost_nanodollars, 'none') AS cost
                         FROM model_call JOIN message ON message.id = message_id ORDER BY external_id)";

/// Everything that `lustrumd` does, but in this process, and quicker to notice changes to its configuration.
struct Service {
    folder: TempDir,
    status: Arc<StatusBoard>,
    changes: Arc<ChangeFeed>,
    live: Arc<LiveFeed>,
    rereader: Rereader,
    syncer: Syncer,
    stopper: Stopper,
    /// What the thread that collects has logged.
    log: CapturedLog,
    collecting: Option<JoinHandle<Result<(), CollectError>>>,
}

fn new_folder(config: &str) -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("config.toml"), config).unwrap();
    folder
}

impl Service {
    /// Nothing can be downloaded.
    fn start(folder: TempDir) -> Self {
        Self::start_with(folder, PriceList::made_up(|| Err(DownloadError::Unreachable)))
    }

    /// Newer releases are never looked for.
    fn start_with(folder: TempDir, price_list: PriceList) -> Self {
        Self::start_as(folder, price_list, None)
    }

    fn start_as(folder: TempDir, price_list: PriceList, releases: Option<Releases>) -> Self {
        let environment = Environment {
            home: Home {
                lustrum: Some(folder.path().to_owned()),
                user: None,
            },
            claude_config_dir: Some(folder.path().join("nowhere")),
            ..Environment::default()
        };
        let claim = Claim::take(&environment).unwrap();
        let config = Config::read(&claim.folders.config_file(), &claim.folders.default_source).unwrap();
        let mut daemon = Daemon::start(claim, "nowhere".into(), Limits::default()).unwrap();
        let inbox = Inbox::default();
        daemon.listen(&config, &inbox).unwrap();
        let log = CapturedLog::default();
        let logging = log.clone();
        Self {
            folder,
            status: Arc::clone(&daemon.status),
            changes: Arc::clone(&daemon.changes),
            live: Arc::clone(&daemon.live),
            rereader: inbox.rereader(),
            syncer: inbox.syncer(),
            stopper: inbox.stopper(),
            log,
            collecting: Some(thread::spawn(move || {
                logging.during(|| daemon.collect_with(&config, inbox, price_list, releases))
            })),
        }
    }

    /// With one message in each of these sources, which are all configured.
    fn with(names: &[&str]) -> Self {
        let service = Self::start(new_folder("source = []"));
        for name in names {
            service.write(name, MAIN, &reply(1, &format!("msg_{name}")));
        }
        service.configure(&names.iter().map(|name| service.entry(name, name)).collect::<String>());
        service.wait_until("they are followed", |status| {
            status.sources.len() == names.len() && status.sources.iter().all(is_complete)
        });
        service
    }

    fn path(&self, source: &str, path: &str) -> PathBuf {
        let mut full = self.folder.path().join(source);
        full.extend(path.split('/'));
        full
    }

    fn write(&self, source: &str, path: &str, content: &str) {
        let path = self.path(source, path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// On Windows, whoever has just stopped following a folder, or is reading it, can still hold it for a moment.
    #[track_caller]
    fn rename(&self, from: &str, to: &str) {
        let [from, to] = [from, to].map(|folder| self.folder.path().join(folder));
        let started = Instant::now();
        while let Err(error) = fs::rename(&from, &to) {
            assert!(started.elapsed() < PATIENCE, "{error}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// In this very process, which is sure to be running.
    fn open_session(&self, source: &str, session: &str) {
        let open = OpenSession {
            process: std::process::id(),
            session,
            status: "busy",
            started_at: Timestamp::now().as_millisecond(),
            domain: "",
        };
        self.write(source, &open.path(), &open.json());
    }

    fn append(&self, source: &str, path: &str, content: &str) {
        let file = OpenOptions::new().append(true).open(self.path(source, path));
        file.unwrap().write_all(content.as_bytes()).unwrap();
    }

    fn entry(&self, name: &str, folder: &str) -> String {
        let path = self.folder.path().join(folder);
        format!("[[source]]\nname = '{name}'\npath = '{}'\n", path.display())
    }

    fn configure(&self, config: &str) {
        fs::write(self.folder.path().join("config.toml"), config).unwrap();
    }

    fn database(&self) -> Connection {
        Connection::open(self.folder.path().join("data").join("lustrum.db")).unwrap()
    }

    fn find<T: FromSql>(&self, query: &str) -> T {
        self.database().query_row(query, [], |row| row.get(0)).unwrap()
    }

    #[track_caller]
    fn wait_for<T: FromSql + PartialEq + std::fmt::Debug>(&self, query: &str, expected: &T) {
        let started = Instant::now();
        loop {
            let found: T = self.find(query);
            if found == *expected {
                return;
            }
            assert!(started.elapsed() < PATIENCE, "{found:?} isn't {expected:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    fn wait_until(&self, what: &str, is_awaited: impl Fn(&ServiceStatus) -> bool) -> ServiceStatus {
        let started = Instant::now();
        loop {
            let status = self.status.describe();
            if is_awaited(&status) {
                return status;
            }
            assert!(started.elapsed() < PATIENCE, "still waiting: {what}: {status:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn client(&self) -> Client {
        Client::connect(&self.folder.path().join("state")).unwrap()
    }

    fn is_synced(&self, session: &str) -> Option<bool> {
        let request = SessionRequest {
            id: session.to_owned(),
            agent_type: None,
            sync: true,
        };
        let answer = self.client().session(request, None).unwrap().wait().unwrap();
        answer.value.is_synced
    }

    /// The sources that a sync doesn't vouch for yet.
    fn unsettled(&self) -> Vec<String> {
        let (syncing, _canceller) = self.syncer.sync(SESSION);
        match syncing.next(Instant::now() + PATIENCE).unwrap() {
            SyncNews::Begun { unsettled, .. } => unsettled.into_iter().collect(),
            other => panic!("{other:?}"),
        }
    }

    fn reindex(&self, source: Option<&str>) {
        let request = ReindexRequest {
            source: source.map(str::to_owned),
            dates: DateRange::default(),
            time_zone: "UTC".to_owned(),
        };
        reindex::begin(request, &self.status, &self.changes, &self.rereader).unwrap();
    }

    /// Fails if it doesn't stop soon, or leaves the database in any other state than a stop should.
    #[track_caller]
    fn stop(mut self) -> TempDir {
        self.stopper.stop();
        let collecting = self.collecting.take().unwrap();
        let started = Instant::now();
        while !collecting.is_finished() {
            assert!(started.elapsed() < PATIENCE, "it should stop");
            thread::sleep(Duration::from_millis(1));
        }
        collecting.join().unwrap().unwrap();
        let folder = std::mem::replace(&mut self.folder, tempfile::tempdir().unwrap());
        assert!(!folder.path().join("data").join("lustrum.db-wal").exists());
        folder
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stopper.stop();
        if let Some(collecting) = self.collecting.take()
            && !thread::panicking()
        {
            collecting.join().unwrap().unwrap();
        }
    }
}

fn is_complete(source: &SourceStatus) -> bool {
    source.up_to_date_since.is_some()
}

fn names(status: &ServiceStatus) -> Vec<&str> {
    status.sources.iter().map(|source| source.name.as_str()).collect()
}

fn reply(second: u32, message: &str) -> String {
    Main.reply(second, message, &text()) + "\n"
}

fn override_with(input: u32) -> String {
    format!(
        "[prices.models.claude-alder-9]\ninput = {input}\noutput = 25\ncache_read = 0.5\ncache_write_5m = 6.25\n\
         cache_write_1h = 10\nweb_search = 0.01\n"
    )
}

#[test]
fn sources_come_and_go_without_disturbing_the_others() {
    let service = Service::with(&["home", "away"]);
    let home = service.status.describe().sources[0].clone();

    service.configure(&service.entry("home", "home"));
    let status = service.wait_until("one is gone", |status| status.sources.len() == 1);
    assert_eq!(status.sources, std::slice::from_ref(&home));
    let log = service.log.text();
    assert!(
        log.contains(r#"no longer followed. What was stored from it is kept source="away""#),
        "{log}"
    );
    assert!(!log.contains("is configured differently"), "{log}");
    service.write("away", OTHER_MAIN, &reply(2, "msg_unseen"));
    service.append("home", MAIN, &reply(2, "msg_later"));
    service.wait_for(MESSAGES, &"msg_away msg_home msg_later".to_owned());

    service.configure(&(service.entry("away", "away") + &service.entry("home", "home")));
    service.wait_for(MESSAGES, &"msg_away msg_home msg_later msg_unseen".to_owned());
    let status = service.wait_until("both are followed", |status| status.sources.iter().all(is_complete));
    assert_eq!(names(&status), ["away", "home"]);
    assert_eq!(status.sources[1].up_to_date_since, home.up_to_date_since);

    service.configure("source = []");
    service.wait_until("none is left", |status| status.sources.is_empty());
    assert!(!service.status.is_importing());
    service.stop();
}

#[test]
fn files_expire_with_their_source_and_carry_on_when_it_is_added_again() {
    let service = Service::with(&["home", "away"]);
    let lines: String = (10..50).map(|second| reply(second, &format!("msg_{second}"))).collect();
    service.append("away", MAIN, &lines);
    service.wait_for("SELECT count(*) FROM message", &42);
    service.wait_for(READ_IN, &"away:orcha home:orcha".to_owned());
    let home = service.entry("home", "home");

    service.configure(&home);
    service.wait_for(READ_IN, &"home:orcha".to_owned());
    service.wait_until("status and database agree", |status| names(status) == ["home"]);
    // An edit that keeps the size and both ends only shows if the file is read from the start.
    let content = fs::read_to_string(service.path("away", MAIN)).unwrap();
    let content = content.replace("msg_30", "msg_xx") + &reply(50, "msg_new");
    service.write("away", MAIN, &content);

    service.configure(&(home + &service.entry("away", "away")));
    service.wait_for(READ_IN, &"away:orcha home:orcha".to_owned());
    service.wait_for("SELECT count(*) FROM message WHERE external_id = 'msg_new'", &1);
    assert_eq!(service.find::<i64>("SELECT count(*) FROM message"), 43);
    service.stop();
}

/// The source of the session is always followed, but in every round as another one.
#[test]
fn a_session_is_never_called_synced_wrongly_while_its_source_changes() {
    let service = Service::with(&["home", "away"]);
    let service = &service;
    let configs = [
        service.entry("home", "home"),
        service.entry("work", "home"),
        service.entry("work", "home") + "mode = 'poll'\n" + &service.entry("home", "away"),
        service.entry("home", "home") + &service.entry("work", "away"),
    ];
    // A sync says nothing about a source that never had the session before.
    service.configure(&configs[3]);
    service.wait_until("both names have the session", |status| {
        names(status) == ["home", "work"] && status.sources.iter().all(is_complete)
    });
    let client = service.client();
    let started = Instant::now();
    let (mut synced, mut second) = (0, 1);

    thread::scope(|scope| {
        let changing = scope.spawn(|| {
            for config in configs.iter().cycle().take(12) {
                service.configure(config);
                thread::sleep(Duration::from_millis(400));
            }
        });
        while !changing.is_finished() {
            second += 1;
            let message = format!("msg_line_{second}");
            service.append("home", MAIN, &reply(second % 3_000, &message));
            let request = SessionRequest {
                id: SESSION.to_owned(),
                agent_type: None,
                sync: true,
            };
            let asked = Instant::now();
            let session = client.session(request, None).unwrap().wait().unwrap().value;
            // A sync may take 2s.
            assert!(asked.elapsed() < Duration::from_secs(10), "{:?}", asked.elapsed());
            if session.is_synced == Some(true) {
                let messages: usize = session
                    .threads
                    .iter()
                    .map(|thread| thread.context_over_time.len())
                    .sum();
                // One each was in both folders from the beginning.
                assert_eq!(messages, second as usize + 1, "after {:?}", started.elapsed());
                synced += 1;
            }
        }
    });

    assert!(synced > 0);
}

#[test]
fn a_session_is_not_synced_while_a_source_that_is_back_has_not_been_looked_at() {
    let service = Service::with(&["home", "away"]);
    let [home, away] = ["home", "away"].map(|name| service.entry(name, name));
    service.configure(&away);
    service.wait_until("one is gone", |status| names(status) == ["away"]);
    service.append("home", MAIN, &reply(2, "msg_later"));
    service.rename("home", "aside");

    service.configure(&(home + &away));
    service.wait_until("it is out of reach", |status| {
        let mut sources = status.sources.iter();
        sources.any(|source| source.name == "home" && source.state == Some(SourceState::Offline))
    });
    assert_eq!(service.is_synced(SESSION), Some(false));

    service.rename("aside", "home");
    service.wait_until("both are followed", |status| status.sources.iter().all(is_complete));
    assert_eq!(service.is_synced(SESSION), Some(true));
    assert_eq!(service.find::<String>(MESSAGES), "msg_away msg_home msg_later");
    service.stop();
}

#[test]
fn an_unreadable_transcript_in_a_source_that_is_back_only_keeps_its_own_session_from_being_synced() {
    const OTHER_SESSION: &str = "5e550000-0000-4000-8000-000000000002";
    for folder in ["home", "elsewhere"] {
        let service = Service::with(&["home", "away"]);
        let other = reply(1, "msg_other").replace(SESSION, OTHER_SESSION);
        for source in ["home", "away"] {
            service.write(source, OTHER_MAIN, &other);
        }
        service.wait_for(READ_IN, &"away:hedge away:orcha home:hedge home:orcha".to_owned());
        let away = service.entry("away", "away");
        service.configure(&away);
        service.wait_until("one is gone", |status| names(status) == ["away"]);
        fs::remove_file(service.path("home", OTHER_MAIN)).unwrap();
        service.write(folder, MAIN, &(reply(1, "msg_home") + &reply(2, "msg_later")));

        let unreadable = Unreadable::make(&service.path(folder, MAIN));
        service.configure(&(service.entry("home", folder) + &away));
        service.wait_until("the rest is read", |status| {
            names(status) == ["home", "away"] && status.sources.iter().all(is_complete)
        });
        assert_eq!(service.is_synced(SESSION), Some(false), "{folder}");
        assert_eq!(service.is_synced(OTHER_SESSION), Some(true), "{folder}");

        drop(unreadable);
        assert_eq!(service.is_synced(SESSION), Some(true), "{folder}");
        let messages: String = service.find(MESSAGES);
        assert_eq!(messages, "msg_away msg_home msg_later msg_other", "{folder}");
        service.stop();
    }
}

#[test]
fn a_source_with_another_mode_or_folder_is_followed_anew() {
    let service = Service::with(&["home"]);
    let entry = service.entry("home", "home");

    service.configure(&format!("{entry}mode = 'poll'\n"));
    service.wait_until("it is polled", |status| {
        let [source] = &status.sources[..] else { return false };
        source.mode == SourceMode::Poll
            && is_complete(source)
            && source.following == Some(Following::Polling(PollReason::Configured))
    });
    let log = service.log.text();
    assert!(
        log.contains(r#"is configured differently, and is followed anew source="home""#),
        "{log}"
    );
    assert_eq!(service.find::<i64>("SELECT max(reading) FROM source_item"), 1);

    service.write("elsewhere", OTHER_MAIN, &reply(2, "msg_elsewhere"));
    service.configure(&service.entry("home", "elsewhere"));
    service.wait_for(MESSAGES, &"msg_elsewhere msg_home".to_owned());
    service.wait_for(READ_IN, &"home:hedge".to_owned());
    service.stop();
}

#[test]
fn a_source_is_logged_each_time_it_comes_online_and_once_it_is_stored() {
    let service = Service::start(new_folder("source = []"));
    service.write("home", MAIN, &reply(1, "msg_home"));
    service.configure(&(service.entry("home", "home") + "mode = 'poll'\n"));
    let is_followed = |status: &ServiceStatus| status.sources.iter().any(is_complete);
    let logged = || {
        let messages = ["the source is online", "everything that the source has is stored"];
        messages.map(|message| service.log.count(message))
    };
    service.wait_until("it is followed", is_followed);

    service.rename("home", "aside");
    service.wait_until("it is out of reach", |status| {
        status.sources[0].state == Some(SourceState::Offline)
    });
    assert_eq!(logged(), [1, 1]);

    service.rename("aside", "home");
    service.wait_until("it is followed again", is_followed);
    service.append("home", MAIN, &reply(2, "msg_later"));
    service.wait_for(MESSAGES, &"msg_home msg_later".to_owned());
    assert_eq!(logged(), [2, 2]);
    service.stop();
}

#[test]
fn a_source_that_is_renamed_keeps_what_was_stored_and_counts_nothing_twice() {
    let service = Service::with(&["home"]);

    service.configure(&service.entry("work", "home"));

    let renamed = |status: &ServiceStatus| names(status) == ["work"] && status.sources.iter().all(is_complete);
    service.wait_until("it is followed by its new name", renamed);
    service.append("home", MAIN, &reply(2, "msg_later"));
    service.wait_for(MESSAGES, &"msg_home msg_later".to_owned());
    service.stop();
}

#[test]
fn a_message_that_was_being_written_when_its_source_was_renamed_is_completed() {
    for name in ["away", "work"] {
        let service = Service::with(&["home"]);
        service.append("home", MAIN, &shell_call(2, "toolu_1"));
        service.wait_for(CALLS, &"toolu_1".to_owned());

        service.configure(&service.entry(name, "home"));
        service.wait_until("it is followed by its new name", |status| {
            names(status) == [name] && status.sources.iter().all(is_complete)
        });
        service.append("home", MAIN, &shell_call(3, "toolu_2"));

        service.wait_for(CALLS, &"toolu_1 toolu_2".to_owned());
        service.stop();
    }
}

fn link_folder(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "mklink", "/J"]).arg(link).arg(target);
        assert!(command.output().unwrap().status.success());
    }
}

#[test]
fn a_source_whose_folder_has_another_spelling_and_is_out_of_reach_carries_on_later() {
    let service = Service::with(&["home"]);
    let folder = |name: &str| service.folder.path().join(name);
    link_folder(&folder("link"), &folder("home"));
    service.configure("source = []");
    service.wait_until("none is left", |status| status.sources.is_empty());
    service.rename("home", "aside");

    service.configure(&service.entry("home", "link"));
    service.wait_until("it is out of reach", |status| {
        let [source] = &status.sources[..] else { return false };
        source.state == Some(SourceState::Offline)
    });
    service.wait_for(READ_IN, &String::new());
    service.rename("aside", "home");
    service.wait_for(READ_IN, &"home:orcha".to_owned());

    service.append("home", MAIN, &reply(2, "msg_later"));
    service.wait_for(MESSAGES, &"msg_home msg_later".to_owned());
    assert_eq!(service.find::<i64>("SELECT max(reading) FROM source_item"), 1);
    service.stop();
}

#[test]
fn files_expire_when_their_source_gets_another_folder_even_if_that_is_out_of_reach() {
    let service = Service::with(&["home"]);
    service.configure(&service.entry("home", "nowhere"));
    service.wait_for(READ_IN, &String::new());

    service.configure(&service.entry("home", "home"));
    service.wait_for(READ_IN, &"home:orcha".to_owned());
    service.append("home", MAIN, &reply(2, "msg_later"));
    service.wait_for(MESSAGES, &"msg_home msg_later".to_owned());
    assert_eq!(service.find::<i64>("SELECT max(reading) FROM source_item"), 1);
    service.stop();
}

#[test]
fn a_new_folder_that_was_never_reached_stays_unsettled_when_its_source_changes_again() {
    let service = Service::with(&["home", "away"]);
    service.configure("source = []");
    service.wait_until("none is left", |status| status.sources.is_empty());
    service.rename("away", "aside");
    let [nowhere, home, away] =
        [("home", "nowhere"), ("home", "home"), ("away", "away")].map(|(name, folder)| service.entry(name, folder));
    let are_out_of_reach = |status: &ServiceStatus, mode| {
        let mut sources = status.sources.iter();
        status.sources.len() == 2
            && sources.all(|source| source.mode == mode && source.state == Some(SourceState::Offline))
    };

    service.configure(&format!("{nowhere}{away}"));
    service.wait_until("both are out of reach", |status| {
        are_out_of_reach(status, SourceMode::Auto)
    });
    assert_eq!(service.unsettled(), ["away", "home"]);

    let polled = "mode = 'poll'\n";
    service.configure(&format!("{nowhere}{polled}{away}{polled}"));
    service.wait_until("both would be polled", |status| {
        are_out_of_reach(status, SourceMode::Poll)
    });
    assert_eq!(service.unsettled(), ["away", "home"]);

    service.configure(&format!("{home}{away}{polled}"));
    service.wait_until("one is followed", |status| status.sources.iter().any(is_complete));
    assert_eq!(service.unsettled(), ["away"]);
    service.stop();
}

#[test]
fn a_source_that_was_looked_at_stays_settled_when_only_its_mode_changes() {
    let service = Service::with(&["home", "away"]);
    let config = service.entry("home", "home") + &service.entry("away", "away");
    fs::remove_file(service.path("away", MAIN)).unwrap();
    service.wait_for(READ_IN, &"home:orcha".to_owned());
    // Windows doesn't rename a folder that is watched.
    service.configure(&format!("{config}mode = 'poll'\n"));
    service.wait_until("it is polled", |status| {
        status.sources[1].mode == SourceMode::Poll && is_complete(&status.sources[1])
    });
    service.rename("away", "aside");

    service.configure(&config);
    service.wait_until("it would be watched", |status| {
        let away = &status.sources[1];
        away.mode == SourceMode::Auto && away.state == Some(SourceState::Offline)
    });

    assert!(service.unsettled().is_empty());
    assert_eq!(service.is_synced(SESSION), Some(true));
    service.stop();
}

#[test]
fn only_other_sources_make_a_sync_outdated() {
    let service = Service::with(&["home"]);
    let sync = || service.syncer.sync(SESSION).0;
    let [home, work, away] =
        [("home", "home"), ("work", "home"), ("away", "away")].map(|(name, folder)| service.entry(name, folder));
    let follow = |config: String, expected: &[&str]| {
        service.configure(&config);
        service.wait_until("they are followed", |status| names(status) == expected);
    };

    let syncing = sync();
    service.configure(&(home.clone() + &override_with(5)));
    service.wait_for(COSTS, &"20847500".to_owned());
    assert!(!syncing.is_outdated());

    follow(format!("{home}{away}"), &["home", "away"]);
    assert!(syncing.is_outdated());

    let syncing = sync();
    follow(format!("{work}{away}"), &["work", "away"]);
    assert!(syncing.is_outdated());
    service.stop();
}

fn shell_call(second: u32, id: &str) -> String {
    Main.reply(second, "msg_cut", &tool_use(id, "Bash", &shell_input())) + "\n"
}

const CALLS: &str = "SELECT coalesce(group_concat(id, ' '), '') FROM (
                         SELECT tool_call.external_id AS id FROM tool_call JOIN message ON message.id = message_id
                         WHERE message.external_id = 'msg_cut' ORDER BY id)";

#[test]
fn a_message_is_completed_from_its_folder_although_the_former_name_has_another_one() {
    for name in ["away", "work"] {
        let service = Service::with(&["home"]);
        service.append("home", MAIN, &shell_call(2, "toolu_1"));
        service.wait_for(CALLS, &"toolu_1".to_owned());
        let config = service.entry(name, "home") + &service.entry("home", "nowhere");
        let folder = service.stop();
        let mut path = folder.path().join("home");
        path.extend(MAIN.split('/'));
        let mut file = OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(shell_call(3, "toolu_2").as_bytes()).unwrap();
        fs::write(folder.path().join("config.toml"), config).unwrap();

        let service = Service::start(folder);
        service.wait_until("it is followed by its new name", |status| {
            status
                .sources
                .iter()
                .any(|source| source.name == name && is_complete(source))
        });

        assert_eq!(service.find::<String>(CALLS), "toolu_1 toolu_2", "{name}");
        service.stop();
    }
}

#[test]
fn an_older_backup_under_a_former_name_takes_nothing_from_a_message() {
    let backup = reply(1, "msg_home") + &shell_call(2, "toolu_1");
    for name in ["away", "work"] {
        let service = Service::with(&["home"]);
        service.append("home", MAIN, &(shell_call(2, "toolu_1") + &shell_call(3, "toolu_2")));
        service.wait_for(CALLS, &"toolu_1 toolu_2".to_owned());
        service.configure(&service.entry(name, "home"));
        service.wait_until("it is followed by its new name", |status| {
            names(status) == [name] && status.sources.iter().all(is_complete)
        });

        service.write("backup", MAIN, &backup);
        service.configure(&(service.entry(name, "home") + &service.entry("home", "backup")));
        service.wait_for("SELECT max(reading) FROM source_item WHERE NOT expired", &2);

        assert_eq!(service.find::<String>(CALLS), "toolu_1 toolu_2", "{name}");
        service.stop();
    }
}

#[test]
fn a_deleted_transcript_that_is_put_back_from_an_older_backup_takes_nothing_from_a_message() {
    let backup = reply(1, "msg_home") + &shell_call(2, "toolu_1");
    let service = Service::with(&["home"]);
    service.append("home", MAIN, &(shell_call(2, "toolu_1") + &shell_call(3, "toolu_2")));
    service.wait_for(CALLS, &"toolu_1 toolu_2".to_owned());
    fs::remove_file(service.path("home", MAIN)).unwrap();
    service.wait_for(READ_IN, &String::new());

    service.write("home", MAIN, &backup);
    service.wait_for(READ_IN, &"home:orcha".to_owned());

    assert_eq!(service.find::<i64>("SELECT reading FROM source_item"), 2);
    assert_eq!(service.find::<String>(CALLS), "toolu_1 toolu_2");
    service.stop();
}

#[test]
fn two_sources_can_swap_their_folders() {
    let service = Service::with(&["home", "away"]);
    fs::remove_dir_all(service.path("away", "projects")).unwrap();
    service.write("away", OTHER_MAIN, &reply(2, "msg_away_again"));
    service.wait_for(READ_IN, &"away:hedge home:orcha".to_owned());

    service.configure(&(service.entry("home", "away") + &service.entry("away", "home")));

    service.wait_for(READ_IN, &"away:orcha home:hedge".to_owned());
    service.append("home", MAIN, &reply(3, "msg_later"));
    service.wait_for(MESSAGES, &"msg_away msg_away_again msg_home msg_later".to_owned());
    service.stop();
}

#[test]
fn changed_overrides_give_the_same_costs_as_a_restart() {
    let service = Service::with(&["home"]);
    let entry = service.entry("home", "home");
    let mut costs = Vec::new();

    for (config, expected) in [
        (override_with(5), "20847500"),
        (override_with(6), "20859500"),
        (override_with(6) + "from = 2030-01-01\n", "20859500"),
        (String::new(), "none"),
    ] {
        service.configure(&format!("{entry}{config}"));
        service.wait_for(COSTS, &expected.to_owned());
        costs.push((config, expected));
    }

    service.stop();
    for (config, expected) in costs {
        let folder = new_folder("source = []");
        let service = Service::start(folder);
        service.write("home", MAIN, &reply(1, "msg_home"));
        let folder = service.stop();
        let entry = format!(
            "[[source]]\nname = 'home'\npath = '{}'\n",
            folder.path().join("home").display()
        );
        fs::write(folder.path().join("config.toml"), entry + &config).unwrap();
        let service = Service::start(folder);
        service.wait_until("it is imported", |status| {
            names(status) == ["home"] && status.sources.iter().all(is_complete)
        });
        assert_eq!(service.find::<String>(COSTS), expected, "{config}");
    }
}

#[test]
fn what_a_reindex_finds_is_no_sign_of_life() {
    const RUNNING: &str = "5e550000-0000-4000-8000-000000000002";
    let service = Service::start(new_folder("source = []"));
    let started_at = Timestamp::now().as_millisecond();
    let left_behind = OpenSession {
        process: 999_999_999,
        session: SESSION,
        status: "busy",
        started_at,
        domain: "win32:elsewhere",
    };
    // This very process, which is sure to be running.
    let running = OpenSession {
        process: std::process::id(),
        session: RUNNING,
        domain: "",
        ..left_behind
    };
    for open in [left_behind, running] {
        service.write("home", &open.path(), &open.json());
    }
    let long_ago = std::time::SystemTime::now() - Duration::from_hours(48);
    let file = OpenOptions::new()
        .write(true)
        .open(service.path("home", &left_behind.path()));
    file.unwrap().set_modified(long_ago).unwrap();
    let of_running = |second, message: &str| reply(second, message).replace(SESSION, RUNNING);
    service.write("home", MAIN, &reply(1, "msg_1"));
    service.write("home", OTHER_MAIN, &of_running(1, "msg_2"));
    service.configure(&service.entry("home", "home"));
    service.wait_until("it is imported", |status| status.sources.iter().any(is_complete));
    let client = service.client();
    let live = client.subscribe_to_live().unwrap();
    let next_running = |least_tokens: u64| {
        let sessions = std::iter::repeat_with(|| live.next().unwrap().sessions).flatten();
        let mut costs = sessions.map(|session| (session.summary.session.id, session.summary.cost));
        costs.find_map(|(id, cost)| Some((id, cost?.unpriced_tokens)).filter(|(_, tokens)| *tokens >= least_tokens))
    };
    let (shown, tokens) = next_running(1).unwrap();
    assert_eq!(shown, RUNNING);

    // It is under way until its end is noted.
    assert_eq!(service.status.note_reindex(Some("home"), started_at), Some(true));
    service.append("home", MAIN, &reply(2, "msg_3"));
    service.wait_for(MESSAGES, &"msg_1 msg_2 msg_3".to_owned());
    service.append("home", OTHER_MAIN, &of_running(3, "msg_4"));
    assert_eq!(next_running(2 * tokens), Some((RUNNING.to_owned(), 2 * tokens)));

    service.status.note_reindexed("home", 1);
    service.append("home", MAIN, &reply(4, "msg_5"));
    assert_eq!(next_running(3 * tokens), Some((SESSION.to_owned(), 3 * tokens)));
    service.stop();
}

#[test]
fn a_start_without_the_override_of_the_last_one_changes_what_a_running_session_costs() {
    let service = Service::start(new_folder("source = []"));
    write_many(&service, "home");
    service.open_session("home", SESSION);
    let entry = service.entry("home", "home");
    service.configure(&(entry.clone() + &override_with(5)));
    service.wait_until("everything is priced", |status| {
        names(status) == ["home"] && status.sources.iter().all(is_complete)
    });
    let folder = service.stop();
    fs::write(folder.path().join("config.toml"), entry).unwrap();

    let service = Service::start(folder);

    let client = service.client();
    let is_unpriced = |running: LiveUpdate| {
        let mut costs = running.sessions.into_iter().filter_map(|session| session.summary.cost);
        costs.any(|cost| cost.nanodollars.is_none() && cost.unpriced_tokens > 0)
    };
    let started = Instant::now();
    // The first message always comes, so this can't wait for ever.
    while !is_unpriced(client.subscribe_to_live().unwrap().next().unwrap()) {
        assert!(started.elapsed() < PATIENCE, "the session still has its old cost");
        thread::sleep(Duration::from_millis(5));
    }
    service.stop();
}

#[test]
fn the_first_picture_after_a_start_has_every_running_session() {
    let service = Service::with(&["home", "away"]);
    service.open_session("home", SESSION);
    service.open_session("away", "5e550000-0000-4000-8000-000000000002");
    let folder = service.stop();

    let service = Service::start(folder);
    let first = service.client().subscribe_to_live().unwrap().next().unwrap();

    assert_eq!(first.sessions.len(), 2);
    service.stop();
}

#[test]
fn a_source_that_is_configured_differently_goes_on_with_its_running_sessions() {
    let service = Service::with(&["home"]);
    service.open_session("home", SESSION);
    let service = Service::start(service.stop());
    let client = service.client();
    let running = client.subscribe_to_live().unwrap();
    assert_eq!(running.next().unwrap().sessions.len(), 1);

    service.configure(&(service.entry("home", "home") + "mode = 'poll'\n"));

    let started = Instant::now();
    let is_polled =
        |status: ServiceStatus| status.sources[0].mode == SourceMode::Poll && is_complete(&status.sources[0]);
    // Without a pause, because it could be back soon.
    while !is_polled(service.status.describe()) {
        assert_eq!(service.live.update(&mut Known::default()).sessions.len(), 1);
        assert!(started.elapsed() < PATIENCE);
    }
    service.stop();
}

#[test]
fn a_stop_ends_no_running_session() {
    let service = Service::with(&["home"]);
    service.open_session("home", SESSION);
    let service = Service::start(service.stop());
    let client = service.client();
    let running = client.subscribe_to_live().unwrap();
    assert_eq!(running.next().unwrap().sessions.len(), 1);
    let live = Arc::clone(&service.live);

    service.stop();

    assert_eq!(live.update(&mut Known::default()).sessions.len(), 1);
    while let Ok(update) = running.next() {
        assert_eq!(update.ended, []);
    }
}

#[test]
fn a_configuration_that_cannot_be_stored_is_tried_again_until_it_can() {
    let service = Service::with(&["home", "away"]);
    let other = service.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();

    service.configure(&(service.entry("home", "home") + &override_with(5)));

    let status = service.wait_until("storing fails", |status| status.storing_failure.is_some());
    assert_eq!(
        status.storing_failure.unwrap().reason,
        StoringFailureReason::DatabaseLocked
    );
    assert_eq!(
        status.configuration.waiting.as_ref().unwrap().reason,
        WaitingReason::NotStored
    );
    assert_eq!(names(&status), ["home", "away"]);
    other.execute_batch("ROLLBACK").unwrap();
    service.wait_for(COSTS, &"20847500 20847500".to_owned());
    let status = service.wait_until("nothing fails", |status| {
        status.storing_failure.is_none() && status.configuration.waiting.is_none()
    });
    assert_eq!(names(&status), ["home"]);
    drop(other);
    service.stop();
}

#[test]
fn a_configuration_that_cannot_be_stored_is_tried_again_less_and_less_often() {
    let service = Service::with(&["home"]);
    let other = service.database();
    other
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON price WHEN new.origin = 'override'
             BEGIN SELECT RAISE(ABORT, 'broken'); END",
        )
        .unwrap();
    let attempts = || service.log.count("could not be stored, which is tried again later") as u32;

    let started = Instant::now();
    service.configure(&(service.entry("home", "home") + &override_with(5)));
    service.wait_until("it is tried several times", |_| attempts() >= 6);
    let pauses = 2_u32.saturating_pow(attempts() - 1) - 1;
    assert!(started.elapsed() >= SHORTEST_PAUSE * pauses, "{pauses}");

    other.execute_batch("DROP TRIGGER fail").unwrap();
    drop(other);
    service.wait_for(COSTS, &"20847500".to_owned());
    service.stop();
}

#[test]
fn a_stop_waits_for_the_change_that_has_begun_and_no_other() {
    let service = Service::with(&["home"]);
    let entry = service.entry("home", "home");
    let other = service.database();
    // The first change waits for this to end, for as long as SQLite does.
    other.execute_batch("BEGIN IMMEDIATE").unwrap();

    let mut handed_over_at = 0;
    for input in [5, 6, 7] {
        service.configure(&format!("{entry}{}", override_with(input)));
        let status = service.wait_until("it is handed over", |status| {
            let waiting = status.configuration.waiting.as_ref();
            waiting.is_some_and(|waiting| waiting.since > handed_over_at)
        });
        handed_over_at = status.configuration.waiting.unwrap().since;
    }
    service.stopper.stop();
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);

    let folder = service.stop();
    let database = Connection::open(folder.path().join("data").join("lustrum.db")).unwrap();
    let cost: String = database.query_row(COSTS, [], |row| row.get(0)).unwrap();
    assert_eq!(cost, "20847500");
}

#[test]
fn only_the_latest_change_is_carried_out_or_tried_again() {
    let next = NextConfig::default();
    let [first, second, third] = ["one", "two", "three"].map(|name| Config {
        sources: Vec::new(),
        uses_default_source: false,
        price_overrides: Vec::new(),
        auto_update_prices: false,
        check_updates: false,
        warnings: vec![Warning::UnknownKey(UnknownKey {
            name: name.to_owned(),
            place: None,
        })],
    });
    let numbered = |config: &Config, number| NumberedConfig {
        config: config.clone(),
        number,
    };
    let failed = || Unstored {
        config: numbered(&second, 2),
        try_at: Instant::now(),
        pause: SHORTEST_PAUSE,
    };

    next.replace(first);
    next.replace(second.clone());
    assert_eq!(next.take(), Some(numbered(&second, 2)));
    assert_eq!(next.take(), None);

    assert_eq!(failed().retry(&next), (numbered(&second, 2), SHORTEST_PAUSE * 2));
    next.replace(third.clone());
    assert_eq!(failed().retry(&next), (numbered(&third, 3), SHORTEST_PAUSE));
    assert_eq!(next.take(), None);
}

#[test]
fn a_source_is_collected_although_its_old_folder_never_answers() {
    let folder = new_folder("source = []");
    let entry = |path: &str| {
        let path = folder.path().join(path);
        format!("[[source]]\nname = 'home'\npath = '{}'\n", path.display())
    };
    let (hanging, healthy) = (entry(HANGING), entry("healthy"));
    fs::create_dir_all(folder.path().join(HANGING).join("projects")).unwrap();
    let service = Service::start(folder);
    service.write("healthy", MAIN, &reply(1, "msg_healthy"));
    let is_followed = |status: &ServiceStatus| status.sources.len() == 1 && is_complete(&status.sources[0]);

    service.configure(&hanging);
    service.wait_until("the old folder is followed", is_followed);
    service.configure(&healthy);

    service.wait_for(MESSAGES, &"msg_healthy".to_owned());
    service.wait_until("nothing is left to import", |status| {
        is_followed(status) && status.sources[0].path.ends_with("healthy")
    });
    let stored: String = service.find("SELECT path FROM source");
    assert!(stored.ends_with("healthy"), "{stored}");
    let service = Service::start(service.stop());
    service.append("healthy", MAIN, &reply(2, "msg_later"));
    service.wait_for(MESSAGES, &"msg_healthy msg_later".to_owned());
    service.stop();
}

/// Enough to keep a source busy for a while.
fn write_many(service: &Service, source: &str) {
    for file in 0..60 {
        let lines: String = (0..60)
            .map(|second| reply(second, &format!("msg_{source}_{file:02}_{second:02}")))
            .collect();
        let path = MAIN.replace("000001.jsonl", &format!("{file:06}.jsonl"));
        service.write(source, &path, &lines);
    }
}

#[test]
fn a_source_can_go_while_it_is_imported() {
    let service = Service::with(&["home"]);
    write_many(&service, "large");
    let home = service.entry("home", "home");

    service.configure(&(home.clone() + &service.entry("large", "large")));
    service.wait_for("SELECT count(*) > 1 FROM message", &true);
    service.configure(&home);

    service.wait_until("it is gone", |status| status.sources.len() == 1);
    assert!(!service.status.is_importing());
    service.wait_until("defects are looked for", |status| status.defects.is_some());
    service.append("home", MAIN, &reply(2, "msg_later"));
    service.wait_for("SELECT count(*) FROM message WHERE external_id = 'msg_later'", &1);

    service.configure(&(home + &service.entry("large", "large")));
    service.wait_for("SELECT count(*) FROM message", &(60 * 60 + 2));
    service.stop();
}

#[test]
fn a_source_that_is_followed_anew_is_not_left_waiting_for_a_reindex() {
    let service = Service::with(&["home", "large"]);
    write_many(&service, "large");
    service.wait_for("SELECT count(*) FROM message", &(60 * 60 + 2));
    let entries = service.entry("home", "home") + &service.entry("large", "large");

    for mode in ["poll", "auto", "watch"] {
        service.reindex(None);
        service.configure(&format!("{entries}mode = '{mode}'\n"));
        service.reindex(Some("large"));
        service.wait_until("it is followed in another mode", |status| {
            let large = &status.sources[1];
            large.mode.name() == mode
                && status
                    .sources
                    .iter()
                    .all(|source| is_complete(source) && source.reindexing_since.is_none())
        });
    }
    assert_eq!(service.find::<i64>("SELECT count(*) FROM message"), 60 * 60 + 2);
    service.stop();
}

#[test]
fn it_stops_at_any_moment_of_a_change() {
    let mut folder = Service::with(&["home"]).stop();
    for round in 0..15 {
        let service = Service::start(folder);
        write_many(&service, "large");
        let (home, large) = (service.entry("home", "home"), service.entry("large", "large"));
        let configs = [
            format!("{home}{large}"),
            format!("{home}{}", override_with(5 + round)),
            service.entry("large", "home") + &service.entry("home", "large"),
            home,
        ];
        for config in configs.iter().cycle().skip(round as usize).take(2) {
            service.configure(config);
            // From before the change is noticed until after it has taken effect.
            thread::sleep(Duration::from_millis(u64::from(round) * 30));
        }
        folder = service.stop();
    }

    let service = Service::start(folder);
    service.configure(&(service.entry("home", "home") + &service.entry("large", "large")));
    service.wait_for("SELECT count(*) FROM message", &(60 * 60 + 1));
    service.stop();
}
