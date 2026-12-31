use std::{env, process::Command};

use lustrum_model::{UpdateCheckProblem, UpdateProblem, UpdateStatus};

use super::*;
use crate::{
    contained::contain,
    schedule::{LONGEST_WAIT, TIME_AFTER_FAILURE, TIME_AFTER_SUCCESS},
    set_up_process,
    updates::{Releases, TIME_AFTER_START, tests::release},
};

const OFF: &str = "[updates]\ncheck = false\n";

/// Stands in for GitHub, which gives the same answer until it is told another one.
#[derive(Clone)]
struct GitHub {
    answer: Arc<Mutex<Result<Vec<u8>, DownloadError>>>,
    asked: Arc<AtomicU64>,
}

impl GitHub {
    fn with(tag: &str) -> Self {
        Self {
            answer: Arc::new(Mutex::new(Ok(release(tag)))),
            asked: Arc::default(),
        }
    }

    fn answer(&self, answer: Result<Vec<u8>, DownloadError>) {
        *self.answer.lock().unwrap() = answer;
    }

    fn asked(&self) -> u64 {
        self.asked.load(SeqCst)
    }

    fn start(&self, folder: TempDir) -> Service {
        let github = self.clone();
        let releases = Releases::made_up("0.2.0", move || {
            github.asked.fetch_add(1, SeqCst);
            github.answer.lock().unwrap().clone()
        });
        let price_list = PriceList::made_up(|| Err(DownloadError::Unreachable));
        Service::start_as(folder, price_list, Some(releases))
    }
}

fn now() -> i64 {
    Timestamp::now().as_millisecond()
}

fn milliseconds(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap()
}

impl Service {
    #[track_caller]
    fn wait_for_update(&self, what: &str, is_awaited: impl Fn(&UpdateStatus) -> bool) -> UpdateStatus {
        let status = self.wait_until(what, |status| status.update.as_ref().is_some_and(&is_awaited));
        status.update.unwrap()
    }

    fn version(&self) -> Option<String> {
        self.status.describe().update.and_then(|update| update.version)
    }

    /// As if a day had gone by since `newer` was found.
    fn make_update_check_due(&self, newer: Option<&str>) {
        let a_day_ago = now() - milliseconds(TIME_AFTER_SUCCESS);
        self.status.note_update_checked(newer.map(str::to_owned), a_day_ago);
    }
}

#[test]
fn a_newer_release_is_looked_for_soon_after_the_start_and_then_every_day() {
    let github = GitHub::with("v0.2.1");
    let service = github.start(new_folder("source = []"));

    let update = service.wait_for_update("it is found", |update| update.version.is_some());
    assert_eq!((update.version.as_deref(), update.problem), (Some("0.2.1"), None));
    assert!(update.checked_at.is_some());
    thread::sleep(LONGEST_WAIT * 5);
    assert_eq!(github.asked(), 1);

    let client = service.client();
    let changes = client.subscribe_to_changes().unwrap();
    github.answer(Ok(release("v0.3.0")));
    service.make_update_check_due(Some("0.2.1"));
    while service.version().as_deref() != Some("0.3.0") {
        changes.next().unwrap();
    }
    github.answer(Err(DownloadError::Refused(404)));
    service.make_update_check_due(Some("0.3.0"));
    service.wait_for_update("it is withdrawn", |update| update.version.is_none());
    assert_eq!(github.asked(), 3);
    service.stop();
}

#[test]
fn a_failure_keeps_what_was_found_and_is_tried_again_after_an_hour() {
    let github = GitHub::with("v0.2.1");
    let service = github.start(new_folder("source = []"));
    let found = service.wait_for_update("it is found", |update| update.version.is_some());

    github.answer(Err(DownloadError::TimedOut));
    service.make_update_check_due(Some("0.2.1"));
    let update = service.wait_for_update("it fails", |update| update.problem.is_some());

    assert_eq!(update.version, found.version);
    let problem = update.problem.unwrap();
    assert_eq!(problem.kind, UpdateCheckProblem::TimedOut);
    let left = service.status.time_until_update_check(problem.at);
    assert_eq!(left, Some(TIME_AFTER_FAILURE));
    thread::sleep(LONGEST_WAIT * 5);
    assert_eq!(github.asked(), 2);

    github.answer(Ok(release("v0.2.1")));
    let at = now() - milliseconds(TIME_AFTER_FAILURE);
    service.status.note_update_check_failed(UpdateProblem { at, ..problem });
    service.wait_for_update("it succeeds again", |update| update.problem.is_none());
    assert_eq!(github.asked(), 3);
    service.stop();
}

#[test]
fn turning_it_off_hides_what_was_found_and_ends_the_looking() {
    let github = GitHub::with("v0.2.1");
    let service = github.start(new_folder("source = []"));
    service.wait_for_update("it is found", |update| update.version.is_some());
    let client = service.client();
    let changes = client.subscribe_to_changes().unwrap();
    changes.next().unwrap();

    service.configure(&format!("source = []\n{OFF}"));
    service.wait_until("it is turned off", |status| status.update.is_none());
    changes.next().unwrap();
    service.wait_until("it is in use", |status| status.configuration.waiting.is_none());
    assert_eq!(service.status.time_until_update_check(now()), None);
    service.make_update_check_due(Some("0.2.1"));
    thread::sleep(LONGEST_WAIT * 5);
    assert_eq!((service.version(), github.asked()), (None, 1));

    service.configure("source = []");
    service.wait_for_update("it is turned on again", |update| {
        update
            .checked_at
            .is_some_and(|at| at > now() - milliseconds(TIME_AFTER_FAILURE))
    });
    assert_eq!(github.asked(), 2);
    service.stop();
}

#[test]
fn turning_it_off_and_on_again_does_not_make_the_next_look_due() {
    let github = GitHub::with("v0.2.1");
    let service = github.start(new_folder("source = []"));
    let found = service.wait_for_update("it is found", |update| update.version.is_some());

    service.configure(&format!("source = []\n{OFF}"));
    service.wait_until("it is turned off", |status| status.update.is_none());
    service.configure("source = []");

    let again = service.wait_for_update("it is turned on again", |_| true);
    assert_eq!(again, found);
    thread::sleep(LONGEST_WAIT * 5);
    assert_eq!(github.asked(), 1);
    service.stop();
}

#[test]
fn github_is_never_asked_if_it_is_off_from_the_start() {
    let github = GitHub::with("v0.2.1");
    let service = github.start(new_folder(&format!("source = []\n{OFF}")));

    thread::sleep(TIME_AFTER_START + LONGEST_WAIT * 5);

    assert_eq!(service.status.describe().update, None);
    service.stop();
    assert_eq!(github.asked(), 0);
}

#[test]
fn a_copy_that_must_not_ask_has_nothing_to_say_about_updates() {
    let service = Service::start(new_folder("source = []"));

    service.wait_until("defects are looked for", |status| status.defects.is_some());

    assert_eq!(service.status.describe().update, None);
    assert_eq!(service.status.time_until_update_check(now()), None);
    service.stop();
}

#[test]
fn github_is_not_asked_while_the_file_cannot_be_understood() {
    let github = GitHub::with("v0.2.1");
    let service = github.start(new_folder("source = []"));
    service.wait_for_update("it is found", |update| update.version.is_some());

    service.configure("source = []\n[updates]\ncheck = off\n");
    service.wait_until("it has a problem", |status| status.configuration.problem.is_some());
    service.make_update_check_due(Some("0.2.1"));
    thread::sleep(LONGEST_WAIT * 5);
    assert_eq!((service.version().as_deref(), github.asked()), (Some("0.2.1"), 1));

    service.configure("source = []");
    service.wait_until("it goes on", |_| github.asked() == 2);
    service.stop();
}

#[test]
fn a_stop_does_not_wait_for_github() {
    let (asked, begun) = mpsc::channel();
    let (_never, answer) = mpsc::channel::<()>();
    let answer = Mutex::new(answer);
    let releases = Releases::made_up("0.2.0", move || {
        asked.send(()).unwrap();
        let _ = answer.lock().unwrap().recv();
        Err(DownloadError::TimedOut)
    });
    let price_list = PriceList::made_up(|| Err(DownloadError::Unreachable));
    let service = Service::start_as(new_folder("source = []"), price_list, Some(releases));
    begun.recv_timeout(PATIENCE).unwrap();

    service.stop();
}

#[test]
fn an_answer_that_comes_after_it_was_turned_off_is_not_shown() {
    let (asked, begun) = mpsc::channel();
    let (answers, answer) = mpsc::channel();
    let answer = Mutex::new(answer);
    let releases = Releases::made_up("0.2.0", move || {
        asked.send(()).unwrap();
        answer.lock().unwrap().recv().unwrap()
    });
    let price_list = PriceList::made_up(|| Err(DownloadError::Unreachable));
    let service = Service::start_as(new_folder("source = []"), price_list, Some(releases));
    begun.recv_timeout(PATIENCE).unwrap();

    service.configure(&format!("source = []\n{OFF}"));
    service.wait_until("it is turned off", |status| status.update.is_none());
    answers.send(Ok(release("v0.2.1"))).unwrap();
    for _ in 0..10 {
        thread::sleep(LONGEST_WAIT);
        assert_eq!(service.status.describe().update, None);
    }

    service.configure("source = []");
    let update = service.wait_for_update("it is turned on again", |_| true);
    assert_eq!(update.version.as_deref(), Some("0.2.1"));
    assert!(begun.try_recv().is_err());
    service.stop();
}

const PANICKING: &str = "UPDATE_TEST_PANIC";
const SECRET: &str = "Zebra";

/// Runs this test again as a process of its own, because what a panic does is decided for the whole process.
fn run_again(test: &str) -> (Option<i32>, String) {
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "--nocapture", &format!("collecting::tests::updates::{test}")])
        .env(PANICKING, "1")
        .output()
        .unwrap();
    let shown = [output.stdout, output.stderr].concat();
    (output.status.code(), String::from_utf8_lossy(&shown).into_owned())
}

#[test]
fn a_panic_while_github_is_asked_is_only_a_failure() {
    if env::var_os(PANICKING).is_none() {
        let (code, shown) = run_again("a_panic_while_github_is_asked_is_only_a_failure");
        assert_eq!(code, Some(0), "{shown}");
        assert!(
            shown.contains("updates.rs:") && shown.contains(r#"thread="release""#),
            "{shown}"
        );
        assert!(shown.contains("could not be looked for"), "{shown}");
        assert!(!shown.contains(SECRET), "{shown}");
        return;
    }
    set_up_process();
    let asked = Arc::new(AtomicU64::new(0));
    let asking = Arc::clone(&asked);
    let releases = Releases::made_up("0.2.0", move || {
        asking.fetch_add(1, SeqCst);
        panic!("{SECRET}")
    });
    let price_list = PriceList::made_up(|| Err(DownloadError::Unreachable));
    let service = Service::start_as(new_folder("source = []"), price_list, Some(releases));

    let update = service.wait_for_update("it has failed", |update| update.problem.is_some());

    let problem = update.problem.unwrap();
    assert_eq!(problem.kind, UpdateCheckProblem::Other);
    assert_eq!(
        service.status.time_until_update_check(problem.at),
        Some(TIME_AFTER_FAILURE)
    );
    service.write("home", MAIN, &reply(1, "msg_1"));
    service.configure(&service.entry("home", "home"));
    service.wait_for(MESSAGES, &"msg_1".to_owned());
    assert_eq!(asked.load(SeqCst), 1);
    service.stop();
}

#[test]
fn a_panic_in_a_thread_that_contained_work_starts_ends_the_process() {
    if env::var_os(PANICKING).is_some() {
        set_up_process();
        let _ = contain("release", || thread::spawn(|| panic!("{SECRET}")).join());
        return;
    }

    let (code, shown) = run_again("a_panic_in_a_thread_that_contained_work_starts_ends_the_process");

    assert_eq!(code, Some(101), "{shown}");
    assert!(shown.contains("lustrumd panicked and stops"), "{shown}");
    assert!(!shown.contains(SECRET), "{shown}");
}
