use super::*;

const DATE: Timestamp = 1_772_445_600_000;

/// A made-up clock that starts with the schedule.
struct Clock {
    start: Instant,
    seconds: f64,
    waits: u32,
}

impl Clock {
    fn at(&self, seconds: f64) -> Now {
        Now {
            at: self.start + Duration::from_secs_f64(seconds),
            date: date(seconds),
        }
    }

    fn new(start: Instant) -> Self {
        Self {
            start,
            seconds: 0.0,
            waits: 0,
        }
    }

    fn wait_for(&mut self, schedule: &Schedule) -> Now {
        self.waits += 1;
        assert!(self.waits < 1000, "it keeps looking without a pause");
        self.seconds += schedule.wait(self.at(self.seconds).at).as_secs_f64();
        self.at(self.seconds)
    }
}

fn date(seconds: f64) -> Timestamp {
    DATE + (seconds * 1000.0).round() as Timestamp
}

fn schedule(is_watching: bool) -> (Schedule, Clock) {
    let start = Instant::now();
    let clock = Clock::new(start);
    (Schedule::new(Intervals::default(), is_watching, start), clock)
}

/// One that is watching, and whose first sweep has just ended.
fn watching() -> (Schedule, Clock) {
    let (mut schedule, clock) = schedule(true);
    assert_eq!(schedule.next(clock.at(0.0)), Some(Look::Everything));
    schedule.finish(vec![], vec![], clock.at(0.0).at);
    (schedule, clock)
}

fn path(name: &str) -> PathBuf {
    ["home", name].iter().collect()
}

fn only(names: &[&str]) -> Option<Look> {
    Some(Look::Only(names.iter().map(|name| path(name)).collect()))
}

#[test]
fn watching_sweeps_every_five_minutes_and_otherwise_waits() {
    let (mut schedule, mut clock) = watching();

    for minutes in [5.0, 10.0] {
        let now = clock.wait_for(&schedule);
        assert_eq!(now.date, date(minutes * 60.0));
        assert_eq!(schedule.next(now), Some(Look::Everything));
        schedule.finish(vec![], vec![], now.at);
        assert_eq!(schedule.next(now), None);
    }
}

#[test]
fn polling_looks_every_two_seconds_and_sweeps_every_thirty() {
    let (mut schedule, mut clock) = schedule(false);
    let mut looks = Vec::new();

    while clock.seconds < 61.0 {
        let now = clock.wait_for(&schedule);
        match schedule.next(now) {
            Some(Look::ChangedSince(since)) => assert_eq!(now.date - since, 600_000),
            Some(Look::Everything) => looks.push(clock.seconds.round()),
            look => panic!("{look:?}"),
        }
        schedule.finish(vec![], vec![], now.at);
        assert_eq!(schedule.wait(now.at).as_millis(), 2000);
    }

    assert_eq!(looks, [0.0, 30.0, 60.0]);
}

#[test]
fn slow_looks_leave_a_pause_and_never_pile_up() {
    let (mut schedule, mut clock) = schedule(false);

    for expected in ["sweep", "poll", "sweep", "poll"] {
        let now = clock.wait_for(&schedule);
        let look = schedule.next(now).unwrap();
        assert_eq!(look == Look::Everything, expected == "sweep");
        clock.seconds += 45.0;
        let end = clock.at(clock.seconds).at;
        schedule.finish(vec![], vec![], end);
        assert_eq!(
            schedule.wait(end),
            Duration::from_secs(if expected == "sweep" { 2 } else { 0 })
        );
    }
}

#[test]
fn notifications_are_gathered_for_a_moment_and_never_postponed() {
    let (mut schedule, clock) = watching();

    for hundredths in 0..10 {
        let now = clock.at(1.0 + f64::from(hundredths) / 100.0);
        assert_eq!(schedule.next(now), None);
        schedule.report(path("a"), false, now.at);
        schedule.report(path(&format!("b{hundredths}")), false, now.at);
    }
    let now = clock.at(1.1);
    assert_eq!(schedule.wait(now.at), Duration::ZERO);
    let Some(Look::Only(paths)) = schedule.next(now) else {
        panic!("nothing is due");
    };
    assert_eq!(paths.len(), 11);
    schedule.finish(vec![], vec![], now.at);
    assert_eq!(schedule.next(clock.at(2.0)), None);
}

#[test]
fn a_new_folder_is_looked_at_twice() {
    let (mut schedule, mut clock) = watching();
    schedule.report(path("folder"), true, clock.at(0.0).at);
    schedule.report(path("file"), false, clock.at(0.0).at);

    let now = clock.wait_for(&schedule);
    assert_eq!(schedule.next(now), only(&["file", "folder"]));
    schedule.finish(vec![], vec![], now.at);
    let now = clock.wait_for(&schedule);
    assert_eq!(now.date, date(1.1));
    assert_eq!(schedule.next(now), only(&["folder"]));
    schedule.finish(vec![], vec![], now.at);

    assert_eq!(clock.wait_for(&schedule).date, date(300.0));
}

#[test]
fn what_cannot_be_read_is_tried_again_after_growing_pauses() {
    let (mut schedule, mut clock) = watching();
    schedule.report(path("locked"), false, clock.at(0.0).at);
    let mut pauses = Vec::new();
    let mut last = 0.0;

    for _ in 0..9 {
        let now = clock.wait_for(&schedule);
        assert_eq!(schedule.next(now), only(&["locked"]));
        schedule.finish(vec![path("locked")], vec![], now.at);
        pauses.push((clock.seconds - last).round());
        last = clock.seconds;
    }
    assert_eq!(pauses, [0.0, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 60.0, 60.0]);

    let now = clock.wait_for(&schedule);
    schedule.next(now);
    schedule.finish(vec![], vec![], now.at);
    assert_eq!(clock.wait_for(&schedule).date, date(300.0));
}

#[test]
fn another_look_does_not_bring_a_new_try_forward_or_put_it_off() {
    let (mut schedule, clock) = watching();
    schedule.report(path("locked"), false, clock.at(0.0).at);
    schedule.next(clock.at(0.1));
    schedule.finish(vec![path("locked")], vec![], clock.at(0.1).at);

    schedule.report(path("other"), false, clock.at(0.5).at);
    assert_eq!(schedule.next(clock.at(0.6)), only(&["other"]));
    schedule.finish(vec![path("locked")], vec![], clock.at(0.6).at);

    assert_eq!(schedule.next(clock.at(1.0)), None);
    assert_eq!(schedule.next(clock.at(1.1)), only(&["locked"]));
}

#[test]
fn an_unplanned_sweep_comes_soon_but_not_right_after_another() {
    let (mut schedule, mut clock) = watching();

    for expected in [2.0, 4.0] {
        schedule.sweep_soon(clock.at(clock.seconds).at);
        let now = clock.wait_for(&schedule);
        assert_eq!(now.date, date(expected));
        assert_eq!(schedule.next(now), Some(Look::Everything));
        schedule.finish(vec![], vec![], now.at);
    }

    schedule.sweep_soon(clock.at(100.0).at);
    clock.seconds = 100.0;
    assert_eq!(clock.wait_for(&schedule).date, date(100.1));
}

/// Sweeps after five minutes, and finds a change.
fn sweep(schedule: &mut Schedule, clock: &mut Clock, found: &str, modified_at: f64) {
    clock.seconds = 300.0;
    let now = clock.at(300.0);
    assert!(!schedule.has_missed_change(now.at));
    assert_eq!(schedule.next(now), Some(Look::Everything));
    schedule.finish(vec![], vec![(path(found), date(modified_at))], now.at);
}

/// How many seconds pass until it is certain that the watcher missed a change, if it ever is.
fn missed_after(schedule: &mut Schedule, clock: &mut Clock) -> Option<f64> {
    let start = clock.seconds;
    while clock.seconds < start + 100.0 {
        let now = clock.wait_for(schedule);
        if clock.seconds > start + 100.0 {
            break;
        }
        if schedule.has_missed_change(now.at) {
            return Some((clock.seconds - start).round());
        }
        if schedule.next(now).is_some() {
            schedule.finish(vec![], vec![], now.at);
        }
    }
    None
}

/// Whether the change that the sweep finds turns out to have been missed.
fn misses(schedule: &mut Schedule, clock: &mut Clock, found: &str, modified_at: f64) -> bool {
    sweep(schedule, clock, found, modified_at);
    missed_after(schedule, clock).is_some()
}

#[test]
fn only_an_old_change_since_the_last_sweep_can_have_been_missed() {
    for (modified_at, is_missed) in [
        (-1.0, false),
        (0.0, true),
        (150.0, true),
        (290.0, true),
        (290.1, false),
        (300.0, false),
        (400.0, false),
    ] {
        let (mut schedule, mut clock) = watching();
        assert_eq!(
            misses(&mut schedule, &mut clock, "a/b", modified_at),
            is_missed,
            "{modified_at}"
        );
    }
}

#[test]
fn a_change_that_was_reported_and_not_read_yet_was_not_missed() {
    for (reported, is_missed) in [("a/b", false), ("a", false), ("a/c", true), ("a/b/c", true)] {
        let (mut schedule, mut clock) = watching();
        schedule.report(path(reported), false, clock.at(299.95).at);
        assert_eq!(misses(&mut schedule, &mut clock, "a/b", 150.0), is_missed, "{reported}");
    }
}

#[test]
fn a_change_that_was_reported_and_read_says_nothing_about_a_later_one() {
    let (mut schedule, mut clock) = watching();
    schedule.report(path("a"), false, clock.at(100.0).at);
    schedule.next(clock.at(101.0));
    schedule.finish(vec![], vec![(path("a"), date(100.0))], clock.at(101.0).at);

    assert!(misses(&mut schedule, &mut clock, "a", 150.0));
}

#[test]
fn a_change_that_could_not_be_read_was_not_missed() {
    let (mut schedule, mut clock) = watching();
    schedule.report(path("a"), false, clock.at(290.0).at);
    schedule.next(clock.at(299.5));
    schedule.finish(vec![path("a")], vec![], clock.at(299.5).at);

    assert!(!misses(&mut schedule, &mut clock, "a", 150.0));
}

#[test]
fn a_sweep_after_lost_notifications_proves_nothing_but_the_next_one_does() {
    let (mut schedule, mut clock) = watching();
    schedule.sweep_soon(clock.at(299.0).at);
    assert!(!misses(&mut schedule, &mut clock, "a", 150.0));

    let now = clock.at(600.0);
    assert_eq!(schedule.next(now), Some(Look::Everything));
    schedule.finish(vec![], vec![(path("a"), date(400.0))], now.at);
    clock.seconds = 600.0;
    assert_eq!(missed_after(&mut schedule, &mut clock), Some(10.0));
}

#[test]
fn polling_never_finds_a_missed_change() {
    let (mut schedule, mut clock) = schedule(false);
    schedule.next(clock.at(0.0));
    schedule.finish(vec![], vec![], clock.at(0.0).at);

    assert!(!misses(&mut schedule, &mut clock, "a", 150.0));
}

#[test]
fn a_change_that_is_reported_just_after_the_sweep_was_not_missed() {
    for (reported, expected) in [("a/b", None), ("a", None), ("a/c", Some(10.0))] {
        let (mut schedule, mut clock) = watching();
        sweep(&mut schedule, &mut clock, "a/b", 150.0);

        schedule.report(path(reported), false, clock.at(300.01).at);

        assert_eq!(missed_after(&mut schedule, &mut clock), expected, "{reported}");
    }
}

#[test]
fn only_time_in_which_the_watcher_could_run_counts() {
    let (mut schedule, mut clock) = watching();
    sweep(&mut schedule, &mut clock, "a", 150.0);
    for second in 1..=3 {
        assert!(!schedule.has_missed_change(clock.at(300.0 + f64::from(second)).at));
    }

    clock.seconds = 7200.0;
    assert!(!schedule.has_missed_change(clock.at(clock.seconds).at));
    schedule.next(clock.at(clock.seconds));
    schedule.finish(vec![], vec![], clock.at(clock.seconds).at);

    assert_eq!(missed_after(&mut schedule, &mut clock), Some(6.0));
}

#[test]
fn a_planned_sweep_keeps_a_suspicion_and_lost_notifications_end_it() {
    for (is_planned, expected) in [(true, Some(4.0)), (false, None)] {
        let intervals = Intervals {
            sweep_when_watching: Duration::from_secs(3),
            ..Intervals::default()
        };
        let start = Instant::now();
        let mut clock = Clock::new(start);
        let mut schedule = Schedule::new(intervals, true, start);
        schedule.next(clock.at(0.0));
        schedule.finish(vec![], vec![], start);
        schedule.next(clock.at(12.0));
        schedule.finish(vec![], vec![(path("a"), date(1.0))], clock.at(12.0).at);
        for second in 13..=18 {
            let now = clock.at(f64::from(second));
            assert!(!schedule.has_missed_change(now.at));
            if schedule.next(now).is_some() {
                schedule.finish(vec![], vec![], now.at);
            }
        }

        if !is_planned {
            schedule.sweep_soon(clock.at(18.0).at);
        }

        clock.seconds = 18.0;
        assert_eq!(missed_after(&mut schedule, &mut clock), expected);
    }
}
