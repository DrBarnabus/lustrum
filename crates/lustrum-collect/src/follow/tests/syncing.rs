use std::{fs, iter, sync::mpsc::RecvError};

use super::{
    following::{Followed, LIMIT, NEVER, OTHER_MAIN, messages, reply, source, watched_by, without_sweeps},
    *,
};

const OTHER_SESSION: &str = "5e550000-0000-4000-8000-000000000002";

/// Looks at the source once, and never again by itself.
fn only_once() -> Options {
    let intervals = Intervals {
        poll: NEVER,
        ..without_sweeps()
    };
    watched_by(intervals, || Ok(()))
}

/// Has been read once.
fn followed(home: &Home, mode: SourceMode) -> Followed {
    let mut followed = Followed::start(home, mode, only_once());
    followed.until_read("msg_first");
    followed
}

/// Which messages had been stored by the time that a sync was done, or an error if it couldn't be.
fn sync(followed: &Followed, session: &str) -> Result<Vec<String>, RecvError> {
    let (sender, done) = mpsc::channel();
    followed
        .follower
        .sync(session, || true, move || sender.send(()).unwrap());
    done.recv()?;
    let news: Vec<_> = followed.news.try_iter().collect();
    Ok(news.iter().flat_map(messages).map(str::to_owned).collect())
}

#[test]
fn a_sync_stores_what_is_new_in_every_transcript_of_a_session() {
    for mode in [SourceMode::Watch, SourceMode::Poll] {
        let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
        let followed = followed(&home, mode);

        home.append(MAIN, reply(2, "msg_main"));
        home.write(OTHER_MAIN, reply(3, "msg_other").replace(SESSION, OTHER_SESSION));
        assert_eq!(sync(&followed, SESSION).unwrap(), ["msg_main"], "{mode:?}");

        home.write(SUBAGENT, text_of(&[Subagent.reply(4, "msg_new_subagent", &text())]));
        assert_eq!(sync(&followed, SESSION).unwrap(), ["msg_new_subagent"]);
        home.append(SUBAGENT, text_of(&[Subagent.reply(5, "msg_subagent", &text())]));
        assert_eq!(sync(&followed, SESSION).unwrap(), ["msg_subagent"]);
        assert!(sync(&followed, SESSION).unwrap().is_empty());
        followed.stop();
    }
}

#[test]
fn a_sync_that_finds_nothing_new_tells_nothing() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let mut followed = followed(&home, SourceMode::Watch);
    // That everything has been read.
    assert!(matches!(followed.next(), News::Status(Status::Online(online)) if online.is_complete));

    for session in [SESSION, OTHER_SESSION] {
        let (sender, done) = mpsc::channel();
        followed
            .follower
            .sync(session, || true, move || sender.send(()).unwrap());
        done.recv_timeout(LIMIT).unwrap();
    }

    assert_eq!(
        followed.news.recv_timeout(Duration::from_millis(50)),
        Err(RecvTimeoutError::Timeout)
    );
    followed.stop();
}

#[test]
fn a_sync_finds_a_session_that_is_not_known_yet() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let followed = followed(&home, SourceMode::Watch);

    assert!(sync(&followed, OTHER_SESSION).unwrap().is_empty());
    let subagent = SUBAGENT.replace("orchard", "hedge").replace(SESSION, OTHER_SESSION);
    home.write(&subagent, text_of(&[Subagent.reply(2, "msg_subagent", &text())]));
    assert_eq!(sync(&followed, OTHER_SESSION).unwrap(), ["msg_subagent"]);
    home.write(OTHER_MAIN, reply(3, "msg_main"));
    assert_eq!(sync(&followed, OTHER_SESSION).unwrap(), ["msg_main"]);
    followed.stop();
}

#[test]
fn a_sync_finds_what_a_known_session_has_in_another_project() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let followed = followed(&home, SourceMode::Watch);
    let elsewhere = |path: &str| path.replace("orchard", "hedge");

    home.write(&elsewhere(MAIN), reply(2, "msg_main"));
    assert_eq!(sync(&followed, SESSION).unwrap(), ["msg_main"]);
    home.write(
        &elsewhere(SUBAGENT),
        text_of(&[Subagent.reply(3, "msg_subagent", &text())]),
    );
    assert_eq!(sync(&followed, SESSION).unwrap(), ["msg_subagent"]);

    fs::remove_file(home.path(MAIN)).unwrap();
    home.append(&elsewhere(MAIN), reply(4, "msg_last"));
    assert_eq!(sync(&followed, SESSION).unwrap(), ["msg_last"]);
    followed.stop();
}

#[test]
fn an_id_that_is_a_path_leads_nowhere() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    home.write("elsewhere.jsonl", reply(2, "msg_elsewhere"));
    let followed = followed(&home, SourceMode::Watch);

    for id in ["../../elsewhere", r"..\..\elsewhere", "", ".", ".."] {
        assert!(sync(&followed, id).unwrap().is_empty(), "{id:?}");
    }
    followed.stop();
}

#[test]
fn a_sync_is_not_done_if_something_cannot_be_read() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let followed = followed(&home, SourceMode::Watch);
    home.append(MAIN, reply(2, "msg_second"));

    let unreadable = Unreadable::make(&home.path(MAIN));
    assert!(sync(&followed, SESSION).is_err());

    drop(unreadable);
    assert_eq!(sync(&followed, SESSION).unwrap(), ["msg_second"]);
    followed.stop();
}

#[test]
fn a_source_that_cannot_be_reached_does_not_keep_a_sync_waiting() {
    let home = Home::new();
    fs::remove_dir_all(home.root()).unwrap();
    let intervals = Intervals {
        shortest_pause: NEVER,
        longest_pause: NEVER,
        ..Intervals::default()
    };
    let mut followed = Followed::start(&home, SourceMode::Watch, watched_by(intervals, || Ok(())));
    assert_eq!(followed.next(), News::Status(Status::Offline));

    assert!(sync(&followed, SESSION).is_err());
    followed.stop();
}

/// A follower that waits each time after it has handed over messages.
struct Halting {
    follower: Follower,
    news: Receiver<News>,
    release: mpsc::Sender<()>,
}

impl Halting {
    fn start(home: &Home, options: Options) -> Self {
        let (release, released) = mpsc::channel::<()>();
        let (sender, news) = mpsc::channel();
        let hand_over = move |news: News| {
            let must_wait = !messages(&news).is_empty();
            sender.send(news).unwrap();
            if must_wait { released.recv() } else { Ok(()) }
        };
        let follower = Follower::start_with(options, &source(home, SourceMode::Watch), [], hand_over).unwrap();
        Self {
            follower,
            news,
            release,
        }
    }

    fn next_messages(&self) -> Vec<String> {
        loop {
            let news = self.news.recv_timeout(LIMIT).unwrap();
            if !messages(&news).is_empty() {
                return messages(&news).into_iter().map(str::to_owned).collect();
            }
        }
    }

    fn release(&self) {
        self.release.send(()).unwrap();
    }
}

#[test]
fn a_sync_that_was_asked_for_during_an_import_is_done_after_it() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let halting = Halting::start(&home, only_once());
    halting.next_messages();

    let (sender, done) = mpsc::channel();
    halting
        .follower
        .sync(SESSION, || true, move || sender.send(()).unwrap());
    assert_eq!(
        done.recv_timeout(Duration::from_millis(50)),
        Err(RecvTimeoutError::Timeout)
    );

    halting.release();
    done.recv_timeout(LIMIT).unwrap();
}

#[test]
fn a_sync_and_a_reindex_that_overlap_are_both_done() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let halting = Halting::start(&home, watched_by(without_sweeps(), || Ok(())));
    halting.next_messages();

    halting.follower.read_again(..);
    let (sender, done) = mpsc::channel();
    halting
        .follower
        .sync(SESSION, || true, move || sender.send(()).unwrap());
    home.append(MAIN, reply(2, "msg_second"));
    halting.release();
    assert_eq!(halting.next_messages(), ["msg_first", "msg_second"]);
    halting.release();
    done.recv_timeout(LIMIT).unwrap();
    while halting.news.recv_timeout(LIMIT).unwrap() != (News::HasReadAgain { calls: 1 }) {}

    halting.follower.read_again(..);
    halting.next_messages();
    let (sender, done) = mpsc::channel();
    home.append(MAIN, reply(3, "msg_third"));
    halting
        .follower
        .sync(SESSION, || true, move || sender.send(()).unwrap());
    halting.release();
    assert_eq!(halting.next_messages(), ["msg_third"]);
    halting.release();
    done.recv_timeout(LIMIT).unwrap();
}

#[test]
fn syncs_of_one_session_are_done_together_and_unwanted_ones_not_at_all() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let halting = Halting::start(&home, only_once());
    halting.next_messages();
    home.append(MAIN, reply(2, "msg_second"));
    home.write(OTHER_MAIN, reply(3, "msg_other"));

    let (sender, done) = mpsc::channel();
    for number in 0..50 {
        let sender = sender.clone();
        let is_wanted = move || number % 2 == 0;
        halting
            .follower
            .sync(SESSION, is_wanted, move || sender.send(number).unwrap());
        halting
            .follower
            .sync(OTHER_SESSION, || false, || panic!("nobody wants it"));
    }
    drop(sender);
    halting.release();

    assert_eq!(halting.next_messages(), ["msg_second"]);
    assert_eq!(done.try_recv(), Err(mpsc::TryRecvError::Empty));
    // It would have to wait for this once more if it looked again.
    home.append(MAIN, reply(4, "msg_third"));
    halting.release();
    let done: Vec<_> = iter::from_fn(|| done.recv_timeout(LIMIT).ok()).collect();
    assert_eq!(done, (0..50).step_by(2).collect::<Vec<_>>());
    assert!(halting.news.try_iter().all(|news| messages(&news).is_empty()));
}

#[test]
fn other_changes_are_read_between_syncs() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let ids: Vec<_> = (3..9)
        .map(|number| format!("5e550000-0000-4000-8000-00000000000{number}"))
        .collect();
    let path = |id: &str| MAIN.replace(SESSION, id);
    let (reporter_sender, reporters) = mpsc::channel::<Reporter>();
    let options = Options {
        intervals: Intervals {
            gathering: Duration::ZERO,
            ..without_sweeps()
        },
        start_watcher: Box::new(move |_, reporter| {
            reporter_sender.send(reporter.clone()).unwrap();
            Ok(Box::new(()))
        }),
    };
    let halting = Halting::start(&home, options);
    halting.next_messages();
    for id in &ids {
        home.write(&path(id), reply(2, &format!("msg_{id}")).replace(SESSION, id));
        halting.follower.sync(id, || true, || ());
    }
    home.write(OTHER_MAIN, reply(3, "msg_other"));
    let reporter = reporters.recv_timeout(LIMIT).unwrap();
    reporter.send(Report::Changed(Change::Transcript(home.path(OTHER_MAIN))));

    let mut read = Vec::new();
    for _ in 0..=ids.len() {
        halting.release();
        read.extend(halting.next_messages());
    }
    halting.release();

    assert_eq!(read.len(), ids.len() + 1);
    let turn = read.iter().position(|message| message == "msg_other").unwrap();
    assert!(turn <= 2, "{read:?}");
}
