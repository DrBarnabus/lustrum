#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

use std::{
    env, fs,
    path::{MAIN_SEPARATOR, Path},
    process::{Command, Output, Stdio},
    thread,
};

use gpui_kit::FontFeatures;
use libtest_mimic::{Arguments, Trial};
use lustrum_app::log;
use tempfile::TempDir;

const PANICKING: &str = "--log-and-panic";
const PANICKING_BEFORE_THE_START: &str = "--panic-before-the-start";
const PANICKING_AFTER_THE_START: &str = "--panic-after-the-start";
const QUOTING: &str = "--have-gpui-quote";
const SECRET: &str = "Zebra";

/// This program is also the app whose log is looked at.
fn main() {
    match env::args().nth(1).as_deref() {
        Some(PANICKING) => return log_and_panic(),
        Some(PANICKING_BEFORE_THE_START) => return panic_before_the_start(),
        Some(PANICKING_AFTER_THE_START) => return panic_after_the_start(),
        Some(QUOTING) => return have_gpui_quote(),
        _ => {}
    }
    let tests: [(_, fn()); 6] = [
        (
            "a_panic_of_the_app_and_of_a_thread_is_logged_without_being_quoted",
            a_panic_of_the_app_and_of_a_thread_is_logged_without_being_quoted,
        ),
        (
            "why_the_app_cannot_start_is_logged_but_no_other_thread_is_quoted",
            why_the_app_cannot_start_is_logged_but_no_other_thread_is_quoted,
        ),
        (
            "once_the_app_has_started_its_panic_is_not_quoted",
            once_the_app_has_started_its_panic_is_not_quoted,
        ),
        (
            "what_gpui_quotes_is_only_logged_at_debug_level",
            what_gpui_quotes_is_only_logged_at_debug_level,
        ),
        (
            "a_folder_that_cannot_be_created_changes_nothing_else",
            a_folder_that_cannot_be_created_changes_nothing_else,
        ),
        (
            "a_debug_build_without_a_home_of_its_own_has_no_file",
            a_debug_build_without_a_home_of_its_own_has_no_file,
        ),
    ];
    let trials = tests.map(|(name, test)| {
        Trial::test(name, move || {
            test();
            Ok(())
        })
    });
    libtest_mimic::run(&Arguments::from_args(), trials.into()).exit()
}

fn log_and_panic() {
    log::set_up();
    let reader = thread::Builder::new().name("reader".to_owned());
    let result = reader.spawn(|| panic!("{SECRET}")).unwrap().join();
    assert!(result.is_err());
    tracing::info!(target: "lustrum_app", "the app goes on");
    panic!("{SECRET}");
}

fn panic_before_the_start() {
    log::set_up();
    let _begin = log::quoting_panics_until_called(|(): &mut ()| {});
    let reader = thread::Builder::new().name("reader".to_owned());
    assert!(reader.spawn(|| panic!("{SECRET}")).unwrap().join().is_err());
    let drivers = env::home_dir().unwrap().join("drivers");
    panic!("no graphics driver\nin {}", drivers.display());
}

fn panic_after_the_start() {
    log::set_up();
    let begin = log::quoting_panics_until_called(|(): &mut ()| panic!("{SECRET}"));
    begin(&mut ());
}

fn have_gpui_quote() {
    log::set_up();
    let features = format!(r#"{{"{SECRET}":1}}"#);
    serde_json::from_str::<FontFeatures>(&features).unwrap();
    log::open();
}

struct Home(TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn run(&self, mode: &str, configure: impl FnOnce(&mut Command)) -> Output {
        let mut app = Command::new(env::current_exe().unwrap());
        app.arg(mode)
            .env("LUSTRUM_HOME", self.path())
            .env("HOME", self.path())
            .env("USERPROFILE", self.path())
            .env_remove("LUSTRUM_LOG")
            .stdin(Stdio::null());
        configure(&mut app);
        app.output().unwrap()
    }

    fn log(&self) -> String {
        let folder = self.path().join("state").join("logs");
        let mut files: Vec<_> = folder.read_dir().unwrap().map(|file| file.unwrap()).collect();
        assert_eq!(files.len(), 1);
        let file = files.remove(0);
        assert!(file.file_name().to_str().unwrap().starts_with("lustrum-app."));
        fs::read_to_string(file.path()).unwrap()
    }
}

fn a_panic_of_the_app_and_of_a_thread_is_logged_without_being_quoted() {
    let home = Home::new();

    let output = home.run(PANICKING, |_| {});

    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(101), "{said}");
    for log in [said, home.log()] {
        let lines: Vec<_> = log.lines().collect();
        let &[started, in_thread, goes_on, in_main] = lines.as_slice() else {
            panic!("{log}");
        };
        assert!(started.contains("started"), "{log}");
        assert!(goes_on.contains("the app goes on"), "{log}");
        for (line, thread) in [(in_thread, "reader"), (in_main, "main")] {
            assert!(line.contains("log.rs:"), "{log}");
            assert!(line.contains(&format!(r#"thread="{thread}""#)), "{log}");
        }
        assert!(!log.contains(SECRET), "{log}");
    }
}

fn why_the_app_cannot_start_is_logged_but_no_other_thread_is_quoted() {
    let home = Home::new();

    let output = home.run(PANICKING_BEFORE_THE_START, |_| {});

    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(101), "{said}");
    let reason = format!("reason=no graphics driver in ~{MAIN_SEPARATOR}drivers");
    for log in [said, home.log()] {
        let lines: Vec<_> = log.lines().collect();
        let &[_, in_thread, in_main] = lines.as_slice() else {
            panic!("{log}");
        };
        assert!(in_thread.contains(r#"thread="reader""#), "{log}");
        assert!(!in_thread.contains("reason"), "{log}");
        assert!(
            in_main.contains(r#"thread="main""#) && in_main.contains(&reason),
            "{log}"
        );
        assert!(!log.contains(SECRET), "{log}");
    }
}

fn once_the_app_has_started_its_panic_is_not_quoted() {
    let home = Home::new();

    let output = home.run(PANICKING_AFTER_THE_START, |_| {});

    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(101), "{said}");
    for log in [said, home.log()] {
        assert!(log.contains(r#"thread="main""#), "{log}");
        assert!(!log.contains("reason") && !log.contains(SECRET), "{log}");
    }
}

fn what_gpui_quotes_is_only_logged_at_debug_level() {
    let home = Home::new();
    let output = home.run(QUOTING, |_| {});
    assert!(output.status.success(), "{output:?}");
    let log = home.log();
    assert!(log.contains("font_features.rs:") && !log.contains(SECRET), "{log}");

    let home = Home::new();
    home.run(QUOTING, |app| {
        app.env("LUSTRUM_LOG", "debug");
    });
    let log = home.log();
    assert!(log.contains(SECRET), "{log}");
}

fn a_folder_that_cannot_be_created_changes_nothing_else() {
    let home = Home::new();
    fs::write(home.path().join("state"), "").unwrap();

    let output = home.run(QUOTING, |_| {});

    assert!(output.status.success(), "{output:?}");
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains("today's log file can't be created"), "{said}");
}

fn a_debug_build_without_a_home_of_its_own_has_no_file() {
    if !cfg!(debug_assertions) {
        return;
    }
    let home = Home::new();

    let output = home.run(QUOTING, |app| {
        app.env_remove("LUSTRUM_HOME");
    });

    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8(output.stderr).unwrap().contains("started"));
    assert_eq!(home.path().read_dir().unwrap().count(), 0);
}
