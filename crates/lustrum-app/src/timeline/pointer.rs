use super::{
    drawing::{narrowest_call, narrowest_denied, narrowest_failure, width_of_compaction},
    lanes::{Content, Lanes, Row},
    layout::{Item, Layout},
    zoom::Scale,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Item(Item),
    ClosedGroup(usize),
}

const REACH_AROUND_NARROW: f32 = 2.0;
const NOTE_WIDTH: f32 = 90.0;

pub fn hit(layout: &Layout, lanes: &Lanes, scale: &Scale, scale_factor: f32, (x, y): (f32, f32)) -> Option<Hit> {
    let position = f64::from(x * scale_factor);
    if position < 0.0 || position > f64::from(scale.width()) {
        return None;
    }
    let lane = lanes.at(y)?;
    if let Content::ClosedGroup(group) = lane.content {
        return Some(Hit::ClosedGroup(group));
    }
    let row = lane.rows().find(|row| (row.top..row.top + row.height).contains(&y))?;
    in_row(layout, &row, scale, scale_factor, position, y).map(Hit::Item)
}

fn in_row(layout: &Layout, row: &Row<'_>, scale: &Scale, scale_factor: f32, position: f64, y: f32) -> Option<Item> {
    let look = row.look;
    let is_within = |height: f32| (y - row.middle()).abs() <= height / 2.0 + 1.0;
    let near = f64::from(REACH_AROUND_NARROW * scale_factor);
    let threads = || {
        row.threads
            .iter()
            .filter_map(|place| Some((*place, layout.thread(*place)?)))
    };

    for reach in [0.0, near] {
        let width = width_of_compaction(scale_factor);
        // The line of a compaction is drawn around its moment.
        let from_start = position + f64::from(width / 2);
        let compaction = threads()
            .filter(|_| is_within(look.compaction))
            .find_map(|(thread, laid_out)| {
                let compaction = laid_out.compactions.at(from_start, scale, width, reach)?;
                Some(Item::Compaction { thread, compaction })
            });
        if compaction.is_some() {
            return compaction;
        }
        let call = threads().find_map(|(thread, laid_out)| {
            let failures = (&laid_out.failures, look.failure, narrowest_failure(scale_factor));
            let denied = (&laid_out.denied, look.call, narrowest_denied(scale_factor));
            let succeeded = (&laid_out.succeeded, look.call, narrowest_call(scale_factor));
            let unfinished = (&laid_out.unfinished, look.call, narrowest_call(scale_factor));
            [failures, denied, succeeded, unfinished]
                .into_iter()
                .find_map(|(calls, height, narrowest)| {
                    let span = is_within(height).then(|| calls.spans.at(position, scale, narrowest, reach))??;
                    Some(Item::Call {
                        thread,
                        call: calls.call(span)?,
                    })
                })
        });
        if call.is_some() {
            return call;
        }
    }
    let at_work = threads().find(|(_, laid_out)| laid_out.work.at(position, scale, 1, 0.0).is_some());
    if let Some((thread, _)) = at_work.filter(|_| is_within(look.work)) {
        return Some(Item::Thread(thread));
    }
    match row.threads {
        [thread] => note(layout, *thread, scale, scale_factor, position),
        _ => None,
    }
}

fn note(layout: &Layout, thread: usize, scale: &Scale, scale_factor: f32, position: f64) -> Option<Item> {
    let width = f64::from(NOTE_WIDTH * scale_factor);
    let end = f64::from(scale.width());
    let time = layout.thread(thread)?.time.as_ref()?;
    let is_before = scale.position(time.end) < 0.0 && position <= width;
    let is_after = scale.position(time.start) > end && position >= end - width;
    (is_before || is_after).then_some(Item::Thread(thread))
}

#[cfg(test)]
mod tests {
    use lustrum_model::{Outcome, ThreadDetail, ThreadId};
    use proptest::prelude::*;

    use super::{
        super::{
            drawing::{Artist, tests::with_artist},
            made_up::{
                HOUR, MINUTE, SECOND, call, compaction, failed, main_thread, many_subagents, session, subagent, thread,
                unfinished,
            },
        },
        *,
    };

    fn at(artist: &Artist<'_>, x: f32, y: f32) -> Option<Hit> {
        hit(artist.layout, artist.lanes, &artist.scale, artist.scale_factor, (x, y))
    }

    fn of_main(call: usize) -> Option<Hit> {
        Some(Hit::Item(Item::Call { thread: 0, call }))
    }

    #[test]
    fn what_is_in_front_is_hit_first() {
        let main = ThreadDetail {
            compactions: vec![compaction("a", 80 * SECOND, 9, 1)],
            ..main_thread(vec![
                unfinished(call("a", "Bash", 0..0)),
                call("b", "Read", 20 * SECOND..40 * SECOND),
                failed(call("c", "Bash", 30 * SECOND..32 * SECOND)),
                call("d", "Read", 79 * SECOND..94 * SECOND),
            ])
        };
        with_artist(
            session(vec![main]),
            Some(94 * SECOND),
            false,
            |_| {},
            |artist| {
                for (x, y, expected) in [
                    (100.0, 30.0, of_main(0)),
                    (250.0, 30.0, of_main(1)),
                    (305.0, 30.0, of_main(2)),
                    (305.0, 16.0, of_main(2)),
                    (250.0, 16.0, Some(Hit::Item(Item::Thread(0)))),
                    (250.0, 5.0, None),
                    (
                        799.5,
                        30.0,
                        Some(Hit::Item(Item::Compaction {
                            thread: 0,
                            compaction: 0,
                        })),
                    ),
                    (-1.0, 30.0, None),
                    (941.0, 30.0, None),
                    (250.0, 200.0, None),
                ] {
                    assert_eq!(at(&artist, x, y), expected, "{x}, {y}");
                }
            },
        );
    }

    #[test]
    fn a_compaction_nearby_gives_way_to_what_the_pointer_is_on() {
        let main = ThreadDetail {
            compactions: vec![compaction("a", 50 * SECOND, 9, 1)],
            ..main_thread(vec![
                call("a", "Read", 0..SECOND),
                failed(call("b", "Bash", 50 * SECOND + 200..52 * SECOND)),
                call("c", "Read", 93 * SECOND..94 * SECOND),
            ])
        };
        let compaction = Some(Hit::Item(Item::Compaction {
            thread: 0,
            compaction: 0,
        }));
        with_artist(
            session(vec![main]),
            None,
            false,
            |_| {},
            |artist| {
                for (x, expected) in [
                    (497.5, compaction),
                    (499.5, compaction),
                    (500.5, compaction),
                    (502.5, of_main(1)),
                ] {
                    assert_eq!(at(&artist, x, 30.0), expected, "{x}");
                }
            },
        );
    }

    #[test]
    fn a_narrow_call_does_not_have_to_be_hit_exactly() {
        let calls = [0, 50, 100].map(|start| call("a", "Read", start * SECOND..start * SECOND + 1));
        with_artist(
            session(vec![main_thread(calls.to_vec())]),
            None,
            false,
            |_| {},
            |artist| {
                assert_eq!(at(&artist, 468.5, 30.0), of_main(1));
                assert_eq!(at(&artist, 472.5, 30.0), of_main(1));
                assert_eq!(at(&artist, 480.0, 30.0), Some(Hit::Item(Item::Thread(0))));
            },
        );
    }

    #[test]
    fn the_note_of_a_thread_out_of_sight_leads_to_it() {
        let detail = session(vec![
            main_thread(vec![call("a", "Read", 0..10 * HOUR)]),
            subagent("one", "Explore", vec![call("a", "Read", HOUR..HOUR + MINUTE)]),
            thread(ThreadId::Subagent("two".to_owned())),
        ]);
        with_artist(
            detail,
            None,
            false,
            |zoom| zoom.zoom(5.0, 0.5),
            |artist| {
                assert_eq!(at(&artist, 20.0, 76.0), Some(Hit::Item(Item::Thread(1))));
                assert_eq!(at(&artist, 400.0, 76.0), None);
                assert_eq!(at(&artist, 20.0, 108.0), None);
            },
        );
    }

    #[test]
    fn a_closed_group_is_hit_as_a_whole() {
        with_artist(
            many_subagents(),
            None,
            true,
            |_| {},
            |artist| {
                let lane = artist.lanes.at(80.0).unwrap();
                assert_eq!(lane.group(), Some(0));
                assert_eq!(at(&artist, 500.0, lane.top + 10.0), Some(Hit::ClosedGroup(0)));
            },
        );
    }

    proptest! {
        #[test]
        fn pointing_at_a_call_finds_one_that_is_there(
            times in prop::collection::vec((0..HOUR, prop_oneof![Just(0), 0..MINUTE], any::<bool>()), 1..80),
            factor in 1.0..100.0,
        ) {
            let calls = times.iter().map(|(start, length, has_failed)| {
                let made_up = call("a", "Read", *start..start + length);
                if *has_failed { failed(made_up) } else { made_up }
            });
            let detail = session(vec![main_thread(calls.collect())]);
            with_artist(detail, None, false, |zoom| zoom.zoom(factor, 0.5), |artist| {
                for wanted in 0..times.len() {
                    let item = Item::Call { thread: 0, call: wanted };
                    let (x, _) = artist.place_of(item).unwrap();
                    if x.start < 0.0 || x.end > 940.0 {
                        continue;
                    }
                    let Some(Hit::Item(found)) = at(&artist, x.start + 0.5, 30.0) else {
                        return Err(TestCaseError::fail(format!("nothing at {x:?}")));
                    };
                    let Item::Call { call: found_call, .. } = found else {
                        return Err(TestCaseError::fail(format!("{found:?} at {x:?}")));
                    };
                    let (around, _) = artist.place_of(found).unwrap();
                    prop_assert!(around.start <= x.start + 0.5 && around.end >= x.start + 0.5);
                    let outcome = |call: usize| artist.layout.call(0, call).unwrap().outcome;
                    if outcome(wanted) == Some(Outcome::Failed) {
                        prop_assert_eq!(outcome(found_call), Some(Outcome::Failed));
                    }
                }
                Ok(())
            })?;
        }
    }
}
