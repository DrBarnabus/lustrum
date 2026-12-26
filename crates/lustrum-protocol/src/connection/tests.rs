use std::{
    fs,
    io::{Read, Write},
    sync::mpsc,
    thread,
};

use tempfile::TempDir;

use super::*;

/// More than any pipe or socket holds by itself.
pub const MUCH: usize = 8 * 1024 * 1024;

pub fn state_folder() -> TempDir {
    tempfile::tempdir().unwrap()
}

pub fn connected(folder: &Path) -> (Stream, Stream) {
    let listener = Listener::open(folder).unwrap();
    let client = Stream::connect(folder).unwrap();
    (client, listener.accept().unwrap())
}

pub fn assert_leads_to(listener: &Listener, spelling: &Path) {
    let client = Stream::connect(spelling).unwrap_or_else(|error| panic!("{}: {error}", spelling.display()));
    let service = listener.accept().unwrap();
    (&client).write_all(b"x").unwrap();
    (&service).read_exact(&mut [0]).unwrap();
}

#[test]
fn a_wait_for_one_side_does_not_hold_up_the_other() {
    let folder = state_folder();
    let (client, service) = connected(folder.path());

    thread::scope(|scope| {
        let reading = scope.spawn(|| {
            let mut received = [0; 6];
            (&service).read_exact(&mut received).unwrap();
            received
        });
        (&service).write_all(b"first").unwrap();
        let mut received = [0; 5];
        (&client).read_exact(&mut received).unwrap();
        assert_eq!(&received, b"first");
        assert!(!reading.is_finished());

        (&client).write_all(b"second").unwrap();
        assert_eq!(&reading.join().unwrap(), b"second");
    });
}

#[test]
fn closing_ends_what_other_threads_wait_for() {
    let folder = state_folder();
    for _ in 0..50 {
        for closes_client in [true, false] {
            let (client, service) = connected(folder.path());
            let side = if closes_client { &client } else { &service };
            thread::scope(|scope| {
                let (started, starts) = mpsc::channel();
                let writer_started = started.clone();
                let reading = scope.spawn(move || {
                    started.send(()).unwrap();
                    { side }.read(&mut [0])
                });
                let writing = scope.spawn(move || {
                    writer_started.send(()).unwrap();
                    { side }.write_all(&vec![0; MUCH])
                });
                starts.recv().unwrap();
                starts.recv().unwrap();

                side.close();

                assert!(matches!(reading.join().unwrap(), Ok(0) | Err(_)));
                writing.join().unwrap().unwrap_err();
            });
            assert!({ side }.write(b"more").is_err());
        }
    }
}

#[test]
fn what_was_written_can_be_read_after_the_other_side_has_gone() {
    let folder = state_folder();
    let (client, service) = connected(folder.path());

    (&service).write_all(b"goodbye").unwrap();
    drop(service);

    let mut received = Vec::new();
    (&client).read_to_end(&mut received).unwrap();
    assert_eq!(received, b"goodbye");
}

#[test]
fn a_large_message_arrives_whole() {
    let folder = state_folder();
    let (client, service) = connected(folder.path());
    let sent: Vec<u8> = (0..MUCH).map(|index| (index % 251) as u8).collect();

    let received = thread::scope(|scope| {
        scope.spawn(|| (&service).write_all(&sent).unwrap());
        let mut received = vec![0; MUCH];
        (&client).read_exact(&mut received).unwrap();
        received
    });

    assert!(received == sent);
}

#[test]
fn nothing_is_connected_to_where_no_service_runs() {
    let folder = state_folder();
    let is_not_running = |folder: &Path| matches!(Stream::connect(folder), Err(ConnectError::NotRunning));

    assert!(is_not_running(folder.path()));
    assert!(is_not_running(&folder.path().join("missing")));
}

#[test]
fn each_folder_has_a_service_of_its_own() {
    let folder = state_folder();
    let folders = ["one", "two", "one/state"].map(|name| folder.path().join(name));
    let listeners = folders.each_ref().map(|folder| {
        fs::create_dir(folder).unwrap();
        Listener::open(folder).unwrap()
    });

    for (listener, folder) in listeners.iter().zip(&folders) {
        assert_leads_to(listener, folder);
    }
}

#[test]
fn every_spelling_of_a_folder_leads_to_the_same_service() {
    let folder = state_folder();
    let state = folder.path().join("State");
    fs::create_dir(&state).unwrap();
    let listener = Listener::open(&state).unwrap();
    let mut spellings = vec![
        state.join(""),
        state.join("."),
        state.join("..").join("State"),
        fs::canonicalize(&state).unwrap(),
    ];
    #[cfg(windows)]
    spellings.extend([
        folder.path().join("STATE"),
        std::path::PathBuf::from(state.to_str().unwrap().to_lowercase().replace('\\', "/")),
    ]);
    #[cfg(unix)]
    {
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&state, &link).unwrap();
        spellings.push(link);
    }

    for spelling in &spellings {
        assert_leads_to(&listener, spelling);
    }
}

#[test]
fn a_service_can_start_while_a_client_of_the_last_one_is_still_there() {
    let folder = state_folder();
    let (_client, service) = connected(folder.path());
    drop(service);

    let listener = Listener::open(folder.path()).unwrap();

    assert_leads_to(&listener, folder.path());
}
