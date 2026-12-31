use proptest::prelude::*;

use super::{
    super::{
        picture::testing::{canvas, texts},
        testing::{compaction, days},
    },
    *,
};
use crate::ui::LIGHT;

const HOUR: Timestamp = 3_600_000;
/// Tuesday 29 December 2026.
const TODAY: Timestamp = 1_798_502_400_000;

fn chart(count: i64, compactions: Vec<Compaction>) -> CompactionsOverTime {
    let (frame, starts) = days(count);
    CompactionsOverTime::new(&frame, starts, compactions.len() as u64, compactions).unwrap()
}

fn of_subagent(compaction: Compaction) -> Compaction {
    Compaction {
        thread: ThreadId::Subagent("a17".to_owned()),
        subagent_type: Some("general-purpose".to_owned()),
        ..compaction
    }
}

fn canvas_of_efficiency(width: f32, scale_factor: f32) -> Canvas<'static> {
    Canvas {
        height: trend::HEIGHT,
        ..canvas(width, scale_factor)
    }
}

fn middle(area: &Area) -> (f32, f32) {
    (
        f32::midpoint(area.x.start, area.x.end),
        f32::midpoint(area.y.start, area.y.end),
    )
}

#[test]
fn a_dot_is_at_its_time_and_size() {
    let noon = TODAY - 24 * HOUR + 12 * HOUR;
    let main = compaction("a", noon, 300_000);
    let subagent = of_subagent(compaction("b", TODAY, 100_000));
    let picture = chart(3, vec![subagent, main]).picture(&canvas_of_efficiency(340.0, 1.0));
    assert_eq!(texts(&picture)[..3], ["0", "200K", "400K"]);
    let at: Vec<_> = picture.places.iter().map(|place| middle(&place.area)).collect();
    assert_eq!(at, [(190.0, 39.0), (240.5, 99.5)]);

    let shapes = &picture.shapes[picture.shapes.len() - 2..];
    let [
        Shape::Box { colour, corners, .. },
        Shape::Ring {
            colour: edge,
            inside,
            x,
            radius,
            ..
        },
    ] = shapes
    else {
        panic!("the first is filled and the second hollow: {shapes:?}");
    };
    assert_eq!((*colour, *edge, *inside), (LIGHT.slate, LIGHT.slate, Some(LIGHT.page)));
    assert_eq!(corners.top_left, 4.0);
    assert_eq!(*radius, (x.end - x.start) / 2.0);
}

#[test]
fn a_dot_says_what_it_is_and_leads_to_it() {
    let automatic = compaction("a", TODAY - 13 * 24 * HOUR + 12 * HOUR + 4 * 60_000, 304_000);
    let by_hand = Compaction {
        session_title: None,
        subagent_type: None,
        tokens_after: None,
        triggered_by: Some("manual".to_owned()),
        ..of_subagent(compaction("b", TODAY, 1000))
    };
    let figure = chart(30, vec![automatic.clone(), by_hand]);
    assert_eq!(
        figure.name(0),
        "16 Dec, 12:04, 304K to 27K, automatic, Import buoy readings, Main thread"
    );
    let details = figure.details(0);
    assert_eq!(details.title, "304K to 27K, automatic");
    assert!(details.is_title_strong);
    assert_eq!(details.lines, ["Import buoy readings"]);
    assert_eq!(
        details.note.as_deref(),
        Some("Main thread, 16 Dec, 12:04. Click for its timeline")
    );
    assert_eq!(
        figure.name(1),
        "29 Dec, 00:00, 1K, size after it not known, manual, Untitled session, Subagent"
    );
    let click = figure.click(0).unwrap();
    assert_eq!(click.session, automatic.session);
    assert_eq!(
        click.at,
        Selection::Compaction {
            thread: ThreadId::Main,
            id: "a".to_owned(),
            occurred_at: automatic.occurred_at,
        }
    );
}

#[test]
fn one_without_a_size_is_counted_but_not_drawn_at_zero() {
    let unknown = Compaction {
        tokens_before: None,
        ..compaction("a", TODAY, 0)
    };
    let figure = chart(3, vec![unknown, compaction("b", TODAY, 300_000)]);
    assert_eq!(figure.picture(&canvas_of_efficiency(357.0, 1.0)).places.len(), 1);
    assert_eq!(
        figure.summary(),
        "Compactions, by context size, 27 to 29 December 2026. There were 2, 1 of them without a known size"
    );
}

#[test]
fn a_shortened_list_says_so() {
    let (frame, starts) = days(1);
    let figure = CompactionsOverTime::new(&frame, starts, 1204, vec![compaction("a", TODAY, 1)]).unwrap();
    assert!(
        figure.summary().ends_with("The latest 1 of 1,204"),
        "{}",
        figure.summary()
    );
}

#[test]
fn without_compactions_only_the_axis_is_there() {
    let none = chart(1, Vec::new());
    assert_eq!(texts(&none.picture(&canvas_of_efficiency(357.0, 1.0))), ["0", "29 Dec"]);
    assert_eq!(none.first_stop(), None);
    assert!(none.summary().ends_with("There were none"));
    assert_eq!(
        chart(0, Vec::new()).summary(),
        "Compactions, by context size. Nothing was recorded"
    );
}

#[test]
fn the_pointer_means_the_nearest_dot_and_nothing_far_from_all() {
    let near = compaction("a", TODAY, 100_000);
    let other = compaction("b", TODAY + 2 * HOUR, 100_000);
    let far_above = compaction("c", TODAY + 20 * HOUR, 200_000);
    let picture = chart(1, vec![near, other, far_above]).picture(&canvas_of_efficiency(340.0, 1.0));
    let [(x, y), (other_x, _)] = [0, 1].map(|dot: usize| middle(&picture.places[dot].area));
    assert_eq!(other_x - x, 25.0);
    assert_eq!(picture.at(x + 11.0, y), Some(0));
    assert_eq!(picture.at(other_x - 11.0, y + 5.0), Some(1));
    assert_eq!(picture.at(x - 13.0, y), None);
    assert_eq!(picture.at(other_x + 13.0, y), None);
    assert_eq!((picture.at(x, y - 13.0), picture.at(x, y + 13.0)), (None, None));
}

#[test]
fn many_dots_at_one_place_are_each_reached_in_the_order_of_time() {
    let same_place = (0..1000).map(|number| compaction(&format!("{number:04}"), TODAY + number % 7, 200_000));
    let figure = chart(30, same_place.collect());
    let picture = figure.picture(&canvas_of_efficiency(204.0, 1.0));
    let (x, y) = middle(&picture.places[0].area);
    assert_eq!(picture.at(x, y), Some(999));

    let mut dot = figure.next(500, Direction::First).unwrap();
    assert_eq!(figure.next(dot, Direction::Before), None);
    let mut seen = vec![figure.dots[dot].compaction.clone()];
    while let Some(next) = figure.next(dot, Direction::After) {
        dot = next;
        seen.push(figure.dots[dot].compaction.clone());
    }
    assert_eq!((seen.len(), Some(dot)), (1000, figure.first_stop()));
    assert!(seen.is_sorted_by_key(|compaction| (compaction.occurred_at, compaction.id.clone())));
}

#[test]
fn a_dot_stays_the_same_when_others_come_and_go() {
    let at = |id: &str, hour: i64| compaction(id, TODAY + hour * HOUR, 200_000);
    let before = chart(1, vec![at("a", 1), at("b", 2), at("c", 5)]);
    let after = chart(1, vec![at("new", 0), at("b", 2), at("c", 5), at("d", 6)]);
    assert_eq!((after.same(&before, 1), after.same(&before, 2)), (Some(1), Some(2)));
    assert_eq!(after.id(1), before.id(1));
    assert_eq!((after.same(&before, 0), after.stop_after(&before, 0)), (None, Some(0)));
    assert_eq!(chart(1, Vec::new()).stop_after(&before, 0), None);
}

#[test]
fn an_id_only_counts_within_its_thread_and_session() {
    let main = compaction("a", TODAY, 1000);
    let elsewhere = Compaction {
        session: SessionKey {
            id: "another".to_owned(),
            ..main.session.clone()
        },
        ..main.clone()
    };
    let all = chart(1, vec![main.clone(), of_subagent(main.clone()), elsewhere]);
    let mut ids = [0, 1, 2].map(|dot| all.id(dot)).to_vec();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    let places = [0, 1, 2].map(|dot| all.same(&all, dot));
    assert_eq!(places, [Some(0), Some(1), Some(2)]);
}

#[test]
fn a_day_of_25_hours_is_not_longer_than_others() {
    let zone = "Europe/London";
    let (frame, _) = days(1);
    let day = |day: i8| jiff::civil::Date::constant(2026, 10, day);
    let start = |date: jiff::civil::Date| date.in_tz(zone).unwrap().timestamp().as_millisecond();
    let frame = TimeFrame {
        filter: lustrum_model::Filter::new(zone, lustrum_model::DateRange::default()),
        period: Some(lustrum_model::Period {
            first: day(25),
            last: day(26),
        }),
        ..frame
    };
    let starts = [start(day(25)), start(day(26))];
    let late = compaction("a", starts[0] + 25 * HOUR / 2, 1000);
    let early = compaction("b", starts[1] + 12 * HOUR, 1000);
    let figure = CompactionsOverTime::new(&frame, starts, 2, vec![late, early]).unwrap();
    let picture = figure.picture(&canvas_of_efficiency(240.0, 1.0));
    let at = [0, 1].map(|dot: usize| middle(&picture.places[dot].area).0);
    assert_eq!(at, [90.0, 190.0]);
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn every_dot_is_round_inside_and_found_at_its_middle(
        each in prop::collection::vec((0..30 * 24 * HOUR, 0_u64..1_000_000, any::<bool>()), 1..=200),
        width in trend::LEAST_WIDTH..1500.0,
        scale_factor in prop::sample::select(vec![1.0_f32, 1.25, 1.5, 1.75, 2.0]),
    ) {
        let each = each.iter().enumerate().map(|(number, (before_end, tokens, is_main))| {
            let compaction = compaction(&number.to_string(), TODAY + 24 * HOUR - 1 - before_end, *tokens);
            if *is_main { compaction } else { of_subagent(compaction) }
        });
        let figure = chart(30, each.collect());
        let picture = figure.picture(&canvas_of_efficiency(width, scale_factor));
        prop_assert_eq!(picture.places.len(), figure.dots.len());
        prop_assert!(picture.places.is_sorted_by(|one, other| one.reach.x.start <= other.reach.x.start));
        for place in &picture.places {
            let Area { x, y } = &place.area;
            for edge in [x.start, x.end, y.start, y.end].map(|edge| edge * scale_factor) {
                prop_assert!((edge - edge.round()).abs() < 1e-2, "{}", edge);
            }
            prop_assert!(((x.end - x.start) - (y.end - y.start)).abs() < 1e-3);
            let (middle_x, middle_y) = middle(&place.area);
            prop_assert!((39.0..=width + 1.0).contains(&middle_x) && (7.0..=131.0).contains(&middle_y));
            let found = &picture.places[picture.at(middle_x, middle_y).unwrap()];
            prop_assert_eq!(middle(&found.area), (middle_x, middle_y));
        }
    }
}
