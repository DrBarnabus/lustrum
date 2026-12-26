#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod support;

use std::{
    fs,
    io::{Read, Write},
    process::{Child, ChildStdin, ChildStdout, Stdio},
};

use lustrum_protocol::frame::{self, Frame};
use lustrum_query::worker::{Answer, CopyPosition, Failure, Reply, Request};
use support::{Home, commit, eventually, logged_by};

/// Enough for copying them to take far longer than noticing that the input has closed.
const MANY_ROWS: u32 = 1_000_000;

/// `lustrumd` in its worker mode, spoken to directly.
struct Worker {
    process: Child,
    input: Option<ChildStdin>,
    output: ChildStdout,
}

impl Worker {
    fn start(home: &Home) -> Self {
        let mut process = support::lustrumd()
            .arg("worker")
            .arg(home.data().path())
            .arg("0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: process.stdin.take(),
            output: process.stdout.take().unwrap(),
            process,
        }
    }

    fn ready(home: &Home) -> Self {
        let mut worker = Self::start(home);
        assert_eq!(worker.next(), Some(Reply::Ready));
        worker
    }

    fn ask(&mut self) {
        Frame::new(&Request::CatchUp)
            .unwrap()
            .write(self.input.as_mut().unwrap())
            .unwrap();
    }

    fn next(&mut self) -> Option<Reply> {
        frame::read(&mut self.output).unwrap()
    }

    fn position(&mut self) -> CopyPosition {
        self.ask();
        let Some(Reply::Answered {
            answer: Answer::CaughtUp(position),
            ..
        }) = self.next()
        else {
            panic!("the worker did not answer");
        };
        position
    }

    fn close_input(&mut self) {
        self.input = None;
    }

    /// Waits for the worker to exit by itself, and returns its exit code, everything it still said and its log.
    fn finish(mut self) -> (Option<i32>, Vec<Reply>, String) {
        let mut replies = Vec::new();
        while let Some(reply) = self.next() {
            replies.push(reply);
        }
        let mut log = String::new();
        self.process.stderr.take().unwrap().read_to_string(&mut log).unwrap();
        (self.process.wait().unwrap().code(), replies, log)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn add_many_rows(home: &Home) {
    rusqlite::Connection::open(home.data().database())
        .unwrap()
        .execute(
            "WITH RECURSIVE numbers (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < ?1)
             INSERT INTO model (change_number, name) SELECT 1, printf('model-%07d', n) FROM numbers",
            [MANY_ROWS],
        )
        .unwrap();
}

#[test]
fn it_answers_with_the_position_of_the_latest_commit() {
    let home = Home::new();
    let mut store = home.store();
    let mut worker = Worker::ready(&home);
    assert_eq!(
        worker.position(),
        CopyPosition {
            write_run: None,
            change_number: 0
        }
    );

    commit(&mut store, "first");
    let first = worker.position();
    commit(&mut store, "second");
    let second = worker.position();

    assert!(first.write_run.is_some());
    assert_eq!(first.write_run, second.write_run);
    assert!(first.change_number < second.change_number);
}

#[test]
fn standard_output_carries_only_replies() {
    let home = Home::new();
    let mut store = home.store();
    let mut worker = Worker::start(&home);
    for name in ["first", "second", "third"] {
        commit(&mut store, name);
        worker.ask();
    }
    let replies = [(); 4].map(|()| worker.next().unwrap());
    worker.close_input();

    let (code, rest, log) = worker.finish();

    assert!(matches!(
        replies,
        [
            Reply::Ready,
            Reply::Answered { .. },
            Reply::Answered { .. },
            Reply::Answered { .. }
        ]
    ));
    assert_eq!((code, rest), (Some(0), vec![]));
    assert!(log.contains("missing"), "{log}");
}

#[test]
fn a_rebuild_is_logged_without_paths_or_what_duckdb_said() {
    let home = Home::new();
    drop(home.store());
    fs::write(home.data().copy(), "not a database".repeat(5_000)).unwrap();
    let mut worker = Worker::ready(&home);

    worker.close_input();

    let (_, _, log) = worker.finish();
    let folder = home.path().file_name().unwrap().to_string_lossy().into_owned();
    assert!(log.contains("damaged"), "{log}");
    assert!(!log.contains(&folder) && !log.contains("IO Error"), "{log}");
    assert_eq!(logged_by("worker", &home.data()), log);
}

#[test]
fn it_exits_when_its_input_closes_while_idle() {
    let home = Home::new();
    drop(home.store());
    let mut worker = Worker::ready(&home);

    worker.close_input();

    let (code, replies, _) = worker.finish();
    assert_eq!((code, replies), (Some(0), vec![]));
}

#[test]
fn it_exits_when_its_input_closes_during_a_rebuild() {
    let home = Home::new();
    drop(home.store());
    add_many_rows(&home);
    let mut worker = Worker::start(&home);
    eventually("the rebuild starts", || home.data().copy().exists());

    worker.close_input();

    let (code, replies, _) = worker.finish();
    assert_eq!((code, replies), (Some(0), vec![]));
}

#[test]
fn it_exits_when_its_input_closes_during_a_request() {
    let home = Home::new();
    let mut store = home.store();
    let mut worker = Worker::ready(&home);
    add_many_rows(&home);
    commit(&mut store, "last");
    worker.ask();

    worker.close_input();

    let (code, replies, _) = worker.finish();
    assert_eq!((code, replies), (Some(0), vec![]));
}

#[test]
fn it_exits_even_if_nothing_reads_its_log() {
    let home = Home::new();
    drop(home.store());
    let mut worker = Worker::ready(&home);
    drop(worker.process.stderr.take());

    worker.input.as_mut().unwrap().write_all(b"\xFF\xFF\xFF\xFF").unwrap();

    assert_eq!(worker.process.wait().unwrap().code(), Some(1));
    assert!(logged_by("worker", &home.data()).contains("the worker can't go on"));
}

#[test]
fn a_request_it_cannot_read_ends_it_without_being_quoted() {
    let home = Home::new();
    drop(home.store());
    for request in [
        b"\x08\0\0\0\"secret\"".as_slice(),
        b"\xFF\xFF\xFF\xFF\"secret\"",
        b"secret secret secret",
    ] {
        let mut worker = Worker::ready(&home);

        worker.input.as_mut().unwrap().write_all(request).unwrap();

        let (code, replies, log) = worker.finish();
        assert_eq!((code, replies), (Some(1), vec![]), "{log}");
        assert!(!log.is_empty());
        assert!(!log.contains("secret"), "{log}");
    }
}

#[test]
fn a_request_cut_short_ends_it() {
    let home = Home::new();
    drop(home.store());
    let mut worker = Worker::ready(&home);
    worker.input.as_mut().unwrap().write_all(b"\x08\0\0\0\"").unwrap();

    worker.close_input();

    let (code, replies, _) = worker.finish();
    assert_eq!((code, replies), (Some(1), vec![]));
}

#[test]
fn a_copy_that_stays_in_use_is_reported() {
    let home = Home::new();
    drop(home.store());
    let _holder = Worker::ready(&home);

    let (code, replies, log) = Worker::start(&home).finish();

    assert_eq!((code, replies), (Some(1), vec![Reply::Failed(Failure::CopyInUse)]));
    assert!(log.contains("in use"), "{log}");
}
