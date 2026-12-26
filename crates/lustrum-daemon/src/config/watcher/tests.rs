use std::path::Path;

use lustrum_model::{ConfigurationProblem, ConfigurationProblemKind, Place, WaitingReason};
use tempfile::TempDir;

use super::*;
use crate::{DataFolder, Folders};

/// Only a broken test waits for this long.
const PATIENCE: Duration = Duration::from_secs(60);
/// Long enough for a change that settles to be noticed.
const LONG: Duration = Duration::from_secs(1);

struct Home {
    folder: TempDir,
    status: Arc<StatusBoard>,
    configs: Receiver<Config>,
    watcher: ConfigWatcher,
}

fn source(name: &str) -> String {
    format!("[[source]]\nname = '{name}'\npath = '~/{name}'\n")
}

fn status(default_source: &Path) -> Arc<StatusBoard> {
    let folders = Folders {
        config: "/config".into(),
        data: DataFolder::new("/data"),
        default_source: default_source.to_owned(),
    };
    Arc::new(StatusBoard::new(Path::new("/state"), &folders, 1))
}

fn names(config: &Config) -> Vec<&str> {
    config.sources.iter().map(|source| source.name.as_str()).collect()
}

impl Home {
    /// `None` leaves even the folder of the file out.
    fn start(config: Option<&str>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let file = file_in(&folder);
        if let Some(config) = config {
            fs::create_dir(file.parent().unwrap()).unwrap();
            fs::write(&file, config).unwrap();
        }
        let default_source = folder.path().join("default");
        let status = status(&default_source);
        let current = Config::read(&file, &default_source).unwrap();
        let (sender, configs) = mpsc::channel();
        let hand_over = move |config| sender.send(config).unwrap();
        let watcher = ConfigWatcher::start(
            file,
            default_source,
            current,
            Arc::clone(&status),
            Arc::default(),
            hand_over,
        );
        Self {
            folder,
            status,
            configs,
            watcher: watcher.unwrap(),
        }
    }

    fn file(&self) -> PathBuf {
        file_in(&self.folder)
    }

    #[track_caller]
    fn next(&self) -> Config {
        self.configs.recv_timeout(PATIENCE).unwrap()
    }

    #[track_caller]
    fn assert_nothing_changes(&self) {
        assert_eq!(self.configs.recv_timeout(LONG), Err(RecvTimeoutError::Timeout));
    }

    fn problem(&self) -> Option<ConfigurationProblem> {
        self.status.describe().configuration.problem
    }

    #[track_caller]
    fn wait_for_problem(&self, kind: ConfigurationProblemKind) -> ConfigurationProblem {
        let started = Instant::now();
        loop {
            match self.problem() {
                Some(problem) if problem.kind == kind => return problem,
                other => assert!(started.elapsed() < PATIENCE, "{other:?}"),
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[track_caller]
    fn wait_until_understood(&self) {
        let started = Instant::now();
        while self.problem().is_some() {
            assert!(started.elapsed() < PATIENCE);
            thread::sleep(Duration::from_millis(1));
        }
    }
}

fn file_in(folder: &TempDir) -> PathBuf {
    folder.path().join("config").join("config.toml")
}

#[test]
fn a_file_that_is_written_or_replaced_is_taken_up() {
    let home = Home::start(Some(&source("one")));
    home.assert_nothing_changes();

    fs::write(home.file(), source("two")).unwrap();
    assert_eq!(names(&home.next()), ["two"]);
    let beside = home.file().with_extension("new");
    fs::write(&beside, source("six")).unwrap();
    fs::rename(&beside, home.file()).unwrap();
    assert_eq!(names(&home.next()), ["six"]);

    fs::write(home.file(), format!("# Only this is new.\n{}", source("six"))).unwrap();
    home.assert_nothing_changes();
    assert_eq!(home.problem(), None);
}

/// Is told what was read and when, so that no test depends on how fast it runs.
struct Clocked {
    reader: Reader<Box<dyn Fn(Config)>>,
    configs: Receiver<Config>,
    start: Instant,
}

impl Clocked {
    fn new(text: &str) -> Self {
        let default_source = tempfile::tempdir().unwrap().path().join("default");
        let (sender, configs) = mpsc::channel();
        let mut clocked = Self {
            reader: Reader {
                file: "config.toml".into(),
                current: Config::understand(text, &default_source).unwrap(),
                status: status(&default_source),
                default_source,
                has_text: false,
                settled: None,
                unsettled: None,
                without_source: None,
                changes: Arc::default(),
                hand_over: Box::new(move |config| sender.send(config).unwrap()),
            },
            configs,
            start: Instant::now(),
        };
        clocked.settle(text, Duration::ZERO);
        assert_eq!(clocked.next(), None);
        clocked
    }

    fn read(&mut self, text: &str, at: Duration) {
        self.reader.look_at(Ok(text.to_owned()), self.start + at);
    }

    /// Reads it twice, the second time once it counts.
    fn settle(&mut self, text: &str, at: Duration) {
        self.read(text, at);
        self.read(text, at + TIME_TO_SETTLE);
    }

    /// The names of the sources in the next configuration that was handed over.
    fn next(&self) -> Option<Vec<String>> {
        let config = self.configs.try_recv().ok()?;
        Some(names(&config).into_iter().map(str::to_owned).collect())
    }

    fn waiting(&self) -> Option<WaitingReason> {
        let configuration = self.reader.status.describe().configuration;
        configuration.waiting.map(|waiting| waiting.reason)
    }
}

#[test]
fn what_an_editor_leaves_behind_for_a_moment_does_not_count() {
    let mut clocked = Clocked::new(&source("one"));
    let begin = INTERVAL * 100;

    for (index, text) in ["", "[[sou", "", &source("one"), "[[sou", &source("two")]
        .into_iter()
        .enumerate()
    {
        clocked.read(text, begin + TIME_TO_SETTLE * index as u32 / 2);
        assert_eq!(clocked.next(), None);
    }
    let last = begin + TIME_TO_SETTLE * 5 / 2;
    clocked.read(&source("two"), last + TIME_TO_SETTLE / 2);
    assert_eq!(clocked.next(), None);
    assert_eq!(clocked.reader.pause(clocked.start + last), TIME_TO_SETTLE.min(INTERVAL));
    clocked.read(&source("two"), last + TIME_TO_SETTLE);

    assert_eq!(clocked.next(), Some(vec!["two".to_owned()]));
    assert_eq!(clocked.reader.status.describe().configuration.problem, None);
}

#[test]
fn the_default_folder_replaces_named_sources_only_after_a_while() {
    const PRICES: &str = "[prices.models]\n";
    let begin = INTERVAL * 100;
    let due = begin + TIME_TO_SETTLE + TIME_WITHOUT_SOURCE;
    let moment = Duration::from_millis(1);

    // What the file says meanwhile doesn't matter, for as long as it names no source.
    let mut clocked = Clocked::new(&source("one"));
    clocked.settle("", begin);
    assert_eq!(clocked.waiting(), Some(WaitingReason::NamesNoSource));
    clocked.settle(PRICES, begin + TIME_WITHOUT_SOURCE / 2);
    clocked.read(PRICES, due - moment);
    assert_eq!(clocked.next(), None);
    assert_eq!(clocked.reader.pause(clocked.start + due - moment), moment);
    clocked.read(PRICES, due);
    assert_eq!(clocked.next(), Some(vec!["default".to_owned()]));
    assert_eq!(clocked.waiting(), Some(WaitingReason::TakingUp));

    // Neither the sources from before nor others wait.
    for (text, expected) in [(source("one"), None), (source("two"), Some(vec!["two".to_owned()]))] {
        let mut clocked = Clocked::new(&source("one"));
        clocked.settle("", begin);
        clocked.read(&text, due - moment);
        clocked.read(&text, due - moment + TIME_TO_SETTLE);
        clocked.read(&text, due + TIME_WITHOUT_SOURCE);
        assert_eq!(clocked.next(), expected);
        assert_eq!(clocked.next(), None);
        assert_ne!(clocked.waiting(), Some(WaitingReason::NamesNoSource));
    }

    // A file that can't be understood isn't one without a source, so the time starts again.
    let mut clocked = Clocked::new(&source("one"));
    clocked.settle("", begin);
    clocked.settle("[[sou", begin + TIME_WITHOUT_SOURCE / 2);
    assert_eq!(clocked.waiting(), None);
    clocked.settle("", begin + TIME_WITHOUT_SOURCE);
    clocked.read("", due + TIME_WITHOUT_SOURCE / 2);
    assert_eq!(clocked.next(), None);
    clocked.read("", due + TIME_WITHOUT_SOURCE);
    assert_eq!(clocked.next(), Some(vec!["default".to_owned()]));
}

#[test]
fn an_empty_list_of_sources_is_taken_up_at_once() {
    let mut clocked = Clocked::new(&source("one"));
    clocked.settle("source = []", INTERVAL);
    assert_eq!(clocked.next(), Some(vec![]));
}

#[test]
fn a_file_that_comes_and_goes_means_the_defaults_without_it() {
    let home = Home::start(None);
    home.assert_nothing_changes();

    fs::create_dir(home.file().parent().unwrap()).unwrap();
    fs::write(home.file(), source("one")).unwrap();
    assert_eq!(names(&home.next()), ["one"]);
    fs::remove_file(home.file()).unwrap();
    assert_eq!(names(&home.next()), ["default"]);
    fs::remove_dir(home.file().parent().unwrap()).unwrap();
    home.assert_nothing_changes();
    assert_eq!(home.problem(), None);
}

#[test]
fn a_folder_that_goes_away_with_the_file_changes_nothing() {
    let home = Home::start(Some(&source("one")));
    home.assert_nothing_changes();
    let away = home.folder.path().join("away");

    fs::rename(home.file().parent().unwrap(), &away).unwrap();
    home.wait_for_problem(ConfigurationProblemKind::Unreadable);
    home.assert_nothing_changes();
    fs::rename(&away, home.file().parent().unwrap()).unwrap();
    home.wait_until_understood();
    home.assert_nothing_changes();
}

#[test]
fn a_folder_that_goes_away_after_its_file_was_emptied_does_not_lead_to_the_default_one() {
    let folder = tempfile::tempdir().unwrap();
    let mut clocked = Clocked::new(&source("one"));
    clocked.reader.file = file_in(&folder);
    fs::create_dir(clocked.reader.file.parent().unwrap()).unwrap();
    let mut read_twice = |at| {
        for at in [at, at + TIME_TO_SETTLE] {
            let read = clocked.reader.read();
            clocked.reader.look_at(read, clocked.start + at);
        }
        (clocked.next(), clocked.waiting())
    };

    fs::write(file_in(&folder), source("one")).unwrap();
    assert_eq!(read_twice(INTERVAL), (None, None));
    fs::write(file_in(&folder), "").unwrap();
    assert_eq!(read_twice(INTERVAL * 100), (None, Some(WaitingReason::NamesNoSource)));
    fs::remove_dir_all(file_in(&folder).parent().unwrap()).unwrap();
    assert_eq!(read_twice(INTERVAL * 100 + TIME_WITHOUT_SOURCE / 2), (None, None));
    assert_eq!(read_twice(INTERVAL * 100 + TIME_WITHOUT_SOURCE * 2), (None, None));

    let problem = clocked.reader.status.describe().configuration.problem;
    assert_eq!(problem.unwrap().kind, ConfigurationProblemKind::Unreadable);
}

#[cfg(unix)]
#[test]
fn the_file_can_be_a_link_to_another_folder() {
    use std::os::unix::fs::symlink;

    let home = Home::start(None);
    let real = home.folder.path().join("dotfiles.toml");
    fs::write(&real, source("one")).unwrap();
    fs::create_dir(home.file().parent().unwrap()).unwrap();
    symlink(&real, home.file()).unwrap();
    assert_eq!(names(&home.next()), ["one"]);

    fs::write(&real, source("two")).unwrap();
    assert_eq!(names(&home.next()), ["two"]);
    fs::remove_file(&real).unwrap();
    home.wait_for_problem(ConfigurationProblemKind::Unreadable);
    home.assert_nothing_changes();
}

#[test]
fn a_problem_lasts_until_the_file_is_understood() {
    let home = Home::start(Some(&source("one")));

    fs::write(home.file(), "[[source]\nsecret").unwrap();
    let first = home.wait_for_problem(ConfigurationProblemKind::Syntax);
    assert_eq!(first.place, Some(Place { line: 1, column: 10 }));
    assert!(
        first
            .message
            .starts_with("config.toml can't be understood at line 1, column 10"),
        "{}",
        first.message
    );
    fs::write(home.file(), source("one") + "mode = 'secret'\n").unwrap();
    let second = home.wait_for_problem(ConfigurationProblemKind::InvalidSource);
    assert_eq!((second.since, second.place), (first.since, None));
    assert!(!format!("{first:?}{second:?}").contains("secret"));
    home.assert_nothing_changes();

    // The one from before is in use all along, so there is nothing to take up.
    fs::write(home.file(), source("one")).unwrap();
    home.wait_until_understood();
    home.assert_nothing_changes();

    fs::write(home.file(), "[[source]\n").unwrap();
    home.wait_for_problem(ConfigurationProblemKind::Syntax);
    fs::write(home.file(), source("two")).unwrap();
    assert_eq!(names(&home.next()), ["two"]);
    assert_eq!(home.problem(), None);
}

#[test]
fn nothing_is_handed_over_after_it_is_dropped() {
    let Home {
        folder,
        configs,
        watcher,
        ..
    } = Home::start(Some(&source("one")));

    drop(watcher);

    fs::write(file_in(&folder), source("two")).unwrap();
    assert_eq!(configs.recv_timeout(PATIENCE), Err(RecvTimeoutError::Disconnected));
}
