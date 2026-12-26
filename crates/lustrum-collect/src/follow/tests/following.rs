use std::{fs, path::Path, sync::mpsc::RecvTimeoutError};

use lustrum_model::SourceMode;

use super::*;

/// Only a broken test waits for this long.
pub const LIMIT: Duration = Duration::from_secs(60);
pub const NEVER: Duration = Duration::from_secs(24 * 60 * 60);
const SHORT: Duration = Duration::from_millis(20);

pub const OTHER_MAIN: &str = "projects/C--dev-hedge/5e550000-0000-4000-8000-000000000002.jsonl";

const WATCHING: Following = Following::Watching;

/// Sweeps only at the start, so that everything else must have been noticed in another way.
pub fn without_sweeps() -> Intervals {
    Intervals {
        sweep_when_watching: NEVER,
        sweep_when_polling: NEVER,
        poll: SHORT,
        shortest_pause: SHORT,
        longest_pause: SHORT * 5,
        ..Intervals::default()
    }
}

fn often() -> Intervals {
    Intervals {
        sweep_when_watching: SHORT,
        sweep_when_polling: SHORT,
        ..without_sweeps()
    }
}

pub fn watched_by(intervals: Intervals, start_watcher: impl FnMut() -> notify::Result<()> + Send + 'static) -> Options {
    let mut start_watcher = start_watcher;
    Options {
        intervals,
        start_watcher: Box::new(move |_, _| start_watcher().map(|()| Box::new(()) as Box<dyn Any>)),
    }
}

fn reporting(intervals: Intervals) -> (Options, Receiver<Reporter>) {
    let (sender, reporters) = mpsc::channel();
    let options = Options {
        intervals,
        start_watcher: Box::new(move |_, reporter| {
            sender.send(reporter.clone()).unwrap();
            Ok(Box::new(()))
        }),
    };
    (options, reporters)
}

pub fn source(home: &Home, mode: SourceMode) -> Source {
    Source { mode, ..home.source() }
}

/// Before everything it has is stored.
fn online(following: Following) -> News {
    with_everything_stored(following, false)
}

fn complete(following: Following) -> News {
    with_everything_stored(following, true)
}

fn with_everything_stored(following: Following, is_complete: bool) -> News {
    News::Status(Status::Online(Online {
        following,
        failures: vec![],
        unread_files: vec![],
        has_sessions_folder: true,
        is_complete,
    }))
}

pub struct Followed {
    pub follower: Follower,
    pub news: Receiver<News>,
    /// The last that was told.
    following: Option<Following>,
}

impl Followed {
    pub fn start(home: &Home, mode: SourceMode, options: Options) -> Self {
        let mut database = home.database();
        let stored = database.items();
        let (sender, news) = mpsc::channel();
        let hand_over = move |news| {
            if let News::Collected(collected) = &news {
                database.store(collected).unwrap();
            }
            sender.send(news)
        };
        Self {
            follower: Follower::start_with(options, &source(home, mode), stored, hand_over).unwrap(),
            news,
            following: None,
        }
    }

    #[track_caller]
    pub fn next(&mut self) -> News {
        let news = self.news.recv_timeout(LIMIT).expect("there should be news");
        if let News::Status(Status::Online(Online { following, .. })) = news {
            self.following = Some(following);
        }
        news
    }

    #[track_caller]
    fn until(&mut self, mut is_awaited: impl FnMut(&News) -> bool) -> News {
        loop {
            let news = self.next();
            if is_awaited(&news) {
                return news;
            }
        }
    }

    #[track_caller]
    fn until_told(&mut self, status: &News) {
        self.until(|news| news == status);
    }

    #[track_caller]
    pub fn until_read(&mut self, message: &str) {
        self.until(|news| messages(news).contains(&message));
    }

    #[track_caller]
    fn until_gone(&mut self, item: &str) {
        self.until(
            |news| matches!(news, News::Collected(Collected::Gone(items)) if items.iter().any(|gone| gone == item)),
        );
    }

    /// Waits until its thread has ended.
    pub fn stop(self) {
        let gate = Arc::downgrade(&self.follower.gate.0);
        drop(self.follower);
        while let Ok(news) = self.news.try_recv() {
            drop(news);
        }
        assert_eq!(self.news.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        let start = Instant::now();
        while gate.strong_count() > 0 {
            assert!(start.elapsed() < LIMIT, "its thread should end");
            thread::sleep(Duration::from_millis(1));
        }
    }
}

pub fn messages(news: &News) -> Vec<&str> {
    let News::Collected(Collected::Read(items)) = news else {
        return vec![];
    };
    let messages = items.iter().flat_map(|item| &item.batch.messages);
    messages.map(|message| message.id.as_str()).collect()
}

pub fn reply(second: u32, message: &str) -> String {
    text_of(&[Main.reply(second, message, &text())])
}

/// Adds a file, appends to it, adds a subagent in a new folder, and deletes a file.
#[track_caller]
fn assert_changes_are_noticed(home: &Home, followed: &mut Followed) {
    followed.until_read("msg_first");

    for second in 2..5 {
        let message = format!("msg_{second}");
        home.append(MAIN, reply(second, &message));
        followed.until_read(&message);
    }
    home.write(OTHER_MAIN, reply(5, "msg_new_project"));
    followed.until_read("msg_new_project");
    home.write(SUBAGENT, text_of(&[Subagent.reply(6, "msg_subagent", &text())]));
    followed.until_read("msg_subagent");
    home.write(SUBAGENT_METADATA, agent_metadata());
    followed.until(|news| {
        matches!(news, News::Collected(Collected::Read(items))
            if items.iter().any(|item| item.batch.threads.iter().any(|thread| thread.subagent_type.is_some())))
    });
    home.append(SUBAGENT, text_of(&[Subagent.reply(7, "msg_subagent_again", &text())]));
    followed.until_read("msg_subagent_again");
    home.remove(OTHER_MAIN);
    followed.until_gone(OTHER_MAIN);
}

#[test]
fn only_a_remote_source_in_the_automatic_mode_is_polled_unasked() {
    let polled = |reason| Following::Polling(reason);
    for (mode, is_remote, expected) in [
        (SourceMode::Auto, false, WATCHING),
        (SourceMode::Auto, true, polled(PollReason::RemoteFileSystem)),
        (SourceMode::Watch, true, WATCHING),
        (SourceMode::Poll, false, polled(PollReason::Configured)),
    ] {
        let volume = Volume {
            is_remote,
            lists_open_files_exactly: true,
        };
        assert_eq!(
            choose_following(mode, false, || Ok(volume)).unwrap(),
            expected,
            "{mode:?}"
        );
    }
}

#[test]
fn the_operating_system_reports_changes_to_a_watched_source() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let options = Options {
        intervals: without_sweeps(),
        ..Options::default()
    };
    let mut followed = Followed::start(&home, SourceMode::Auto, options);
    assert_eq!(followed.next(), online(WATCHING));

    assert_changes_are_noticed(&home, &mut followed);

    assert_eq!(followed.following, Some(WATCHING));
    followed.stop();
}

#[test]
fn a_polled_source_is_read_without_any_notification() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let options = watched_by(without_sweeps(), || panic!("it isn't watched"));
    let mut followed = Followed::start(&home, SourceMode::Poll, options);
    assert_eq!(followed.next(), online(Following::Polling(PollReason::Configured)));

    assert_changes_are_noticed(&home, &mut followed);

    followed.stop();
}

#[test]
fn a_projects_folder_that_appears_or_is_replaced_is_watched() {
    let home = Home::new();
    home.remove("projects");
    let options = Options {
        intervals: without_sweeps(),
        ..Options::default()
    };
    let mut followed = Followed::start(&home, SourceMode::Watch, options);
    let without_folder = |is_complete| {
        News::Status(Status::Online(Online {
            following: WATCHING,
            failures: vec![],
            unread_files: vec![],
            has_sessions_folder: false,
            is_complete,
        }))
    };
    assert_eq!(followed.next(), without_folder(false));
    assert_eq!(followed.next(), without_folder(true));

    for (round, message) in ["msg_first", "msg_second"].into_iter().enumerate() {
        home.write(MAIN, reply(1, message));
        followed.until_read(message);
        for second in 2..4 {
            let message = format!("{message}_{second}");
            home.append(MAIN, reply(second, &message));
            followed.until_read(&message);
        }
        rename_when_possible(&home.path("projects"), &home.path(&format!("old-{round}")));
        followed.until_told(&without_folder(true));
    }

    assert_eq!(followed.following, Some(WATCHING));
    followed.stop();
}

#[test]
fn a_source_that_cannot_be_watched_is_polled() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let refuse = || Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch));
    let mut followed = Followed::start(&home, SourceMode::Auto, watched_by(without_sweeps(), refuse));

    assert_eq!(followed.next(), online(Following::Polling(PollReason::CannotWatch)));
    assert_changes_are_noticed(&home, &mut followed);

    followed.stop();
}

/// macOS starts a watcher without opening the folder.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_watcher_that_cannot_see_the_projects_does_not_start() {
    let home = Home::new();
    let watched = Collector::new(&home.source(), []).watched();
    let (signals, _received) = mpsc::channel();
    let reporter = Reporter { watcher: 1, signals };
    let _unreadable = Unreadable::make(&home.path("projects"));

    assert!(watcher::start(&watched, &reporter).is_err());
}

#[test]
fn a_source_whose_watcher_fails_later_is_polled() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let (options, reporters) = reporting(without_sweeps());
    let mut followed = Followed::start(&home, SourceMode::Auto, options);
    followed.until_read("msg_first");
    assert_eq!(followed.following, Some(WATCHING));
    let reporter = reporters.recv_timeout(LIMIT).unwrap();

    home.append(MAIN, reply(2, "msg_lost"));
    reporter.send(Report::Unknown);
    followed.until_read("msg_lost");
    reporter.send(Report::Failed);

    followed.until_told(&complete(Following::Polling(PollReason::CannotWatch)));
    home.append(MAIN, reply(3, "msg_polled"));
    followed.until_read("msg_polled");
    followed.stop();
}

#[test]
fn a_watcher_that_was_replaced_has_no_more_say() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let (options, reporters) = reporting(without_sweeps());
    let mut followed = Followed::start(&home, SourceMode::Auto, options);
    followed.until_read("msg_first");
    let replaced = reporters.recv_timeout(LIMIT).unwrap();
    replaced.send(Report::Changed(Change::Watched));
    let current = reporters.recv_timeout(LIMIT).unwrap();

    replaced.send(Report::Failed);
    // The first can be read before that report is noticed.
    for message in ["msg_second", "msg_third"] {
        home.append(MAIN, reply(2, message));
        current.send(Report::Unknown);
        followed.until_read(message);
    }

    assert_eq!(followed.following, Some(WATCHING));
    followed.stop();
}

#[test]
fn a_change_that_was_reported_before_a_sweep_found_it_was_not_missed() {
    let home = Home::with(MAIN, &[Main.reply(0, "msg_0", &text())]);
    let intervals = Intervals {
        notification: Duration::ZERO,
        gathering: NEVER,
        ..often()
    };
    let (options, reporters) = reporting(intervals);
    let (release, released) = mpsc::channel();
    let (sender, told) = mpsc::channel();
    let hand_over = move |news: News| {
        let must_wait = !messages(&news).is_empty();
        sender.send(news).unwrap();
        if must_wait { released.recv() } else { Ok(()) }
    };
    let _follower = Follower::start_with(options, &source(&home, SourceMode::Watch), [], hand_over).unwrap();
    let reporter = reporters.recv_timeout(LIMIT).unwrap();

    assert_eq!(told.recv_timeout(LIMIT).unwrap(), online(WATCHING));
    for second in 0..5 {
        if second == 1 {
            assert_eq!(told.recv_timeout(LIMIT).unwrap(), complete(WATCHING));
        }
        assert_eq!(messages(&told.recv_timeout(LIMIT).unwrap()), [format!("msg_{second}")]);
        home.append(MAIN, reply(second + 1, &format!("msg_{}", second + 1)));
        reporter.send(Report::Changed(Change::Transcript(home.path(MAIN))));
        release.send(()).unwrap();
    }
    // Otherwise the follower couldn't stop while it hands over the last one.
    drop(release);
}

#[test]
fn a_change_that_the_watcher_never_reports_is_found_and_ends_watching_for_good() {
    const MISSED_CHANGE: Following = Following::Polling(PollReason::MissedChange);

    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let intervals = Intervals {
        notification: Duration::ZERO,
        ..often()
    };
    let (options, reporters) = reporting(intervals);
    let mut followed = Followed::start(&home, SourceMode::Auto, options);
    followed.until_read("msg_first");
    assert_eq!(followed.following, Some(WATCHING));

    // One that is written while a sweep runs isn't proof.
    for second in 2..500 {
        let message = format!("msg_{second}");
        home.append(MAIN, reply(second, &message));
        followed.until_read(&message);
        if followed.following == Some(MISSED_CHANGE) {
            break;
        }
    }
    assert_eq!(followed.following, Some(MISSED_CHANGE));

    reporters.recv_timeout(LIMIT).unwrap().send(Report::Failed);
    // The first can be read before that report is noticed.
    for message in ["msg_polled", "msg_polled_again"] {
        home.append(MAIN, reply(600, message));
        followed.until_read(message);
    }
    assert_eq!(followed.following, Some(MISSED_CHANGE));

    let away = home.root().with_extension("away");
    rename_when_possible(&home.root(), &away);
    followed.until_told(&News::Status(Status::Offline));
    rename_when_possible(&away, &home.root());
    assert_eq!(followed.next(), online(MISSED_CHANGE));
    followed.stop();
}

#[test]
fn an_unreachable_source_is_tried_again_until_it_is_back() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let away = home.root().with_extension("away");
    fs::rename(home.root(), &away).unwrap();
    let options = watched_by(often(), || Ok(()));
    let mut followed = Followed::start(&home, SourceMode::Poll, options);
    let polling = online(Following::Polling(PollReason::Configured));
    assert_eq!(followed.next(), News::Status(Status::Offline));

    fs::rename(&away, home.root()).unwrap();
    followed.until_told(&polling);
    followed.until_read("msg_first");
    rename_when_possible(&home.root(), &away);
    followed.until_told(&News::Status(Status::Offline));
    fs::write(
        away.join("projects").join("C--dev-orchard").join("5e55.jsonl"),
        reply(2, "msg_away"),
    )
    .unwrap();
    rename_when_possible(&away, &home.root());

    assert_eq!(followed.next(), polling);
    followed.until_read("msg_away");
    followed.stop();
}

#[test]
fn a_source_whose_projects_cannot_be_listed_is_only_offline() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let unreadable = Unreadable::make(&home.path("projects"));
    let options = watched_by(without_sweeps(), || panic!("it isn't watched"));
    let mut followed = Followed::start(&home, SourceMode::Poll, options);
    assert_eq!(followed.next(), News::Status(Status::Offline));

    drop(unreadable);

    assert_eq!(followed.next(), online(Following::Polling(PollReason::Configured)));
    followed.until_read("msg_first");
    followed.stop();
}

#[test]
fn a_source_that_goes_just_before_its_status_is_told_is_only_offline() {
    let home = Home::new();
    let root = home.root();
    let vanish = move || {
        fs::remove_dir_all(&root).unwrap();
        Ok(())
    };
    let mut followed = Followed::start(&home, SourceMode::Watch, watched_by(without_sweeps(), vanish));

    assert_eq!(followed.next(), News::Status(Status::Offline));
    followed.stop();
}

/// Windows refuses for as long as anything in the folder is open.
fn rename_when_possible(from: &Path, to: &Path) {
    let start = Instant::now();
    while let Err(error) = fs::rename(from, to) {
        assert!(start.elapsed() < LIMIT, "{error}");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_slow_and_an_unreachable_source_hold_up_no_other() {
    let homes = [(); 3].map(|()| Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]));
    let [watched, slow, missing] = &homes;
    fs::remove_dir_all(missing.root()).unwrap();
    let options = || Options {
        intervals: without_sweeps(),
        ..Options::default()
    };
    let (release, released) = mpsc::channel::<()>();
    let (sender, slow_news) = mpsc::channel();
    let hand_over = move |news| {
        sender.send(news).unwrap();
        released.recv()
    };
    let slow = Follower::start_with(options(), &source(slow, SourceMode::Poll), [], hand_over).unwrap();
    let mut missing = Followed::start(missing, SourceMode::Poll, options());
    assert_eq!(missing.next(), News::Status(Status::Offline));
    assert_eq!(
        slow_news.recv_timeout(LIMIT).unwrap(),
        online(Following::Polling(PollReason::Configured))
    );

    let mut followed = Followed::start(watched, SourceMode::Auto, options());
    assert_changes_are_noticed(watched, &mut followed);
    assert_eq!(followed.following, Some(WATCHING));
    assert!(slow_news.try_recv().is_err());

    release.send(()).unwrap();
    let news = slow_news.recv_timeout(LIMIT).unwrap();
    assert_eq!(messages(&news), ["msg_first"]);
    drop(release);
    drop(slow);
    followed.stop();
    missing.stop();
}

#[test]
fn stopping_leaves_no_half_import() {
    let home = Home::new();
    for file in 0..40 {
        let path = OTHER_MAIN.replace("0002.jsonl", &format!("{file:04}.jsonl"));
        let lines: Vec<_> = (0..60)
            .map(|second| Main.reply(second, &format!("msg_{file}_{second}"), &text()))
            .collect();
        home.write(&path, text_of(&lines));
    }
    let (sender, news) = mpsc::channel();
    let mut database = home.database();
    let hand_over = move |news| {
        if let News::Collected(collected) = &news {
            database.store(collected).unwrap();
            sender.send(()).unwrap();
        }
        Ok::<_, Infallible>(())
    };
    let follower = Follower::start(&source(&home, SourceMode::Poll), [], hand_over).unwrap();
    news.recv_timeout(LIMIT).unwrap();

    drop(follower);

    while news.try_recv().is_ok() {}
    assert_eq!(news.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    let mut database = home.database();
    database.import();
    assert_eq!(database.facts(), home.facts_when_imported_at_once());
}

#[test]
fn a_source_that_waits_to_be_tried_again_stops_at_once() {
    let home = Home::new();
    fs::remove_dir_all(home.root()).unwrap();
    let intervals = Intervals {
        shortest_pause: NEVER,
        longest_pause: NEVER,
        ..Intervals::default()
    };
    let options = watched_by(intervals, || Ok(()));
    let mut followed = Followed::start(&home, SourceMode::Watch, options);
    assert_eq!(followed.next(), News::Status(Status::Offline));

    followed.stop();
}

#[test]
fn everything_is_read_again_when_asked_and_only_then() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let mut followed = Followed::start(&home, SourceMode::Watch, watched_by(without_sweeps(), || Ok(())));
    followed.until_told(&complete(WATCHING));

    for _ in 0..2 {
        followed.follower.read_again(..);
        assert_eq!(messages(&followed.next()), ["msg_first"]);
        assert_eq!(followed.next(), News::HasReadAgain { calls: 1 });
    }

    assert_eq!(followed.news.recv_timeout(SHORT * 5), Err(RecvTimeoutError::Timeout));
    assert_eq!(followed.following, Some(WATCHING));
    followed.stop();
}

#[test]
fn news_that_is_refused_is_told_again() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let (sender, told) = mpsc::channel();
    let mut refused = Vec::new();
    let hand_over = move |news: News| {
        let is_new = !refused.contains(&news);
        sender.send(news.clone()).unwrap();
        if is_new {
            refused.push(news);
            return Err(());
        }
        Ok(())
    };
    let options = watched_by(without_sweeps(), || Ok(()));
    let _follower = Follower::start_with(options, &source(&home, SourceMode::Watch), [], hand_over).unwrap();

    let mut told = (0..4).map(|_| told.recv_timeout(LIMIT).unwrap());

    assert_eq!(told.next(), Some(online(WATCHING)));
    assert_eq!(told.next(), Some(online(WATCHING)));
    for _ in 0..2 {
        assert_eq!(messages(&told.next().unwrap()), ["msg_first"]);
    }
}

#[test]
fn a_pause_is_short_again_once_everything_was_read() {
    let home = Home::with(MAIN, &[]);
    let (sender, stored) = mpsc::channel();
    let mut is_refused = false;
    let hand_over = move |news: News| {
        if messages(&news).is_empty() {
            return Ok(());
        }
        is_refused = !is_refused;
        if is_refused {
            return Err(());
        }
        sender.send(news).map_err(drop)
    };
    let intervals = Intervals {
        longest_pause: NEVER,
        ..often()
    };
    let options = watched_by(intervals, || Ok(()));
    let _follower = Follower::start_with(options, &source(&home, SourceMode::Watch), [], hand_over).unwrap();

    // If each pause were twice as long as the one before, the last would be over the limit.
    let limit = Duration::from_secs(20);
    for second in 1..=11 {
        let message = format!("msg_{second}");
        home.append(MAIN, reply(second, &message));
        assert_eq!(messages(&stored.recv_timeout(limit).unwrap()), [message]);
    }
}

#[test]
fn a_file_that_cannot_be_read_is_told_and_tried_again() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let unreadable = Unreadable::make(&home.path(MAIN));
    let mut followed = Followed::start(&home, SourceMode::Watch, watched_by(without_sweeps(), || Ok(())));

    let status = followed.until(|news| *news != online(WATCHING));
    let News::Status(Status::Online(Online {
        failures,
        is_complete: true,
        ..
    })) = status
    else {
        panic!("{status:?}");
    };
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].path, MAIN);

    drop(unreadable);
    followed.until_read("msg_first");
    assert_eq!(followed.next(), complete(WATCHING));
    followed.stop();
}

#[test]
fn a_source_is_complete_once_everything_it_had_when_it_came_online_is_stored() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    home.write(OTHER_MAIN, reply(2, "msg_second"));
    let (options, polling) = (
        watched_by(often(), || Ok(())),
        Following::Polling(PollReason::Configured),
    );
    let mut followed = Followed::start(&home, SourceMode::Poll, options);

    let mut read = 0;
    let told = followed.until(|news| {
        read += messages(news).len();
        *news == complete(polling)
    });
    assert_eq!((told, read), (complete(polling), 2));

    let away = home.root().with_extension("away");
    rename_when_possible(&home.root(), &away);
    followed.until_told(&News::Status(Status::Offline));
    rename_when_possible(&away, &home.root());
    assert_eq!(followed.next(), online(polling));
    assert_eq!(followed.next(), complete(polling));
    followed.stop();
}

#[test]
fn a_source_that_could_not_be_stored_in_full_is_not_complete() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let (sender, told) = mpsc::channel();
    let mut can_store_second = false;
    let hand_over = move |news: News| {
        let is_refused = messages(&news) == ["msg_second"] && !can_store_second;
        can_store_second |= is_refused;
        sender.send(news).unwrap();
        if is_refused { Err(()) } else { Ok(()) }
    };
    let options = watched_by(often(), || Ok(()));
    let _follower = Follower::start_with(options, &source(&home, SourceMode::Watch), [], hand_over).unwrap();
    let next = || told.recv_timeout(LIMIT).unwrap();
    assert_eq!(next(), online(WATCHING));
    assert_eq!(messages(&next()), ["msg_first"]);
    assert_eq!(next(), complete(WATCHING));

    home.append(MAIN, reply(2, "msg_second"));

    assert_eq!(messages(&next()), ["msg_second"]);
    assert_eq!(next(), online(WATCHING));
    assert_eq!(messages(&next()), ["msg_second"]);
    assert_eq!(next(), complete(WATCHING));
}

#[test]
fn calls_to_read_again_that_come_during_a_look_are_carried_out_together_after_it() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let (sender, told) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let hand_over = move |news: News| {
        let must_wait = !messages(&news).is_empty();
        sender.send(news).unwrap();
        if must_wait { released.recv() } else { Ok(()) }
    };
    let options = watched_by(without_sweeps(), || Ok(()));
    let follower = Follower::start_with(options, &source(&home, SourceMode::Watch), [], hand_over).unwrap();
    let next = || told.recv_timeout(LIMIT).unwrap();
    assert_eq!(next(), online(WATCHING));
    assert_eq!(messages(&next()), ["msg_first"]);
    let left = follower.progress().remaining().unwrap();
    assert_eq!(
        (left.files, left.bytes),
        (1, fs::metadata(home.path(MAIN)).unwrap().len())
    );

    for _ in 0..3 {
        follower.read_again(..);
    }
    release.send(()).unwrap();

    assert_eq!(next(), complete(WATCHING));
    assert_eq!(messages(&next()), ["msg_first"]);
    release.send(()).unwrap();
    assert_eq!(next(), News::HasReadAgain { calls: 3 });
    assert_eq!(told.recv_timeout(SHORT * 5), Err(RecvTimeoutError::Timeout));
    assert_eq!(follower.progress().remaining(), None);
}

#[test]
fn a_source_that_is_offline_is_read_again_once_it_is_back() {
    let home = Home::with(MAIN, &[Main.reply(1, "msg_first", &text())]);
    let mut followed = Followed::start(&home, SourceMode::Watch, watched_by(often(), || Ok(())));
    followed.until_told(&complete(WATCHING));
    let away = home.root().with_extension("away");
    rename_when_possible(&home.root(), &away);
    followed.until_told(&News::Status(Status::Offline));

    followed.follower.read_again(..);
    rename_when_possible(&away, &home.root());

    assert_eq!(followed.next(), online(WATCHING));
    assert_eq!(messages(&followed.next()), ["msg_first"]);
    assert_eq!(followed.next(), News::HasReadAgain { calls: 1 });
    assert_eq!(followed.next(), complete(WATCHING));
    followed.stop();
}
