use std::ops::Range;

use lustrum_model::Timestamp;

use super::{
    lanes::Lanes,
    layout::{Item, Layout},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InTime {
    Before,
    After,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Across {
    Up,
    Down,
}

pub fn beside(layout: &Layout, lanes: &Lanes, item: Item, direction: InTime) -> Option<Item> {
    match item {
        Item::Thread(thread) => thread_beside(layout, lanes, thread, direction).map(Item::Thread),
        Item::Moment { thread, at, .. } => {
            let moments = layout.thread(thread)?.moments();
            let place = match direction {
                InTime::Before => moments.partition_point(|(other, _)| *other < at).checked_sub(1)?,
                InTime::After => moments.partition_point(|(other, _)| *other <= at),
            };
            moments.get(place).map(|(_, item)| *item)
        }
        Item::Call { thread, .. } | Item::Compaction { thread, .. } => {
            let moments = layout.thread(thread)?.moments();
            let place = place_of(moments, layout.time_of(item)?.start, item)?;
            next(moments, place, direction).map(|(_, item)| *item)
        }
    }
}

fn thread_beside(layout: &Layout, lanes: &Lanes, thread: usize, direction: InTime) -> Option<usize> {
    let group = layout.group_of(thread).filter(|_| lanes.is_grouped());
    if let Some(group) = group {
        let threads = &layout.group(group)?.threads;
        let place = threads.iter().position(|other| *other == thread)?;
        return next(threads, place, direction).copied();
    }
    match direction {
        InTime::Before => thread.checked_sub(1),
        InTime::After => Some(thread + 1),
    }
    .filter(|thread| *thread < layout.threads().len())
}

fn next<T>(list: &[T], place: usize, direction: InTime) -> Option<&T> {
    match direction {
        InTime::Before => list.get(place.checked_sub(1)?),
        InTime::After => list.get(place + 1),
    }
}

fn place_of(moments: &[(Timestamp, Item)], at: Timestamp, item: Item) -> Option<usize> {
    let first = moments.partition_point(|(other, _)| *other < at);
    let within = moments.iter().skip(first).take_while(|(other, _)| *other == at);
    Some(first + within.map(|(_, item)| *item).position(|other| other == item)?)
}

pub fn across(layout: &Layout, lanes: &Lanes, item: Item, direction: Across) -> Option<Item> {
    let own = lanes.heights_of(layout, item.thread())?;
    let row = match direction {
        Across::Up => lanes.rows().rev().find(|row| row.top + row.height <= own.start),
        Across::Down => lanes.rows().find(|row| row.top >= own.end),
    }?;
    let at = layout.time_of(item).map_or(layout.time().start, |time| time.start);
    let is_thread = matches!(item, Item::Thread(_));
    let candidates = row.threads.iter().map(|thread| {
        let nearest = nearest(layout, *thread, at).filter(|_| !is_thread);
        nearest.unwrap_or(Item::Thread(*thread))
    });
    candidates.min_by_key(|item| {
        layout
            .time_of(*item)
            .map_or(i64::MAX, |time| (time.start - at).max(at - time.end).max(0))
    })
}

pub fn nearest(layout: &Layout, thread: usize, at: Timestamp) -> Option<Item> {
    let moments = layout.thread(thread)?.moments();
    let after = moments.partition_point(|(other, _)| *other < at);
    let candidates = after.checked_sub(1).into_iter().chain([after]);
    let candidates = candidates.filter_map(|place| moments.get(place));
    candidates
        .min_by_key(|(other, _)| (other - at).abs())
        .map(|(_, item)| *item)
}

pub fn first_shown(layout: &Layout, lanes: &Lanes, shown: &Range<f64>) -> Option<Item> {
    let mut threads = lanes.rows().flat_map(|row| row.threads);
    let first = threads.find_map(|thread| {
        let moments = layout.thread(*thread)?.moments();
        let place = moments.partition_point(|(at, _)| (*at as f64) < shown.start);
        moments.get(place).filter(|(at, _)| *at as f64 <= shown.end)
    });
    let any = || Some(Item::Thread(*lanes.rows().next()?.threads.first()?));
    first.map(|(_, item)| *item).or_else(any)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        super::{
            layout::Unlisted,
            made_up::{
                MINUTE, SECOND, afternoon, call, compaction, main_thread, many_subagents, session, subagent, thread,
            },
        },
        *,
    };
    use lustrum_model::{ThreadDetail, ThreadId};

    fn of(threads: Vec<ThreadDetail>) -> (Layout, Lanes) {
        let layout = Layout::new(Arc::new(session(threads)), None);
        let lanes = Lanes::new(&layout, false, |_| false);
        (layout, lanes)
    }

    fn walk(layout: &Layout, lanes: &Lanes, from: Item, direction: InTime) -> Vec<Item> {
        std::iter::successors(Some(from), |item| beside(layout, lanes, *item, direction)).collect()
    }

    #[test]
    fn every_call_and_compaction_is_passed_once_in_both_directions() {
        let main = ThreadDetail {
            compactions: vec![compaction("a", 5, 9, 1), compaction("b", 30, 9, 1)],
            ..main_thread(["1", "2", "3"].map(|id| call(id, "Read", 5..20)).to_vec())
        };
        let (layout, lanes) = of(vec![main]);
        let first = layout.threads()[0].moments()[0].1;
        let forwards = walk(&layout, &lanes, first, InTime::After);
        assert_eq!(forwards.len(), 5);

        let mut backwards = walk(&layout, &lanes, forwards[4], InTime::Before);
        backwards.reverse();
        assert_eq!(backwards, forwards);
    }

    #[test]
    fn beside_a_moment_are_the_calls_around_it() {
        let calls = vec![
            call("a", "Read", 10..11),
            call("b", "Read", 20..21),
            call("c", "Read", 30..31),
        ];
        let (layout, lanes) = of(vec![main_thread(calls)]);
        let moment = Item::Moment {
            thread: 0,
            at: 20,
            what: Unlisted::Message,
        };
        let found = [InTime::Before, InTime::After].map(|direction| beside(&layout, &lanes, moment, direction));
        assert_eq!(found, [0, 2].map(|call| Some(Item::Call { thread: 0, call })));
    }

    #[test]
    fn a_thread_leads_to_the_next_of_its_group() {
        let layout = Layout::new(Arc::new(many_subagents()), None);
        let grouped = Lanes::new(&layout, true, |_| true);
        let group = &layout.groups()[2];
        let walked = walk(&layout, &grouped, Item::Thread(group.threads[0]), InTime::After);
        assert_eq!(
            walked,
            group.threads.iter().copied().map(Item::Thread).collect::<Vec<_>>()
        );

        let alone = Lanes::new(&layout, false, |_| true);
        assert_eq!(
            walk(&layout, &alone, Item::Thread(0), InTime::After).len(),
            layout.threads().len()
        );
    }

    #[test]
    fn up_and_down_lead_to_what_is_nearest_in_time() {
        let calls = |starts: &[i64]| {
            let calls = starts
                .iter()
                .map(|start| call(start.to_string(), "Read", start * MINUTE..start * MINUTE + SECOND));
            calls.collect::<Vec<_>>()
        };
        let (layout, lanes) = of(vec![
            main_thread(calls(&[0, 10, 20])),
            subagent("one", "Explore", calls(&[8, 14, 19])),
            subagent("two", "Explore", calls(&[1, 2])),
            thread(ThreadId::Subagent("three".to_owned())),
        ]);
        let mut item = Item::Call { thread: 0, call: 1 };
        for expected in [
            Item::Call { thread: 1, call: 0 },
            Item::Call { thread: 2, call: 1 },
            Item::Thread(3),
        ] {
            item = across(&layout, &lanes, item, Across::Down).unwrap();
            assert_eq!(item, expected);
        }
        assert_eq!(across(&layout, &lanes, item, Across::Down), None);
        assert_eq!(across(&layout, &lanes, item, Across::Up), Some(Item::Thread(2)));
        assert_eq!(across(&layout, &lanes, Item::Thread(0), Across::Up), None);
    }

    #[test]
    fn closed_groups_are_passed_over() {
        let layout = Layout::new(Arc::new(many_subagents()), None);
        let lanes = Lanes::new(&layout, true, |group| group == 2);
        let below = across(&layout, &lanes, Item::Thread(0), Across::Down).unwrap();
        assert_eq!(layout.group_of(below.thread()), Some(2));
        assert_eq!(across(&layout, &lanes, below, Across::Up), Some(Item::Thread(0)));
    }

    #[test]
    fn the_keyboard_begins_with_what_is_shown() {
        let layout = Layout::new(Arc::new(afternoon()), None);
        let lanes = Lanes::new(&layout, false, |_| false);
        let time = layout.time().clone();
        let shown = (time.start + 30 * MINUTE) as f64..time.end as f64;
        let first = first_shown(&layout, &lanes, &shown).unwrap();
        assert_eq!(first.thread(), 0);
        assert!(layout.time_of(first).unwrap().start as f64 >= shown.start);

        let (empty, lanes) = of(vec![thread(ThreadId::Main)]);
        assert_eq!(first_shown(&empty, &lanes, &(0.0..1.0)), Some(Item::Thread(0)));
        let (nothing, lanes) = of(Vec::new());
        assert_eq!(first_shown(&nothing, &lanes, &(0.0..1.0)), None);
    }
}
