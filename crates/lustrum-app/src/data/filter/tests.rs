use std::{fs, path::Path, time::Duration};

use gpui_kit::{Entity, TestAppContext};
use lustrum_model::{Period, ProjectKey};
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::data::{
    Data, Surroundings,
    stand_in::{SetClock, StandIn, in_folder, pass},
};

struct App<'a> {
    filter: Entity<SharedFilter>,
    data: Data,
    changes: async_channel::Receiver<()>,
    cx: &'a TestAppContext,
}

impl<'a> App<'a> {
    fn start(clock: &SetClock, folder: &Path, cx: &'a TestAppContext) -> Self {
        let surroundings = Surroundings {
            clock: clock.clock(),
            state_folder: in_folder(folder.to_owned()),
            ..StandIn::default().surroundings()
        };
        let data = cx.update(|cx| Data::new(surroundings, cx));
        cx.run_until_parked();
        let (told, changes) = async_channel::unbounded();
        let subscribe = |cx: &mut gpui_kit::App| {
            cx.subscribe(&data.filter, move |_, _: &FilterChanged, _| {
                let _ = told.try_send(());
            })
            .detach();
        };
        cx.update(subscribe);
        Self {
            filter: data.filter.clone(),
            data,
            changes,
            cx,
        }
    }

    fn change(&self, change: impl FnOnce(&mut Chosen)) -> bool {
        let is_taken = self
            .filter
            .update(&mut self.cx.to_async(), |filter, cx| filter.change(change, cx));
        self.cx.run_until_parked();
        is_taken
    }

    fn narrow(&self, slice: &Slice) -> bool {
        let narrowed = self.filter.read_with(self.cx, |filter, _| filter.narrowed(slice));
        narrowed.is_some_and(|narrowed| self.change(|chosen| *chosen = narrowed))
    }

    fn chosen(&self) -> Chosen {
        self.filter.read_with(self.cx, |filter, _| filter.chosen().clone())
    }

    fn filter(&self) -> Filter {
        self.filter
            .read_with(self.cx, |filter, _| filter.filter().unwrap().clone())
    }

    fn dates(&self) -> [Option<String>; 2] {
        let DateRange { first, last } = self.filter().dates;
        [first, last].map(|date| date.map(|date| date.to_string()))
    }

    /// How often anybody was told since the last time.
    fn changes(&self) -> usize {
        self.cx.run_until_parked();
        std::iter::from_fn(|| self.changes.try_recv().ok()).count()
    }
}

fn noon() -> SetClock {
    SetClock::at(crate::data::stand_in::NOON)
}

fn folder() -> TempDir {
    tempfile::tempdir().unwrap()
}

fn project(path: &str) -> Option<ProjectKey> {
    Some(ProjectKey {
        root_path: path.to_owned(),
        host: None,
    })
}

fn days(first: &str, last: &str) -> [Option<String>; 2] {
    [Some(first.to_owned()), Some(last.to_owned())]
}

fn between(first: &str, last: &str) -> Dates {
    let [first, last] = [first, last].map(|date| date.parse().unwrap());
    Dates::Between { first, last }
}

fn on(first: &str, last: &str) -> Slice {
    let [first, last] = [first, last].map(|date| date.parse().unwrap());
    Slice {
        dates: Some(Period { first, last }),
        ..Slice::default()
    }
}

#[gpui_kit::test]
fn the_first_start_shows_the_last_30_days(cx: &mut TestAppContext) {
    let folder = folder();
    let app = App::start(&noon(), folder.path(), cx);

    assert_eq!(app.dates(), days("2026-11-30", "2026-12-29"));
    assert_eq!(app.filter().time_zone, "Europe/London");
    assert!(!folder.path().join(FILE.name).exists());
}

#[gpui_kit::test]
fn the_filter_is_there_again_after_a_restart(cx: &mut TestAppContext) {
    let folder = folder();
    let app = App::start(&noon(), folder.path(), cx);
    app.change(|chosen| {
        chosen.dates = Dates::LastDays(7);
        chosen.projects = vec![project("/orchard"), None];
        chosen.models = vec![None];
        chosen.sources = vec!["default".to_owned()];
        chosen.branches = vec![Some("main".to_owned())];
        chosen.worktrees = vec![Some("/orchard/tree".to_owned())];
        chosen.weekdays = vec![Weekday::Monday];
        chosen.hours = vec![Hour::try_from(9).unwrap()];
        chosen.threads = vec![ThreadKind::MainThread, ThreadKind::SubagentType(None)];
    });
    let chosen = app.chosen();

    let later = SetClock::at("2027-01-05T08:00:00+00:00[Europe/London]");
    let app = App::start(&later, folder.path(), cx);

    assert_eq!(app.chosen(), chosen);
    assert_eq!(app.dates(), days("2026-12-30", "2027-01-05"));
    let asked = app.filter();
    let expected = Filter {
        projects: chosen.projects,
        models: chosen.models,
        sources: chosen.sources,
        branches: chosen.branches,
        worktrees: chosen.worktrees,
        weekdays: chosen.weekdays,
        hours: chosen.hours,
        threads: chosen.threads,
        ..Filter::new("Europe/London", asked.dates)
    };
    assert_eq!(asked, expected);
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}

#[gpui_kit::test]
fn a_choice_just_before_the_app_ends_is_kept(cx: &mut TestAppContext) {
    let folder = folder();
    let app = App::start(&noon(), folder.path(), cx);

    app.filter.update(&mut cx.to_async(), |filter, cx| {
        filter.change(|chosen| chosen.dates = Dates::LastDays(1), cx);
        filter.change(|chosen| chosen.dates = Dates::AllTime, cx);
    });
    drop(app);
    cx.quit();

    let kept = fs::read_to_string(folder.path().join(FILE.name)).unwrap();
    assert!(
        kept.starts_with(r#"{"version":1,"filter":{"dates":"all_time","#),
        "{kept}"
    );
}

#[gpui_kit::test]
fn a_file_that_cannot_be_used_means_the_default(cx: &mut TestAppContext) {
    let folder = folder();
    let app = App::start(&noon(), folder.path(), cx);
    app.change(|chosen| chosen.dates = Dates::AllTime);
    let good: serde_json::Value = serde_json::from_slice(&fs::read(folder.path().join(FILE.name)).unwrap()).unwrap();
    let changed = |place: &str, value| {
        let mut file = good.clone();
        *file.pointer_mut(place).unwrap() = value;
        file.to_string()
    };
    let with_an_unknown_condition = {
        let mut file = good.clone();
        file["filter"]["moods"] = json!(["glad"]);
        file.to_string()
    };

    for text in [
        String::new(),
        good.to_string()[..40].to_owned(),
        "{}".to_owned(),
        changed("/version", json!(0)),
        changed("/version", json!(2)),
        changed("/filter/dates", json!({ "last_days": 0 })),
        changed("/filter/dates", json!({ "last_moons": 3 })),
        changed(
            "/filter/dates",
            json!({ "between": { "first": "2026-12-02", "last": "2026-12-01" } }),
        ),
        with_an_unknown_condition,
    ] {
        fs::write(folder.path().join(FILE.name), &text).unwrap();
        let app = App::start(&noon(), folder.path(), cx);
        assert_eq!(app.chosen(), Chosen::default(), "{text}");
    }

    fs::write(folder.path().join(FILE.name), good.to_string()).unwrap();
    let app = App::start(&noon(), folder.path(), cx);
    assert_eq!(app.chosen().dates, Dates::AllTime);
}

#[gpui_kit::test]
fn a_folder_that_is_not_there_is_not_created(cx: &mut TestAppContext) {
    let folder = folder();
    let missing = folder.path().join("missing");
    let app = App::start(&noon(), &missing, cx);

    app.change(|chosen| chosen.dates = Dates::AllTime);

    assert_eq!(app.chosen().dates, Dates::AllTime);
    assert!(!missing.exists());
}

#[gpui_kit::test]
fn only_a_real_change_is_told(cx: &mut TestAppContext) {
    let folder = folder();
    let app = App::start(&noon(), folder.path(), cx);
    let choose = |models: &[&str]| {
        let models = models.iter().map(|model| Some((*model).to_owned())).collect();
        app.change(|chosen| chosen.models = models);
        app.changes()
    };

    assert_eq!(app.changes(), 0);
    assert_eq!(choose(&["a", "b"]), 1);
    for same in [&["a", "b"][..], &["b", "a"], &["a", "b", "a"]] {
        assert_eq!(choose(same), 0);
    }
    assert_eq!(choose(&["a"]), 1);
    assert_eq!(choose(&[]), 1);

    assert!(app.change(|_| {}));
    assert!(!app.change(|chosen| chosen.dates = between("2026-12-02", "2026-12-01")));
    assert_eq!(app.changes(), 0);
    assert_eq!(app.chosen(), Chosen::default());
}

#[gpui_kit::test]
fn a_click_narrows_what_counts_and_leaves_the_other_conditions(cx: &mut TestAppContext) {
    let folder = folder();
    let app = App::start(&noon(), folder.path(), cx);
    let explore = ThreadKind::SubagentType(Some("Explore".to_owned()));
    app.change(|chosen| {
        chosen.projects = vec![project("/orchard"), project("/shed"), None];
        chosen.models = vec![Some("opus".to_owned())];
    });

    let clicked = Slice {
        projects: vec![None, project("/shed"), project("/barn")],
        weekdays: vec![Weekday::Friday],
        hours: vec![Hour::try_from(23).unwrap()],
        threads: vec![explore.clone()],
        ..Slice::default()
    };
    assert!(app.narrow(&clicked));

    let expected = Chosen {
        dates: Dates::LastDays(30),
        projects: vec![project("/shed"), None],
        models: vec![Some("opus".to_owned())],
        weekdays: vec![Weekday::Friday],
        hours: vec![Hour::try_from(23).unwrap()],
        threads: vec![explore],
        ..Chosen::default()
    };
    assert_eq!(app.chosen(), expected);
}

#[gpui_kit::test]
fn a_click_on_dates_never_lets_more_days_through(cx: &mut TestAppContext) {
    let folder = folder();
    let app = App::start(&noon(), folder.path(), cx);
    let narrowed = |chosen, first, last| {
        app.change(|before| before.dates = chosen);
        assert!(app.narrow(&on(first, last)), "{first} to {last}");
        app.chosen().dates
    };
    let last_week = between("2026-12-28", "2026-12-29");

    assert_eq!(narrowed(Dates::LastDays(30), "2026-12-28", "2027-01-03"), last_week);
    assert_eq!(narrowed(Dates::AllTime, "2026-12-28", "2027-01-03"), last_week);
    assert_eq!(
        narrowed(Dates::LastDays(30), "2026-11-01", "2026-11-30"),
        between("2026-11-30", "2026-11-30")
    );
    assert_eq!(
        narrowed(between("2026-12-02", "2026-12-20"), "2026-12-01", "2026-12-06"),
        between("2026-12-02", "2026-12-06")
    );
    assert_eq!(
        narrowed(Dates::LastDays(2), "2026-12-28", "2027-01-03"),
        Dates::LastDays(2)
    );
}

#[gpui_kit::test]
fn a_click_that_would_leave_nothing_changes_nothing(cx: &mut TestAppContext) {
    let folder = folder();
    let app = App::start(&noon(), folder.path(), cx);
    app.change(|chosen| {
        chosen.dates = Dates::LastDays(7);
        chosen.models = vec![Some("opus".to_owned())];
        chosen.weekdays = vec![Weekday::Tuesday, Weekday::Wednesday];
    });
    let chosen = app.chosen();
    app.changes();

    for clicked in [
        Slice {
            models: vec![None],
            ..Slice::default()
        },
        Slice {
            weekdays: vec![Weekday::Monday],
            ..Slice::default()
        },
        Slice {
            weekdays: vec![Weekday::Wednesday],
            ..on("2026-12-28", "2026-12-29")
        },
        on("2026-12-15", "2026-12-22"),
        on("2026-12-24", "2026-12-28"),
        on("2026-12-30", "2026-12-30"),
    ] {
        assert!(!app.narrow(&clicked), "{clicked:?}");
        assert_eq!(app.chosen(), chosen);
    }
    assert_eq!(app.changes(), 0);
}

#[gpui_kit::test]
fn relative_dates_move_on_at_local_midnight(cx: &mut TestAppContext) {
    // Half an hour before the clocks go back, so that the day has 25 hours.
    let clock = SetClock::at("2026-10-25T00:30:00+01:00[Europe/London]");
    let folder = folder();
    let app = App::start(&clock, folder.path(), cx);
    app.change(|chosen| chosen.dates = Dates::LastDays(7));
    app.changes();

    clock.set("2026-10-25T23:59:30+00:00[Europe/London]");
    pass(Duration::from_mins(1), cx);
    assert_eq!(app.dates(), days("2026-10-19", "2026-10-25"));
    assert_eq!(app.changes(), 0);

    clock.set("2026-10-26T00:00:00+00:00[Europe/London]");
    pass(Duration::from_secs(30), cx);
    assert_eq!(app.dates(), days("2026-10-20", "2026-10-26"));
    assert_eq!(app.changes(), 1);

    app.change(|chosen| chosen.dates = between("2026-10-01", "2026-10-02"));
    app.changes();
    clock.set("2026-10-27T00:00:00+00:00[Europe/London]");
    pass(Duration::from_mins(1), cx);
    assert_eq!(app.changes(), 0);
    assert_eq!(app.dates(), days("2026-10-01", "2026-10-02"));
}

#[gpui_kit::test]
fn another_time_zone_counts_from_the_next_look(cx: &mut TestAppContext) {
    let clock = noon();
    let folder = folder();
    let app = App::start(&clock, folder.path(), cx);

    clock.set("2026-12-30T01:00:00+13:00[Pacific/Auckland]");
    pass(Duration::from_mins(1), cx);

    assert_eq!(app.filter().time_zone, "Pacific/Auckland");
    assert_eq!(app.dates(), days("2026-12-01", "2026-12-30"));
    assert_eq!(app.changes(), 1);
}

#[test]
fn a_time_zone_without_a_name_is_taken_as_utc() {
    let rules = TimeZone::posix("XYZ-14").unwrap();
    let now = "2026-12-29T12:00:00Z".parse::<jiff::Timestamp>().unwrap();

    let today = Today::of(&now.to_zoned_datetime(rules));

    assert_eq!(today.time_zone, TimeZone::UTC);
    assert_eq!(today.date.to_string(), "2026-12-29");
}

#[gpui_kit::test]
fn what_is_chosen_while_the_file_is_read_counts_more(cx: &mut TestAppContext) {
    let folder = folder();
    App::start(&noon(), folder.path(), cx).change(|chosen| chosen.dates = Dates::AllTime);
    let surroundings = Surroundings {
        state_folder: in_folder(folder.path().to_owned()),
        ..StandIn::default().surroundings()
    };

    let data = cx.update(|cx| {
        let data = Data::new(surroundings, cx);
        data.filter.update(cx, |filter, cx| {
            filter.change(|chosen| chosen.dates = Dates::LastDays(1), cx)
        });
        data
    });
    cx.run_until_parked();

    let app = App::start(&noon(), folder.path(), cx);
    for filter in [&data.filter, &app.filter] {
        assert_eq!(
            filter.read_with(cx, |filter, _| filter.chosen().dates),
            Dates::LastDays(1)
        );
    }
    drop(app.data);
}
