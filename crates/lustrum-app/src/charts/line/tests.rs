use jiff::civil::Date;
use lustrum_model::{BucketSize, Period};
use proptest::prelude::*;

use super::{
    super::{
        picture::testing::{canvas, texts},
        testing::days,
    },
    *,
};
use crate::ui::LIGHT;

/// Of 1,000 context tokens on each day.
fn hit_rate(per_mille: &[Option<u64>]) -> LineOverTime {
    let (frame, starts) = days(per_mille.len() as i64);
    LineOverTime::cache_hit_rate(&frame, starts.zip(shares(per_mille))).unwrap()
}

/// Of 1,000 tool calls on each day.
fn failures(per_mille: &[Option<u64>]) -> LineOverTime {
    let (frame, starts) = days(per_mille.len() as i64);
    LineOverTime::failure_rate(&frame, starts.zip(shares(per_mille))).unwrap()
}

fn shares(per_mille: &[Option<u64>]) -> impl Iterator<Item = Share> {
    per_mille.iter().map(|part| Share {
        part: part.unwrap_or(0),
        whole: if part.is_some() { 1000 } else { 0 },
    })
}

/// Of three calls on each day, one of them exactly timed.
fn times(p95_ms: &[Option<u64>]) -> LineOverTime {
    let (frame, starts) = days(p95_ms.len() as i64);
    let calls = p95_ms.iter().map(|p95_ms| TimedCalls {
        calls: 3,
        exactly_timed: 1,
        p95_ms: *p95_ms,
    });
    LineOverTime::p95("Bash", &frame, starts.zip(calls)).unwrap()
}

fn canvas_of_efficiency(width: f32, scale_factor: f32) -> Canvas<'static> {
    Canvas {
        height: trend::HEIGHT,
        ..canvas(width, scale_factor)
    }
}

fn lines(picture: &Picture<usize>) -> Vec<&[(f32, f32)]> {
    let lines = picture.shapes.iter().filter_map(|shape| match shape {
        Shape::Line { points, .. } => Some(points.as_slice()),
        _ => None,
    });
    lines.collect()
}

/// The middle and the diameter of each point that is drawn by itself.
fn lone_points(picture: &Picture<usize>) -> Vec<(f32, f32, f32)> {
    let points = picture.shapes.iter().filter_map(|shape| match shape {
        Shape::Box { x, y, colour, .. } if *colour == LIGHT.slate => Some((x, y)),
        _ => None,
    });
    points
        .map(|(x, y)| {
            (
                f32::midpoint(x.start, x.end),
                f32::midpoint(y.start, y.end),
                x.end - x.start,
            )
        })
        .collect()
}

/// The middle of the point that is named, and the left top corner of its name.
fn named_point(picture: &Picture<usize>, name: &str) -> Option<((f32, f32), (f32, f32))> {
    let point = picture.shapes.iter().find_map(|shape| match shape {
        Shape::Ring { x, y, .. } => Some((f32::midpoint(x.start, x.end), f32::midpoint(y.start, y.end))),
        _ => None,
    });
    let label = picture.shapes.iter().find_map(|shape| match shape {
        Shape::Text {
            text, x, top, colour, ..
        } if text == name && *colour == LIGHT.text => Some((*x, *top)),
        _ => None,
    });
    point.zip(label)
}

fn is_near(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.06
}

#[test]
fn a_line_goes_through_its_values_and_stops_where_there_is_none() {
    let mut per_mille = [Some(950); 30];
    per_mille[17] = Some(846);
    per_mille[6] = None;
    per_mille[13] = None;
    let figure = hit_rate(&per_mille);
    let picture = figure.picture(&canvas_of_efficiency(357.0, 1.0));
    let lines = lines(&picture);
    assert_eq!(lines.iter().map(|line| line.len()).collect::<Vec<_>>(), [6, 6, 16]);
    let ((first, _), (lowest_x, lowest_y)) = (lines[0][0], lines[2][3]);
    assert!(is_near(first, 45.28), "{first}");
    assert!(
        is_near(lowest_x, 224.92) && is_near(lowest_y, 101.94),
        "{lowest_x} {lowest_y}"
    );
    assert_eq!(
        texts(&picture),
        [
            "80%", "90%", "100%", "84.6%", "30 Nov", "7 Dec", "14 Dec", "21 Dec", "28 Dec"
        ]
    );
    let (point, (_, top)) = named_point(&picture, "84.6%").unwrap();
    assert!(
        (point.0 - lowest_x).abs() <= 0.5 && (point.1 - lowest_y).abs() <= 0.5,
        "{point:?}"
    );
    assert!(is_near(top, 107.94), "{top}");
    assert_eq!(lone_points(&picture), []);
}

#[test]
fn a_value_between_two_gaps_is_a_point() {
    let picture =
        failures(&[Some(20), Some(20), None, Some(10), None, Some(30)]).picture(&canvas_of_efficiency(340.0, 1.0));
    assert_eq!(lines(&picture).len(), 1);
    let [(x, y, size), (last, ..)] = lone_points(&picture)[..] else {
        panic!("two values have no neighbour");
    };
    assert_eq!(size, 5.0);
    assert!((x - 215.0).abs() <= 0.5 && (y - 99.5).abs() <= 0.5, "{x} {y}");
    assert!((last - 315.0).abs() <= 0.5, "{last}");
}

#[test]
fn a_gap_is_not_zero_but_says_that_nothing_happened() {
    let figure = failures(&[Some(0), None, Some(36)]);
    let picture = figure.picture(&canvas_of_efficiency(340.0, 1.0));
    assert!(lines(&picture).is_empty());
    assert_eq!(lone_points(&picture).len(), 2);
    assert_eq!(figure.name(0), "Sunday 27 December, 0 of 1,000 tool calls failed, 0.0%");
    assert_eq!(figure.name(1), "Monday 28 December, no finished tool calls");
    assert!(figure.click(0).is_some());
    assert_eq!(figure.click(1), None);
    let details = figure.details(1);
    assert_eq!(
        (details.lines, details.note),
        (vec!["No finished tool calls".to_owned()], None)
    );
    assert_eq!(
        hit_rate(&[None]).name(0),
        "Tuesday 29 December so far, no context tokens"
    );
}

#[test]
fn a_mostly_high_rate_starts_at_a_round_share_below_all_of_it() {
    for (lowest, labels) in [
        (901, ["90%", "95%", "100%"]),
        (900, ["80%", "90%", "100%"]),
        (801, ["80%", "90%", "100%"]),
        (800, ["50%", "75%", "100%"]),
        (500, ["0%", "50%", "100%"]),
        (0, ["0%", "50%", "100%"]),
    ] {
        let picture = hit_rate(&[Some(lowest), Some(1000)]).picture(&canvas_of_efficiency(357.0, 1.0));
        assert_eq!(texts(&picture)[..3], labels, "{lowest}");
    }
}

#[test]
fn a_time_has_an_axis_in_round_units() {
    let figure = times(&[Some(42_600), Some(1000), None]);
    let picture = figure.picture(&canvas_of_efficiency(547.0, 1.0));
    assert_eq!(texts(&picture)[..4], ["0s", "30s", "1m", "42.6s"]);
    assert_eq!(figure.name(0), "Sunday 27 December, 95% of 3 calls took at most 42.6s");
    assert_eq!(figure.name(2), "Tuesday 29 December so far, time of 3 calls not known");
    assert_eq!(
        figure.details(0).lines,
        [
            "95% of 3 calls took at most 42.6s",
            "Can include waiting for permission or for earlier calls"
        ]
    );
    assert_eq!(
        figure.summary(),
        "p95 time of Bash per day, 27 to 29 December 2026. The highest is 42.6s, Sunday 27 December. \
         Can include waiting for permission or for earlier calls"
    );
}

#[test]
fn waiting_is_only_mentioned_where_it_is_possible() {
    let (frame, starts) = days(3);
    let calls = [(2, 2, Some(1000)), (2, 1, Some(3000)), (2, 0, None)];
    let calls = calls.map(|(calls, exactly_timed, p95_ms)| TimedCalls {
        calls,
        exactly_timed,
        p95_ms,
    });
    let figure = LineOverTime::p95("Bash", &frame, starts.zip(calls)).unwrap();
    assert_eq!(figure.details(0).lines, ["95% of 2 calls took at most 1.00s"]);
    assert_eq!(figure.details(1).lines.len(), 2);
    assert_eq!(figure.details(2).lines, ["Time of 2 calls not known"]);
    assert!(figure.summary().ends_with(CAN_INCLUDE_WAITING), "{}", figure.summary());

    let exact = days(1);
    let figure = LineOverTime::p95("Bash", &exact.0, exact.1.zip(calls)).unwrap();
    assert!(!figure.summary().contains("waiting"), "{}", figure.summary());
}

#[test]
fn a_single_call_is_not_95_percent_of_anything() {
    let (frame, starts) = days(1);
    let call = TimedCalls {
        calls: 1,
        exactly_timed: 1,
        p95_ms: Some(1000),
    };
    let figure = LineOverTime::p95("Bash", &frame, starts.zip([call])).unwrap();
    assert_eq!(figure.name(0), "Tuesday 29 December so far, 1 call took 1.00s");
}

#[test]
fn without_values_only_the_axis_is_there() {
    let nothing = hit_rate(&[]);
    let picture = nothing.picture(&canvas_of_efficiency(357.0, 1.0));
    assert!(picture.places.is_empty() && lines(&picture).is_empty());
    assert_eq!(nothing.first_stop(), None);
    assert_eq!(nothing.summary(), "Cache hit rate per day. Nothing was recorded");

    let gaps = failures(&[None, None]);
    let picture = gaps.picture(&canvas_of_efficiency(357.0, 1.0));
    assert!(lines(&picture).is_empty() && lone_points(&picture).is_empty());
    assert_eq!(picture.places.len(), 2);
    assert_eq!(
        gaps.summary(),
        "Tool calls that failed per day, 28 to 29 December 2026. Nothing is known"
    );
    assert_eq!(gaps.date_of_named(), None);
}

#[test]
fn a_single_bucket_is_a_named_point_in_the_middle() {
    let figure = hit_rate(&[Some(846)]);
    let picture = figure.picture(&canvas_of_efficiency(340.0, 1.0));
    let ((x, _), (left, _)) = named_point(&picture, "84.6%").unwrap();
    assert_eq!((x, left), (190.0, 175.0));
    assert_eq!(figure.date_of_named().unwrap(), "lowest on 29 Dec");
    assert_eq!(
        figure.summary(),
        "Cache hit rate per day, Tuesday 29 December 2026. The lowest is 84.6%, Tuesday 29 December so far"
    );
}

#[test]
fn equal_values_have_no_highest() {
    for (figure, always) in [
        (failures(&[Some(20); 3]), "It is always 2.0%"),
        (failures(&[Some(0); 3]), "It is always 0.0%"),
        (hit_rate(&[Some(1000); 3]), "It is always 100.0%"),
    ] {
        let picture = figure.picture(&canvas_of_efficiency(357.0, 1.0));
        let [line] = lines(&picture)[..] else {
            panic!("there is one line");
        };
        assert!(line.iter().all(|(_, y)| *y == line[0].1));
        assert_eq!(figure.date_of_named(), None);
        assert!(figure.summary().ends_with(always), "{}", figure.summary());
    }
}

#[test]
fn a_single_value_that_is_as_good_as_can_be_is_not_named() {
    for figure in [hit_rate(&[Some(1000)]), failures(&[Some(0)])] {
        assert_eq!(figure.date_of_named(), None);
        assert!(figure.summary().contains("It is always "), "{}", figure.summary());
    }
}

#[test]
fn the_first_of_several_equal_ones_is_named() {
    let figure = failures(&[Some(10), Some(36), Some(36), Some(0)]);
    assert_eq!(figure.date_of_named().unwrap(), "highest on 27 Dec");
    let figure = hit_rate(&[Some(990), Some(850), Some(850), Some(990)]);
    assert_eq!(figure.date_of_named().unwrap(), "lowest on 27 Dec");
}

#[test]
fn the_named_value_has_room_for_its_name_at_every_scale_of_the_screen() {
    for scale_factor in [1.0, 1.25, 1.5, 2.0] {
        for height in [150.0, 140.0, 132.0] {
            for (figure, name) in [
                (failures(&[Some(1000), Some(0), Some(500)]), "100.0%"),
                (failures(&[Some(1), Some(380)]), "38.0%"),
                (hit_rate(&[Some(1000), Some(0), Some(500)]), "0.0%"),
                (hit_rate(&[Some(1000), Some(505)]), "50.5%"),
                (times(&[Some(60_000), Some(1000)]), "1m 0s"),
            ] {
                let canvas = Canvas {
                    height,
                    ..canvas(204.0, scale_factor)
                };
                let picture = figure.picture(&canvas);
                let ((x, y), (left, top)) = named_point(&picture, name).unwrap();
                assert!(
                    left >= 34.0 && left + 6.0 * name.len() as f32 <= 204.0,
                    "{name}: {left}"
                );
                assert!(top >= -ABOVE_LETTERS - 0.01, "{name} is at {top}");
                let dates = height - trend::DATES_ABOVE_END + ABOVE_LETTERS;
                assert!(top + LINE_HEIGHT <= dates + 0.01, "{name} is at {top}");
                assert!(top + LINE_HEIGHT <= y - 4.0 || top >= y + 4.0, "{name} is on its point");
                let of_line = lines(&picture)[0]
                    .iter()
                    .find(|point| (point.0 - x).abs() <= 1.0)
                    .unwrap();
                assert!(
                    (of_line.1 - y).abs() <= 0.5 / scale_factor + 0.01,
                    "{name} at {scale_factor}"
                );
                for (_, y) in lines(&picture)[0] {
                    assert!((0.0..=height - trend::DATES_ABOVE_END).contains(y));
                }
            }
        }
    }
}

#[test]
fn a_chart_gives_way_to_the_name_of_a_value_only_as_far_as_that_needs() {
    let other = |per_mille: u64| Some(if per_mille == 1000 { 999 } else { 1000 });
    for height in [150.0, 132.0] {
        let canvas = Canvas {
            height,
            ..canvas(357.0, 1.0)
        };
        let mut have_given_way = [0; 3];
        for amount in 1..=1000 {
            let figures = [
                hit_rate(&[Some(amount), other(amount)]),
                failures(&[Some(amount), Some(0)]),
                times(&[Some(amount * 100), Some(0)]),
            ];
            for (figure, have_given_way) in figures.iter().zip(&mut have_given_way) {
                let Some(name) = figure.named.and_then(|bar| figure.value(bar)) else {
                    panic!("one value is higher than the other");
                };
                let (_, (_, top)) = named_point(&figure.picture(&canvas), &name.written).unwrap();
                let room_left = match figure.subject.names {
                    Names::Highest => top + ABOVE_LETTERS,
                    Names::Lowest => height - trend::DATES_ABOVE_END - (top + LINE_HEIGHT - ABOVE_LETTERS),
                };
                let margins = figure.subject.margins;
                let most = margins.top..margins.foot(&canvas);
                let heights = figure.heights(&canvas);
                if heights == most {
                    assert!(room_left >= -0.01, "{amount} of {}", figure.title());
                } else {
                    *have_given_way += 1;
                    assert!(
                        (-0.01..=2.0).contains(&room_left),
                        "{room_left} for {amount} of {}",
                        figure.title()
                    );
                    assert!(
                        heights.start >= most.start && heights.end <= most.end,
                        "{heights:?} for {amount} of {}",
                        figure.title()
                    );
                }
            }
        }
        assert!(
            have_given_way.iter().all(|times| (1..1000).contains(times)),
            "{have_given_way:?}"
        );
    }
}

#[test]
fn the_named_point_is_round_with_an_edge_in_the_colour_of_the_page() {
    let picture = failures(&[Some(10), Some(36)]).picture(&canvas_of_efficiency(357.0, 1.0));
    let ring = picture.shapes.iter().find_map(|shape| match shape {
        Shape::Ring {
            x,
            radius,
            colour,
            inside,
            ..
        } => Some((x.end - x.start, *radius, *colour, *inside)),
        _ => None,
    });
    let (width, radius, edge, inside) = ring.unwrap();
    assert_eq!(radius, width / 2.0);
    assert_eq!((edge, inside), (LIGHT.page, Some(LIGHT.slate)));
}

#[test]
fn points_are_round_and_above_their_dates_at_every_scale_of_the_screen() {
    let mut per_mille = [Some(20); 14];
    per_mille[4] = None;
    per_mille[6] = None;
    per_mille[12] = Some(38);
    let figure = failures(&per_mille);
    for scale_factor in [1.0, 1.25, 1.5, 2.0] {
        let canvas = canvas_of_efficiency(460.0, scale_factor);
        let picture = figure.picture(&canvas);
        for shape in &picture.shapes {
            let (x, y) = match shape {
                Shape::Ring { x, y, .. } => (x, y),
                Shape::Box { x, y, colour, .. } if *colour == LIGHT.slate => (x, y),
                _ => continue,
            };
            let physical = |length: &Range<f32>| [length.start, length.end].map(|at| at * scale_factor);
            for edge in [physical(x), physical(y)].concat() {
                assert!((edge - edge.round()).abs() < 1e-3, "{edge} at {scale_factor}");
            }
            assert!(((x.end - x.start) - (y.end - y.start)).abs() < 1e-3);
        }
        for (date, bar) in [("21 Dec", 5), ("28 Dec", 12)] {
            let start = picture.shapes.iter().find_map(|shape| match shape {
                Shape::Text { text, x, .. } if text == date => Some(*x),
                _ => None,
            });
            let area = &picture.places[bar].area;
            let off = start.unwrap() + (canvas.measure)(date) / 2.0 - f32::midpoint(area.x.start, area.x.end);
            assert!(off.abs() <= 1.0 / scale_factor, "{date} is {off} off at {scale_factor}");
        }
    }
}

#[test]
fn a_click_leads_to_the_day_unless_it_is_all_there_is() {
    let day = Slice {
        dates: Some(Period {
            first: Date::constant(2026, 12, 28),
            last: Date::constant(2026, 12, 28),
        }),
        ..Slice::default()
    };
    for (figure, hint) in [
        (
            hit_rate(&[Some(990), Some(980)]),
            "Click for its sessions, the lowest rate first",
        ),
        (
            failures(&[Some(1), Some(2)]),
            "Click for its tools, the highest failure rate first",
        ),
        (times(&[Some(1), Some(2)]), "Click for this day alone"),
    ] {
        assert_eq!(figure.click(0).as_ref(), Some(&day));
        assert_eq!(figure.details(0).note.as_deref(), Some(hint));
    }

    let narrowed = |figure: LineOverTime| LineOverTime {
        filter: day.within(&figure.filter).unwrap(),
        ..figure
    };
    assert_eq!(narrowed(hit_rate(&[Some(990), Some(980)])).click(0), Some(day.clone()));
    let times = narrowed(times(&[Some(1), Some(2)]));
    assert_eq!((times.click(0), times.details(0).note), (None, None));
    assert_eq!(times.click(1), None);
}

#[test]
fn what_is_still_to_come_says_so() {
    let (frame, starts) = days(3);
    let frame = TimeFrame {
        now: frame.now - 86_400_000,
        ..frame
    };
    let figure = LineOverTime::failure_rate(&frame, starts.zip(shares(&[Some(1), Some(2), None]))).unwrap();
    assert_eq!(figure.name(2), "Tuesday 29 December, still to come");
    assert_eq!(figure.details(2).note.as_deref(), Some("Still to come"));
    assert_eq!(figure.details(1).title, "Mon 28 Dec 2026, so far");
    assert_eq!(figure.first_stop(), Some(1));
}

#[test]
fn shares_of_buckets_that_share_a_bar_are_added_up_but_not_percentiles() {
    let (frame, starts) = days(130);
    let starts: Vec<_> = starts.collect();
    let share = |day: usize| Share {
        part: u64::from(day == 129),
        whole: 1,
    };
    let failures = starts.iter().enumerate().map(|(day, start)| (*start, share(day)));
    let failures = LineOverTime::failure_rate(&frame, failures).unwrap();
    assert_eq!(failures.unit(), "week");
    let last = failures.points.last().unwrap();
    assert_eq!(last.words, "1 of 2 tool calls failed, 50.0%");
    assert_eq!(failures.date_of_named().unwrap(), "highest from 28 to 29 Dec");

    let one = TimedCalls {
        calls: 1,
        exactly_timed: 0,
        p95_ms: Some(5),
    };
    let times = LineOverTime::p95("Bash", &frame, starts.iter().map(|start| (*start, one))).unwrap();
    assert_eq!(times.points.last().unwrap().words, "time of 2 calls not known");
}

#[test]
fn the_focus_goes_to_the_nearest_bucket_when_its_own_goes() {
    let (before, after) = (failures(&[Some(1); 30]), failures(&[Some(1); 7]));
    assert_eq!(after.same(&before, 25), Some(2));
    assert_eq!(after.stop_after(&before, 25), Some(2));
    assert_eq!(after.same(&before, 5), None);
    assert_eq!(after.id(2), before.id(25));
    assert_ne!(after.id(2), after.id(3));
    assert_eq!(after.stop_after(&before, 5), Some(0));
    assert_eq!(failures(&[]).stop_after(&before, 5), None);
}

#[test]
fn an_hour_is_named_with_its_day() {
    let (frame, mut starts) = days(1);
    let midnight = starts.next().unwrap();
    let frame = TimeFrame {
        bucket_size: BucketSize::Hour,
        ..frame
    };
    let hours = (0..24).map(|hour| {
        let part = u64::from(hour == 9);
        (midnight + hour * 3_600_000, Share { part, whole: 2 })
    });
    let figure = LineOverTime::failure_rate(&frame, hours).unwrap();
    assert_eq!(figure.date_of_named().unwrap(), "highest on 29 Dec, 09:00");
    assert_eq!(figure.click(9).unwrap().hours, [9.try_into().unwrap()]);
}

#[test]
fn an_hour_that_comes_twice_does_not_promise_to_be_alone() {
    let day = Date::constant(2026, 10, 25);
    let (frame, _) = days(1);
    let frame = TimeFrame {
        filter: Filter::new("Europe/London", lustrum_model::DateRange::default()),
        period: Some(Period { first: day, last: day }),
        bucket_size: BucketSize::Hour,
        ..frame
    };
    let midnight = day.in_tz("Europe/London").unwrap().timestamp().as_millisecond();
    let call = |hour: i64, p95_ms| {
        let calls = TimedCalls {
            calls: 1,
            exactly_timed: 1,
            p95_ms: Some(p95_ms),
        };
        (midnight + hour * 3_600_000, calls)
    };
    let hours = (0..25).map(|hour| call(hour, if hour == 2 { 2000 } else { 1000 }));
    let figure = LineOverTime::p95("Bash", &frame, hours).unwrap();
    let hints = [0, 1, 2, 3].map(|bar| figure.details(bar).note.unwrap());
    let alone = "Click for this hour alone";
    assert_eq!(hints, [alone, "Click for this hour", "Click for this hour", alone]);
    assert_eq!(figure.date_of_named().unwrap(), "highest on 25 Oct, 01:00 GMT");
}

#[test]
fn a_day_that_becomes_hours_gives_the_focus_to_the_latest_with_a_value() {
    let days_shown = failures(&[Some(1), Some(2)]);
    let (frame, mut starts) = days(1);
    let midnight = starts.next().unwrap();
    let frame = TimeFrame {
        bucket_size: BucketSize::Hour,
        ..frame
    };
    let hours = |whole: u64| {
        let hours = (0..24).map(move |hour| {
            let whole = if hour == 7 || hour == 9 { whole } else { 0 };
            (midnight + hour * 3_600_000, Share { part: 0, whole })
        });
        LineOverTime::failure_rate(&frame, hours).unwrap()
    };
    assert_eq!(hours(5).same(&days_shown, 1), None);
    assert_eq!(hours(5).stop_after(&days_shown, 1), Some(9));
    assert_eq!(hours(0).stop_after(&days_shown, 1), Some(12));
}

#[test]
fn an_hour_that_becomes_a_part_of_a_day_gives_the_focus_to_that_day() {
    let (frame, mut starts) = days(30);
    let fifteenth = starts.nth(15).unwrap();
    let day = Date::constant(2026, 12, 15);
    let of_hours = TimeFrame {
        period: Some(Period { first: day, last: day }),
        bucket_size: BucketSize::Hour,
        ..frame
    };
    let hours = (0..24).map(|hour| (fifteenth + hour * 3_600_000, Share { part: 0, whole: 5 }));
    let hours = LineOverTime::failure_rate(&of_hours, hours).unwrap();
    let mut per_mille = [Some(1); 30];
    for value_on_the_day in [Some(1), None] {
        per_mille[15] = value_on_the_day;
        let days_shown = failures(&per_mille);
        for hour in [0, 9, 23] {
            assert_eq!(days_shown.stop_after(&hours, hour), Some(15), "{hour}:00");
        }
    }
    assert_eq!(failures(&[Some(1), Some(2), None]).stop_after(&hours, 9), Some(1));
}

#[test]
fn a_narrow_chart_of_many_days_has_more_than_one_date() {
    let figure = failures(&[Some(20); 105]);
    // As wide as the letters of the app's font.
    let canvas = Canvas {
        measure: &|text| 6.2 * text.chars().count() as f32,
        ..canvas_of_efficiency(204.0, 1.5)
    };
    let picture = figure.picture(&canvas);
    let written = texts(&picture);
    assert!(written.ends_with(&["1 Oct", "1 Nov", "1 Dec"]), "{written:?}");
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn there_is_at_most_one_point_for_each_pixel_and_all_are_inside(
        per_mille in prop::collection::vec(prop::option::weighted(0.8, 0_u64..=1000), 1..=400),
        width in trend::LEAST_WIDTH..1500.0,
        scale_factor in 1.0_f32..3.0,
    ) {
        for figure in [hit_rate(&per_mille), failures(&per_mille)] {
            let picture = figure.picture(&canvas_of_efficiency(width, scale_factor));
            for line in lines(&picture) {
                for pair in line.windows(2) {
                    prop_assert!((pair[1].0 - pair[0].0) * scale_factor >= 0.99, "{:?}", pair);
                }
                for (x, y) in line {
                    prop_assert!((40.0..=width).contains(x), "{}", x);
                    prop_assert!((8.0 - 1e-3..=130.0 + 1e-3).contains(y), "{}", y);
                }
            }
            let drawn: usize = lines(&picture).iter().map(|line| line.len()).sum();
            let known = figure.points.iter().filter(|point| point.value.is_some()).count();
            prop_assert_eq!(drawn + lone_points(&picture).len(), known);
            let dates = picture.shapes.iter().filter_map(|shape| match shape {
                Shape::Text { text, x, top, .. } if *top == trend::HEIGHT - trend::DATES_ABOVE_END => {
                    Some((*x, x + 6.0 * text.chars().count() as f32))
                }
                _ => None,
            });
            let dates: Vec<_> = dates.collect();
            prop_assert!(!dates.is_empty());
            for pair in dates.windows(2) {
                prop_assert!(pair[1].0 - pair[0].1 >= 5.9, "{:?}", pair);
            }
            for place in &picture.places {
                let middle = f32::midpoint(place.reach.x.start, place.reach.x.end);
                prop_assert_eq!(picture.at(middle, 60.0), Some(place.mark));
            }
        }
    }
}
