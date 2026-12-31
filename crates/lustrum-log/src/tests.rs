use std::thread;

use tempfile::TempDir;

use super::*;

struct Logs {
    folder: TempDir,
    log: DailyLog,
}

impl Logs {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        Self {
            log: DailyLog::new(folder.path().join("logs"), "lustrumd"),
            folder,
        }
    }

    fn path(&self, file: &str) -> PathBuf {
        self.folder.path().join("logs").join(file)
    }

    fn write(&mut self, text: &str, now: &str) -> Option<LogProblem> {
        let (written, problem) = self.log.write(text.as_bytes(), now.parse().unwrap());
        written.unwrap();
        problem
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.path(file)).unwrap()
    }

    fn names(&self) -> Vec<String> {
        let files = self.path("").read_dir().unwrap();
        let mut names: Vec<_> = files
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_unstable();
        names
    }
}

#[test]
fn each_day_in_utc_has_its_own_file_which_a_restart_carries_on() {
    let mut logs = Logs::new();

    assert!(logs.write("one\n", "2026-12-30T23:59:59.999Z").is_none());
    assert!(logs.write("two\n", "2026-12-31T00:00:00Z").is_none());
    logs.log = DailyLog::new(logs.path(""), "lustrumd");
    assert!(logs.write("three\n", "2026-12-31T23:59:59Z").is_none());
    assert!(logs.write("four\n", "2027-01-01T00:00:00Z").is_none());

    assert_eq!(
        logs.names(),
        [
            "lustrumd.2026-12-30.log",
            "lustrumd.2026-12-31.log",
            "lustrumd.2027-01-01.log"
        ]
    );
    assert_eq!(logs.read("lustrumd.2026-12-30.log"), "one\n");
    assert_eq!(logs.read("lustrumd.2026-12-31.log"), "two\nthree\n");
    assert_eq!(logs.read("lustrumd.2027-01-01.log"), "four\n");
}

#[test]
fn the_newest_seven_files_are_kept_and_nothing_else_is_touched() {
    let mut logs = Logs::new();
    let others = ["lustrumd.log", "lustrumd.notes.log", "worker.2026-01-01.log"];
    fs::create_dir(logs.path("")).unwrap();
    for file in others {
        fs::write(logs.path(file), "").unwrap();
    }

    // Created out of order, so that only the names can tell which are the newest.
    for day in [12, 10, 15, 11, 14, 13, 16, 17, 18] {
        logs.write("line\n", &format!("2026-01-{day}T12:00:00Z"));
    }

    let mut expected: Vec<_> = (12..=18).map(|day| format!("lustrumd.2026-01-{day}.log")).collect();
    expected.extend(others.map(str::to_owned));
    expected.sort_unstable();
    assert_eq!(logs.names(), expected);
}

#[test]
fn todays_file_is_kept_even_if_the_clock_was_ahead() {
    let mut logs = Logs::new();
    for day in 10..18 {
        logs.write("line\n", &format!("2030-01-{day}T12:00:00Z"));
    }

    logs.write("today\n", "2026-12-26T12:00:00Z");

    assert_eq!(logs.names().len(), 7);
    assert_eq!(logs.read("lustrumd.2026-12-26.log"), "today\n");
}

#[test]
fn an_old_file_that_cannot_be_deleted_is_reported_once_a_day() {
    let mut logs = Logs::new();
    // A folder can't be deleted as a file.
    fs::create_dir_all(logs.path("lustrumd.2026-01-01.log")).unwrap();
    for day in 2..9 {
        fs::write(logs.path(&format!("lustrumd.2026-01-0{day}.log")), "").unwrap();
    }

    let problem = logs.write("one\n", "2026-01-09T12:00:00Z").unwrap();

    assert!(matches!(problem, LogProblem::NotDeleted(_)));
    let problem = problem.to_string();
    assert!(problem.contains("os error") && !problem.contains("2026"), "{problem}");
    assert!(logs.write("two\n", "2026-01-09T12:00:01Z").is_none());
    assert_eq!(logs.read("lustrumd.2026-01-09.log"), "one\ntwo\n");
    assert!(!logs.path("lustrumd.2026-01-02.log").exists());
    assert!(logs.path("lustrumd.2026-01-03.log").exists());
    assert!(logs.write("three\n", "2026-01-10T00:00:00Z").is_some());
}

#[test]
fn a_new_day_whose_file_cannot_be_created_carries_on_in_the_old_one() {
    let mut logs = Logs::new();
    logs.write("one\n", "2026-01-09T23:59:59Z");
    let blocked = logs.path("lustrumd.2026-01-10.log");
    fs::create_dir(&blocked).unwrap();

    let problem = logs.write("two\n", "2026-01-10T00:00:00Z").unwrap();

    assert!(matches!(problem, LogProblem::NotCreated(_)));
    let problem = problem.to_string();
    assert!(problem.contains("os error") && !problem.contains("2026"), "{problem}");
    assert!(logs.write("three\n", "2026-01-10T00:00:01Z").is_none());
    assert_eq!(logs.read("lustrumd.2026-01-09.log"), "one\ntwo\nthree\n");

    fs::remove_dir(&blocked).unwrap();
    assert!(logs.write("four\n", "2026-01-10T00:00:02Z").is_none());
    assert_eq!(logs.read("lustrumd.2026-01-10.log"), "four\n");

    fs::create_dir(logs.path("lustrumd.2026-01-11.log")).unwrap();
    assert!(logs.write("five\n", "2026-01-11T00:00:00Z").is_some());
}

#[test]
fn a_first_file_that_cannot_be_created_is_tried_again() {
    let mut logs = Logs::new();
    let in_the_way = logs.folder.path().join("logs");
    fs::write(&in_the_way, "").unwrap();

    assert!(logs.write("one\n", "2026-01-09T12:00:00Z").is_some());
    assert!(logs.write("two\n", "2026-01-09T12:00:01Z").is_none());

    fs::remove_file(&in_the_way).unwrap();
    assert!(logs.write("three\n", "2026-01-09T12:00:02Z").is_none());
    assert_eq!(logs.read("lustrumd.2026-01-09.log"), "three\n");
}

#[test]
fn programs_that_share_a_file_keep_each_others_lines_whole() {
    const LINES: usize = 500;
    let folder = tempfile::tempdir().unwrap();
    let texts = ["a", "b"].map(|letter| format!("{}\n", letter.repeat(200)));

    thread::scope(|scope| {
        for text in &texts {
            let mut log = DailyLog::new(folder.path().to_owned(), "lustrum-app");
            scope.spawn(move || {
                for _ in 0..LINES {
                    let (written, problem) = log.write(text.as_bytes(), "2026-12-31T12:00:00Z".parse().unwrap());
                    written.unwrap();
                    assert!(problem.is_none());
                }
            });
        }
    });

    let written = fs::read_to_string(folder.path().join("lustrum-app.2026-12-31.log")).unwrap();
    for text in &texts {
        let count = written.lines().filter(|line| *line == text.trim_end()).count();
        assert_eq!(count, LINES);
    }
    assert_eq!(written.lines().count(), 2 * LINES);
}
