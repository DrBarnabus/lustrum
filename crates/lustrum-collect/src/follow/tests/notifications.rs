use std::cell::Cell;

use notify::{
    Config, Event, EventKind, RecommendedWatcher, Watcher,
    event::{CreateKind, DataChange, Flag, ModifyKind, RemoveKind, RenameMode},
};

use super::*;

fn reports(home: &Home, event: notify::Result<Event>) -> Vec<Report> {
    let mut reports = Vec::new();
    let collector = Collector::new(&home.source(), []);
    watcher::handle(&collector.watched(), event, |report| reports.push(report));
    reports
}

#[test]
fn lost_notifications_can_concern_anything() {
    let home = Home::new();
    let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);

    assert_eq!(
        reports(&home, Ok(lost.clone().add_path(home.path(MAIN)))),
        [Report::Unknown]
    );
    assert_eq!(reports(&home, Ok(lost)), [Report::Unknown]);
}

#[test]
fn an_error_matters_unless_it_is_only_about_what_holds_no_transcripts() {
    let home = Home::new();
    let session = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001";
    let results = home.path(&format!("{session}/tool-results/loop"));
    let subagents = home.path(&format!("{session}/subagents"));
    let refused = || notify::Error::io(io::ErrorKind::PermissionDenied.into());
    let out_of_watches = notify::Error::new(notify::ErrorKind::MaxFilesWatch);

    for (error, expected) in [
        (refused().add_path(results.clone()), vec![]),
        (notify::Error::generic("loop").add_path(results.clone()), vec![]),
        (
            refused().add_path(results.clone()).add_path(subagents.clone()),
            vec![Report::Failed],
        ),
        (refused().add_path(subagents), vec![Report::Failed]),
        (refused().add_path(home.path("projects")), vec![Report::Failed]),
        (refused().add_path(PathBuf::from("elsewhere")), vec![Report::Failed]),
        (refused(), vec![Report::Failed]),
        (out_of_watches.add_path(results), vec![Report::Failed]),
    ] {
        let described = format!("{error:?}");
        assert_eq!(reports(&home, Err(error)), expected, "{described}");
    }
}

#[test]
fn a_folder_counts_only_when_something_has_come_gone_or_been_renamed() {
    let home = Home::new();
    let folder = home.path("projects/C--dev-orchard");
    let changed = || Report::Changed(Change::Folder(folder.clone()));
    let on_folder = |kind| reports(&home, Ok(Event::new(kind).add_path(folder.clone())));

    for kind in [
        EventKind::Create(CreateKind::Folder),
        EventKind::Remove(RemoveKind::Any),
        EventKind::Modify(ModifyKind::Name(RenameMode::Any)),
        EventKind::Any,
    ] {
        assert_eq!(on_folder(kind), [changed()], "{kind:?}");
    }
    for kind in [ModifyKind::Any, ModifyKind::Data(DataChange::Any)] {
        assert_eq!(on_folder(EventKind::Modify(kind)), [], "{kind:?}");
    }
}

#[test]
fn both_names_of_something_that_was_renamed_count() {
    let home = Home::new();
    let renamed = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
        .add_path(home.path(MAIN))
        .add_path(home.path("projects"));

    assert_eq!(
        reports(&home, Ok(renamed)),
        [
            Report::Changed(Change::Transcript(home.path(MAIN))),
            Report::Changed(Change::Watched)
        ]
    );
}

#[test]
fn a_watcher_that_is_refused_for_a_moment_is_tried_three_times() {
    let tries = Cell::new(0);
    let starts_after = |refusals| {
        tries.set(0);
        let started = watcher::start_patiently(|| {
            tries.set(tries.get() + 1);
            assert!(tries.get() < 10, "it should have given up");
            if tries.get() <= refusals {
                return Err(notify::Error::new(notify::ErrorKind::WatchStartFailed));
            }
            RecommendedWatcher::new(|_: notify::Result<Event>| {}, Config::default())
        });
        (started.is_ok(), tries.get())
    };

    assert_eq!(starts_after(2), (true, 3));
    assert_eq!(starts_after(9), (false, 3));
}
