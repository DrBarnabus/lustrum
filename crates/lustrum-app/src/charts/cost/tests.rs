use std::sync::Arc;

use jiff::{ToSpan, civil::Date, tz::TimeZone};
use lustrum_model::{BucketSize, CostBucket, CostSeries, CostStack, Period, Timestamp};
use proptest::prelude::*;

use super::{
    super::{
        picture::testing::{canvas, texts},
        testing::{overview, request},
    },
    *,
};
use crate::ui::{LIGHT, drawing::ASCENT};

const DOLLAR: u64 = 1_000_000_000;
/// Tuesday 29 December 2026, 16:30.
const NOW: Timestamp = 1_798_561_800_000;
const DAY: Timestamp = 86_400_000;

fn model(name: &str) -> Group {
    Group::Model(Some(name.to_owned()))
}

fn dollars(amount: f64) -> Cost {
    Cost {
        nanodollars: Some((amount * DOLLAR as f64).round() as u64),
        unpriced_tokens: 0,
    }
}

const UNPRICED: Cost = Cost {
    nanodollars: None,
    unpriced_tokens: 3_100_000,
};

/// Models that are called `own-` have colours in the order of their names.
fn days(rows: &[(&str, &[Cost])]) -> CostOverTime {
    let rows: Vec<_> = rows.iter().map(|(name, costs)| (model(name), costs.to_vec())).collect();
    days_until(NOW, rows)
}

fn days_until(now: Timestamp, rows: Vec<(Group, Vec<Cost>)>) -> CostOverTime {
    let count = rows.iter().map(|(_, costs)| costs.len()).max().unwrap_or(0);
    let today = now - now % DAY;
    let starts: Vec<_> = (0..count).map(|day| today - (count - 1 - day) as i64 * DAY).collect();
    let date = |at| {
        TimeZone::UTC
            .to_datetime(jiff::Timestamp::from_millisecond(at).unwrap())
            .date()
    };
    let period = starts.first().map(|first| Period {
        first: date(*first),
        last: date(today),
    });
    let buckets = starts.iter().enumerate().map(|(day, starts_at)| {
        let costs: Vec<_> = rows.iter().map(|(_, costs)| costs[day]).collect();
        CostBucket {
            starts_at: *starts_at,
            cost: sum(&costs),
        }
    });
    let is_own = |group: &&Group| matches!(group, Group::Model(Some(name)) if name.starts_with("own-"));
    let mut own: Vec<_> = rows.iter().map(|(group, _)| group).filter(is_own).cloned().collect();
    own.sort();
    let mut places = ColourPlaces::default();
    places.renew(own.into_iter().map(|group| (group, Cost::ZERO)));
    let series = CostSeries {
        bucket_size: BucketSize::Day,
        buckets: buckets.collect(),
        stacks: rows
            .into_iter()
            .map(|(group, costs)| CostStack { group, costs })
            .collect(),
    };
    let overview = Overview {
        period,
        cost_over_time: series,
        ..overview()
    };
    CostOverTime::new(&request(now), &overview, &places).unwrap()
}

fn mark(bar: usize, kind: Option<usize>) -> CostMark {
    CostMark { bar, kind }
}

fn colours_of(picture: &Picture<CostMark>) -> Vec<gpui_kit::Hsla> {
    let bars = picture.shapes.iter().filter_map(|shape| match shape {
        Shape::Box { colour, .. } if ![LIGHT.hairline, LIGHT.strong_line].contains(colour) => Some(*colour),
        _ => None,
    });
    bars.collect()
}

fn slices(figure: &CostOverTime, kind: usize) -> Vec<Option<String>> {
    figure.slice_of_kind(kind).models
}

#[test]
fn parts_are_stacked_in_the_order_of_colours_with_the_others_on_top() {
    let figure = days(&[
        ("own-b", &[dollars(50.0)]),
        ("grey-1", &[dollars(20.0)]),
        ("own-a", &[dollars(20.0)]),
        ("grey-2", &[dollars(10.0)]),
    ]);
    let picture = figure.picture(&canvas(1144.0, 1.0));
    assert_eq!(colours_of(&picture), [LIGHT.data[0], LIGHT.data[1], LIGHT.others]);
    let legend: Vec<_> = figure
        .legend()
        .map(|entry| (entry.name.to_owned(), entry.colour, entry.amount))
        .collect();
    assert_eq!(
        legend,
        [
            ("own-a".to_owned(), Some(0), "$20.00".to_owned()),
            ("own-b".to_owned(), Some(1), "$50.00".to_owned()),
            ("2 others".to_owned(), None, "$30.00".to_owned()),
        ]
    );
    assert_eq!(slices(&figure, 1), [Some("own-b".to_owned())]);
    assert_eq!(
        slices(&figure, 2),
        [Some("grey-1".to_owned()), Some("grey-2".to_owned())]
    );
}

#[test]
fn bars_are_as_high_as_their_amounts() {
    let figure = days(&[("own-a", &[dollars(60.0), dollars(0.0), dollars(120.0), dollars(0.001)])]);
    let picture = figure.picture(&canvas(1144.0, 1.0));
    let tops: Vec<_> = picture
        .places
        .iter()
        .filter(|place| place.mark.kind.is_none())
        .map(|place| place.area.y.start)
        .collect();
    assert_eq!(tops, [96.0, 180.0, 12.0, 178.0]);
    assert_eq!(texts(&picture)[..4], ["$0", "$40", "$80", "$120"]);
}

#[test]
fn the_highest_bar_has_its_amount_and_the_last_one_is_not_over() {
    let highest = |costs: &[Cost]| {
        let figure = days(&[("own-a", costs)]);
        let picture = figure.picture(&canvas(1144.0, 1.0));
        let texts = texts(&picture)
            .into_iter()
            .filter(|text| !text.contains("Dec") && !text.starts_with("$0"));
        texts
            .skip(figure.scale.amounts().count() - 1)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let tuesday = dollars(30.0);
    assert_eq!(
        highest(&[dollars(104.12), dollars(1.0), tuesday]),
        ["$104.12", "so far"]
    );
    assert_eq!(highest(&[dollars(1.0), tuesday]), ["$30.00 so far"]);
    assert_eq!(highest(&[dollars(5.0), dollars(5.0), Cost::ZERO]), ["$5.00", "so far"]);
    let partly = Cost {
        unpriced_tokens: 5000,
        ..dollars(80.0)
    };
    assert_eq!(highest(&[partly, dollars(1.0)]), ["≥ $80.00", "so far"]);
    assert_eq!(highest(&[Cost::ZERO, Cost::ZERO]), ["so far"]);
}

#[test]
fn labels_do_not_run_into_each_other_or_into_a_bar() {
    let mut costs = vec![dollars(10.0); 90];
    costs[88] = dollars(100.0);
    let figure = days(&[("own-a", &costs)]);
    let canvas = canvas(640.0, 1.0);
    let picture = figure.picture(&canvas);
    let label = |wanted: &str| {
        let found = picture.shapes.iter().find_map(|shape| match shape {
            Shape::Text { text, x, top, .. } if text == wanted => Some((*x, *x + (canvas.measure)(text), *top)),
            _ => None,
        });
        found.unwrap()
    };
    let (amount, so_far) = (label("$100.00"), label("so far"));
    assert!(amount.1 < so_far.0, "{amount:?} {so_far:?}");
    assert!(so_far.1 <= 640.0);
    let top = picture
        .places
        .iter()
        .map(|place| place.area.y.start)
        .fold(HEIGHT, f32::min);
    assert!(amount.2 + LINE_HEIGHT <= top && so_far.2 + LINE_HEIGHT <= top);
}

#[test]
fn usage_without_a_price_is_neither_nothing_nor_a_cost() {
    let figure = days(&[
        ("own-a", &[Cost::ZERO, Cost::ZERO, dollars(8.0)]),
        ("unlisted", &[UNPRICED, Cost::ZERO, UNPRICED]),
    ]);
    let picture = figure.picture(&canvas(1144.0, 1.0));
    let outlines = picture
        .shapes
        .iter()
        .filter(|shape| matches!(shape, Shape::Ring { .. }));
    assert_eq!(outlines.count(), 1);
    let area = |bar| {
        let place = picture.places.iter().find(|place| place.mark == mark(bar, None));
        place.unwrap().area.y.clone()
    };
    assert_eq!((area(0), area(1)), (172.0..180.0, 180.0..180.0));
    for scale_factor in [1.0, 1.5, 2.0] {
        let shapes = figure.picture(&self::canvas(1144.0, scale_factor)).shapes;
        let width = shapes.iter().find_map(|shape| match shape {
            Shape::Ring { width, .. } => Some(*width),
            _ => None,
        });
        // One point, or the whole pixels nearest to it.
        let width = width.unwrap();
        assert!((width - 1.0).abs() < 0.34, "{width} at {scale_factor}");
    }

    assert_eq!(
        figure.name(mark(0, None)),
        "Sunday 27 December, 3.1M tokens without a known price"
    );
    assert_eq!(figure.name(mark(1, None)), "Monday 28 December, $0.00");
    assert_eq!(figure.name(mark(2, None)), "Tuesday 29 December so far, at least $8.00");
    assert_eq!(figure.legend().count(), 1);

    let unknown = figure.details(mark(0, None));
    assert_eq!(unknown.amount, "No price");
    assert_eq!(unknown.note.as_deref(), Some("3.1M tokens have no known price"));
    let partly = figure.details(mark(2, None));
    assert_eq!(partly.amount, "≥ $8.00");
    assert_eq!(
        partly.note.as_deref(),
        Some("Without 3.1M tokens that have no known price")
    );
    let parts: Vec<_> = partly
        .parts
        .iter()
        .map(|part| (part.name.as_str(), part.amount.as_str()))
        .collect();
    assert_eq!(parts, [("own-a", "$8.00"), ("unlisted", "No price")]);
    let nothing = figure.details(mark(1, None));
    assert_eq!((nothing.parts.len(), nothing.note), (0, None));
}

#[test]
fn a_partly_known_cost_below_a_cent_is_at_least_nothing() {
    let tiny = Cost {
        unpriced_tokens: 5000,
        ..dollars(0.001)
    };
    let figure = days(&[("own-1", &[tiny])]);
    let picture = figure.picture(&canvas(1144.0, 1.0));
    assert!(texts(&picture).contains(&"≥ $0.00 so far"), "{:?}", texts(&picture));
    assert_eq!(figure.details(mark(0, None)).amount, "≥ $0.00");
    assert_eq!(figure.name(mark(0, None)), "Tuesday 29 December so far, at least $0.00");
}

#[test]
fn only_usage_without_a_price_has_an_axis_without_amounts() {
    let figure = days(&[("unlisted", &[UNPRICED, UNPRICED])]);
    let picture = figure.picture(&canvas(1144.0, 1.0));
    assert_eq!(texts(&picture), ["$0", "so far", "28 Dec", "29 Dec"]);
    assert!(
        figure.summary().ends_with("Nothing in it has a known cost above $0.00"),
        "{}",
        figure.summary()
    );
}

#[test]
fn nothing_at_all_is_an_empty_axis() {
    let figure = days(&[]);
    let picture = figure.picture(&canvas(1144.0, 1.0));
    assert_eq!(texts(&picture), ["$0"]);
    assert_eq!(picture.places, []);
    assert_eq!(figure.first_stop(), None);
    assert_eq!(figure.summary(), "Cost per day. Nothing was recorded");
}

#[test]
fn a_mark_is_named_in_words() {
    let figure = days(&[
        ("own-a", &[dollars(34.34), dollars(14.2)]),
        ("own-b", &[dollars(70.0), dollars(1.0)]),
    ]);
    assert_eq!(figure.name(mark(0, Some(0))), "Monday 28 December, own-a, $34.34");
    assert_eq!(
        figure.name(mark(1, Some(0))),
        "Tuesday 29 December so far, own-a, $14.20"
    );
    assert_eq!(
        figure.summary(),
        "Cost per day, 28 to 29 December 2026, stacked by model. The highest is $104.34, Monday 28 December"
    );
    let details = figure.details(mark(1, Some(1)));
    assert_eq!(details.title, "Tue 29 Dec 2026, so far");
    let meant: Vec<_> = details.parts.iter().map(|part| part.is_meant).collect();
    assert_eq!(meant, [false, true]);
}

#[test]
fn a_slice_has_the_days_of_its_bar_and_the_model_of_its_part() {
    let figure = days(&[("own-a", &[dollars(1.0), dollars(2.0)])]);
    let day = Date::constant(2026, 12, 28);
    let whole = Slice {
        dates: Some(Period { first: day, last: day }),
        ..Slice::default()
    };
    assert_eq!(figure.slice(mark(0, None)), whole);
    let part = Slice {
        models: vec![Some("own-a".to_owned())],
        ..whole
    };
    assert_eq!(figure.slice(mark(0, Some(0))), part);

    let weeks = days(&[("own-a", &[dollars(1.0); 365])]);
    let week = Period {
        first: Date::constant(2026, 12, 28),
        last: Date::constant(2026, 12, 29),
    };
    assert_eq!(weeks.slice(mark(52, None)).dates, Some(week));
}

#[test]
fn an_hour_is_a_slice_of_its_date_and_hour() {
    let day = Date::constant(2026, 10, 25);
    let zone = TimeZone::get("Europe/London").unwrap();
    let start = zone.to_timestamp(day.at(0, 0, 0, 0)).unwrap();
    let buckets = (0..25).map(|hour| CostBucket {
        starts_at: start.checked_add(i64::from(hour).hours()).unwrap().as_millisecond(),
        cost: dollars(1.0),
    });
    let series = CostSeries {
        bucket_size: BucketSize::Hour,
        buckets: buckets.collect(),
        stacks: vec![CostStack {
            group: Group::Model(None),
            costs: vec![dollars(1.0); 25],
        }],
    };
    let period = Period { first: day, last: day };
    let overview = Overview {
        period: Some(period),
        cost_over_time: series,
        ..overview()
    };
    let mut request = request(NOW);
    request.filter.time_zone = "Europe/London".to_owned();
    let figure = CostOverTime::new(&request, &overview, &ColourPlaces::default()).unwrap();
    for bar in [1, 2] {
        let slice = figure.slice(mark(bar, Some(0)));
        assert_eq!(slice.dates, Some(period));
        assert_eq!(slice.hours, [1.try_into().unwrap()]);
        assert_eq!(slice.models, [None]);
    }
    assert_eq!(
        figure.name(mark(1, Some(0))),
        "Sunday 25 October, 01:00 to 02:00 BST, Model not known, $1.00"
    );
    assert_eq!(figure.title(), "Cost per hour");
}

#[test]
fn the_keyboard_goes_through_parts_and_bars() {
    let figure = days(&[
        ("own-a", &[dollars(5.0), dollars(1.0), dollars(2.0)]),
        ("own-b", &[dollars(5.0), Cost::ZERO, dollars(2.0)]),
        ("own-c", &[Cost::ZERO, dollars(1.0), Cost::ZERO]),
    ]);
    let next = |bar, kind, direction| figure.next(mark(bar, kind), direction);
    assert_eq!(figure.first_stop(), Some(mark(2, None)));
    for (from, direction, to) in [
        ((2, None), Direction::Above, Some((2, Some(0)))),
        ((2, Some(0)), Direction::Above, Some((2, Some(1)))),
        ((2, Some(1)), Direction::Above, None),
        ((2, Some(0)), Direction::Below, Some((2, None))),
        ((2, None), Direction::Below, None),
        ((1, Some(2)), Direction::Below, Some((1, Some(0)))),
        ((2, None), Direction::Before, Some((1, None))),
        ((2, Some(1)), Direction::Before, Some((0, Some(1)))),
        ((1, Some(2)), Direction::After, None),
        ((0, None), Direction::Before, None),
        ((2, Some(1)), Direction::First, Some((0, Some(1)))),
        ((0, None), Direction::Last, Some((2, None))),
    ] {
        let to = to.map(|(bar, kind)| mark(bar, kind));
        assert_eq!(next(from.0, from.1, direction), to, "{from:?} {direction:?}");
    }
}

#[test]
fn a_mark_is_found_again_after_new_data() {
    let before = days(&[
        ("own-b", &[dollars(1.0), dollars(2.0)]),
        ("grey", &[dollars(1.0), dollars(1.0)]),
    ]);
    let after = days(&[
        ("own-a", &[Cost::ZERO, dollars(1.0), dollars(3.0)]),
        ("own-b", &[dollars(9.0), Cost::ZERO, dollars(2.0)]),
        ("grey", &[dollars(1.0), dollars(1.0), dollars(1.0)]),
        ("more", &[dollars(1.0), dollars(1.0), dollars(5.0)]),
    ]);
    assert_eq!(after.same(&before, mark(1, None)), Some(mark(2, None)));
    assert_eq!(after.same(&before, mark(1, Some(0))), Some(mark(2, Some(1))));
    assert_eq!(after.same(&before, mark(1, Some(1))), Some(mark(2, Some(2))));
    assert_eq!(after.same(&before, mark(0, Some(0))), None);
    assert_eq!(before.same(&after, mark(0, None)), None);
}

#[test]
fn a_hover_text_adds_up_what_it_has_no_room_for() {
    let names: Vec<_> = (0..40).map(|number| format!("project {number:02}")).collect();
    let rows: Vec<_> = names.iter().map(|name| (name.as_str(), [dollars(2.0)])).collect();
    let rows: Vec<_> = rows.iter().map(|(name, costs)| (*name, &costs[..])).collect();
    let figure = days(&rows);
    let details = figure.details(mark(0, None));
    assert_eq!(details.parts.len(), MOST_LISTED);
    let rest = details.parts.last().unwrap();
    assert_eq!((rest.name.as_str(), rest.amount.as_str()), ("29 more", "$58.00"));
    assert_eq!(
        figure.legend().map(|entry| entry.name.to_owned()).collect::<Vec<_>>(),
        ["40 others"]
    );
    assert_eq!(slices(&figure, 0).len(), 40);
}

#[test]
fn a_hover_text_lists_twelve_lines_and_no_more() {
    let names: Vec<_> = (0..20).map(|number| format!("grey-{number:02}")).collect();
    let costs = [dollars(2.0)];
    let rows: Vec<_> = names
        .iter()
        .take(MOST_LISTED)
        .map(|name| (name.as_str(), &costs[..]))
        .collect();
    let parts = days(&rows).details(mark(0, None)).parts;
    assert_eq!(parts.len(), MOST_LISTED);
    assert!(parts.iter().all(|part| part.name.starts_with("grey-")));

    // Those without a price aren't among the others, so they are listed beside them.
    let unpriced = [UNPRICED];
    let mut rows: Vec<_> = names.iter().map(|name| (name.as_str(), &unpriced[..])).collect();
    rows.extend([("priced-1", &costs[..]), ("priced-2", &costs[..])]);
    let parts = days(&rows).details(mark(0, Some(0))).parts;
    assert_eq!(parts.len(), MOST_LISTED);
    assert_eq!(parts.last().map(|part| part.name.as_str()), Some("10 more"));
}

#[test]
fn an_hour_still_to_come_says_so() {
    let today = NOW - NOW % DAY;
    let cost = |hour: i64| if hour <= 16 { dollars(1.0) } else { Cost::ZERO };
    let series = CostSeries {
        bucket_size: BucketSize::Hour,
        buckets: (0..24)
            .map(|hour| CostBucket {
                starts_at: today + hour * DAY / 24,
                cost: cost(hour),
            })
            .collect(),
        stacks: vec![CostStack {
            group: model("own-a"),
            costs: (0..24).map(cost).collect(),
        }],
    };
    let day = Date::constant(2026, 12, 29);
    let overview = Overview {
        period: Some(Period { first: day, last: day }),
        cost_over_time: series,
        ..overview()
    };
    let figure = CostOverTime::new(&request(NOW), &overview, &ColourPlaces::default()).unwrap();
    let to_come = figure.details(mark(17, None));
    assert_eq!(
        to_come,
        Details {
            title: "Tue 29 Dec 2026, 17:00 to 18:00".to_owned(),
            note: Some("Still to come".to_owned()),
            ..Details::default()
        }
    );
    assert_eq!(
        figure.name(mark(17, None)),
        "Tuesday 29 December, 17:00 to 18:00, still to come"
    );
}

#[test]
fn only_the_top_of_a_bar_is_round_and_less_so_if_it_is_low_or_narrow() {
    let radii = |figure: CostOverTime, width| {
        let shapes = figure.picture(&canvas(width, 1.0)).shapes.into_iter();
        let parts = shapes.filter_map(|shape| match shape {
            Shape::Box { colour, corners, .. } if LIGHT.data.contains(&colour) => {
                Some((corners.top_left, corners.top_right, corners.bottom_left))
            }
            _ => None,
        });
        parts.collect::<Vec<_>>()
    };
    let round = |radius| (radius, radius, 0.0);

    let two_parts = days(&[("own-a", &[dollars(10.0)]), ("own-b", &[dollars(10.0)])]);
    assert_eq!(radii(two_parts, 1144.0), [round(0.0), round(3.0)]);
    let low = days(&[("own-a", &[dollars(1000.0), dollars(0.001)])]);
    assert_eq!(radii(low, 1144.0), [round(3.0), round(2.0)]);
    let narrow = days(&[("own-a", &[dollars(10.0); 90])]);
    assert_eq!(radii(narrow, 640.0), [round(1.0); 90]);
}

#[test]
fn labels_keep_apart_where_there_is_room() {
    let label = |start, width, top| Label {
        text: String::new(),
        start,
        width,
        top,
    };
    // Of the chart, the other label, this one, and where this one then starts.
    for (room, other, (start, top), expected) in [
        (200.0, 100.0, (10.0, 50.0), Some(10.0)),
        (200.0, 100.0, (44.0, 50.0), Some(44.0)),
        (200.0, 100.0, (45.0, 50.0), Some(44.0)),
        (200.0, 100.0, (146.0, 50.0), Some(146.0)),
        (200.0, 100.0, (145.0, 50.0), Some(44.0)),
        (200.0, 100.0, (100.0, 36.0), Some(100.0)),
        (200.0, 100.0, (100.0, 64.0), Some(100.0)),
        (200.0, 100.0, (100.0, 37.0), Some(44.0)),
        (200.0, 56.0, (56.0, 50.0), Some(0.0)),
        (200.0, 20.0, (20.0, 50.0), Some(66.0)),
        (116.0, 20.0, (20.0, 50.0), Some(66.0)),
        (115.0, 20.0, (20.0, 50.0), None),
    ] {
        let beside = label(start, 50.0, top).start_beside(&label(other, 40.0, 50.0), room);
        assert_eq!(beside, expected, "{start} at {top}, beside {other} in {room}");
    }
}

#[test]
fn the_focus_ring_of_a_day_without_cost_is_below_its_text() {
    let canvas = canvas(600.0, 1.0);
    let picture = days(&[("own-a", &[dollars(5.0), Cost::ZERO])]).picture(&canvas);
    let tops = picture.shapes.iter().filter_map(|shape| match shape {
        Shape::Text { text, top, .. } if text == "so far" => Some(*top),
        _ => None,
    });
    let ring = picture.ring(mark(1, None)).unwrap();
    assert_eq!(tops.map(|top| top + ASCENT < ring.y.start).collect::<Vec<_>>(), [true]);
}

#[test]
fn pointing_at_the_others_says_what_they_cost_together() {
    let figure = days(&[
        ("own-a", &[dollars(5.0), dollars(5.0)]),
        ("grey-1", &[dollars(2.0), Cost::ZERO]),
        ("grey-2", &[dollars(1.0), dollars(1.0)]),
        ("unlisted", &[UNPRICED, Cost::ZERO]),
    ]);
    let parts = |bar, kind| {
        let details = figure.details(mark(bar, kind));
        let parts = details.parts.into_iter();
        parts
            .map(|part| (part.name, part.amount, part.is_meant))
            .collect::<Vec<_>>()
    };
    let part = |name: &str, amount: &str, is_meant| (name.to_owned(), amount.to_owned(), is_meant);
    assert_eq!(
        parts(0, Some(1)),
        [
            part("own-a", "$5.00", false),
            part("2 others", "$3.00", true),
            part("unlisted", "No price", false),
        ]
    );
    assert_eq!(parts(1, Some(1))[1], part("2 others", "$1.00", true));
    assert_eq!(parts(0, None).len(), 4);
}

#[test]
fn a_mark_keeps_its_id_when_only_its_numbers_change() {
    let before = days(&[("own-a", &[dollars(1.0)]), ("grey", &[dollars(1.0)])]);
    let after = days(&[
        ("own-a", &[dollars(2.0)]),
        ("grey", &[dollars(3.0)]),
        ("more", &[dollars(1.0)]),
    ]);
    for kind in [None, Some(0), Some(1)] {
        assert_eq!(before.id(mark(0, kind)), after.id(mark(0, kind)));
    }
    assert_ne!(before.id(mark(0, Some(0))), before.id(mark(0, Some(1))));
}

#[test]
fn a_figure_can_be_worked_out_on_another_thread() {
    fn is_sendable<T: Send + Sync + 'static>() {}
    is_sendable::<Arc<CostOverTime>>();
}

fn any_cost() -> impl Strategy<Value = Cost> {
    prop_oneof![
        Just(Cost::ZERO),
        Just(UNPRICED),
        (1_u64..200 * DOLLAR).prop_map(|nanodollars| Cost {
            nanodollars: Some(nanodollars),
            unpriced_tokens: 0
        }),
        any::<u64>().prop_map(|nanodollars| Cost {
            nanodollars: Some(nanodollars / 1000),
            unpriced_tokens: 7
        }),
    ]
}

prop_compose! {
    fn any_figure()(
        count in 1_usize..500, kinds in 1_usize..12
    )(
        rows in prop::collection::vec(prop::collection::vec(any_cost(), count), kinds)
    ) -> CostOverTime {
        let rows = rows.into_iter().enumerate().map(|(place, costs)| {
            let name = if place < 7 { format!("own-{place}") } else { format!("grey-{place}") };
            (model(&name), costs)
        });
        days_until(NOW, rows.collect())
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, cases: 96, ..ProptestConfig::default() })]

    #[test]
    fn every_mark_is_drawn_and_can_be_pointed_at(
        figure in any_figure(), width in 240.0_f32..2500.0, scale_factor in 1.0_f32..3.0
    ) {
        let canvas = canvas(width, scale_factor);
        let picture = figure.picture(&canvas);
        let bars = figure.bars.len();
        prop_assert!(bars as f32 <= width * scale_factor);
        let marks: usize = figure.bars.iter().map(|bar| 1 + bar.parts.len()).sum();
        prop_assert_eq!(picture.places.len(), marks);
        for place in &picture.places {
            let (x, y) = (&place.area.x, &place.area.y);
            prop_assert!((x.end - x.start) * scale_factor > 0.9);
            prop_assert!(x.start >= 0.0 && x.end <= width + 1.0);
            let is_part = place.mark.kind.is_some();
            let at = if is_part { f32::midpoint(y.start, y.end) } else { HEIGHT - BELOW_FOOT + 4.0 };
            prop_assert!(!is_part || (y.end - y.start) * scale_factor > 0.9, "{:?}", place);
            prop_assert_eq!(picture.at(f32::midpoint(x.start, x.end), at), Some(place.mark));
            prop_assert!(picture.ring(place.mark).is_some());
        }
    }

    #[test]
    fn the_keyboard_reaches_every_mark(figure in any_figure()) {
        let mut reached = 0;
        let mut bar = figure.next(figure.first_stop().unwrap(), Direction::First);
        while let Some(whole) = bar {
            let mut part = Some(whole);
            while let Some(mark) = part {
                reached += 1;
                prop_assert!(!figure.name(mark).is_empty());
                part = figure.next(mark, Direction::Above);
            }
            bar = figure.next(whole, Direction::After);
        }
        let marks: usize = figure.bars.iter().map(|bar| 1 + bar.parts.len()).sum();
        prop_assert_eq!(reached, marks);
    }

    #[test]
    fn a_figure_finds_its_own_marks_again(figure in any_figure()) {
        for place in figure.picture(&canvas(800.0, 1.0)).places {
            prop_assert_eq!(figure.same(&figure, place.mark), Some(place.mark));
        }
    }
}
