//! Which rows the activity has, and what becomes of each when a newer state of the feed takes the place of the one on the
//! screen.

use std::{collections::HashSet, ops::Range};

use lustrum_model::{LiveEvent, LiveEventKind, LivePicture, ThreadId};
use similar::{Algorithm, DiffTag, capture_diff_slices};

/// What a row is about, whatever is known of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RowId {
    kind: Kind,
    thread: ThreadId,
    /// Empty for the start and the end of a thread.
    id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Kind {
    Turn,
    SubagentStarted,
    ToolCall,
    Compaction,
    SubagentEnded,
}

impl RowId {
    pub fn of(event: &LiveEvent) -> Self {
        let (kind, id) = match &event.event {
            LiveEventKind::Turn(turn) => (Kind::Turn, turn.id.as_str()),
            LiveEventKind::ToolCall(call) => (Kind::ToolCall, call.id.as_str()),
            LiveEventKind::Compaction(compaction) => (Kind::Compaction, compaction.id.as_str()),
            LiveEventKind::SubagentStarted { .. } => (Kind::SubagentStarted, ""),
            LiveEventKind::SubagentEnded { .. } => (Kind::SubagentEnded, ""),
        };
        Self {
            kind,
            thread: event.thread.clone(),
            id: id.to_owned(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Rows {
    events: Vec<LiveEvent>,
    ids: Vec<RowId>,
    /// Those that have come since the end was last in sight.
    unseen: HashSet<RowId>,
}

/// How the rows before become those of now: first `gone` is taken away, and then `added` is put in.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Renewal {
    /// Of the rows before, from the last to the first.
    pub gone: Vec<Range<usize>>,
    /// Of the rows now, from the first to the last.
    pub added: Vec<Range<usize>>,
    /// Where each of the rows before stands now, unless it has gone or moved.
    kept: Vec<Option<usize>>,
}

/// The row that has the place of one from before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heir {
    /// Beyond the last row if all that came after the one from before has gone too.
    pub at: usize,
    /// Where it stood itself, if it was there.
    pub was_at: Option<usize>,
}

impl Renewal {
    /// The next row that is still there takes the place of one that has gone.
    pub fn heir_of(&self, at: usize) -> Heir {
        let (before, from) = self.kept.split_at(at.min(self.kept.len()));
        let mut kept = from.iter().zip(at..);
        if let Some((at, was_at)) = kept.find_map(|(now, before)| Some(((*now)?, before))) {
            return Heir {
                at,
                was_at: Some(was_at),
            };
        }
        Heir {
            at: before.iter().flatten().next_back().map_or(0, |last| last + 1),
            was_at: None,
        }
    }
}

impl Rows {
    pub fn events(&self) -> &[LiveEvent] {
        &self.events
    }

    pub fn ids(&self) -> &[RowId] {
        &self.ids
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn position(&self, id: &RowId) -> Option<usize> {
        self.ids.iter().position(|other| other == id)
    }

    pub fn unseen(&self) -> usize {
        self.unseen.len()
    }

    /// Returns whether any row was unseen.
    pub fn see_all(&mut self) -> bool {
        let had_any = !self.unseen.is_empty();
        self.unseen.clear();
        had_any
    }

    /// Takes over a newer state of the same feed. Returns `None` if no row has come, gone or moved, and all that can have
    /// changed is what the rows say.
    pub fn renew(&mut self, events: &[LiveEvent], is_end_in_sight: bool) -> Option<Renewal> {
        if self.events == events {
            return None;
        }
        let ids: Vec<_> = events.iter().map(RowId::of).collect();
        let renewal = (self.ids != ids).then(|| renewal(&self.ids, &ids));
        if let Some(renewal) = &renewal {
            let before: HashSet<_> = self.ids.iter().collect();
            let forgotten_until = self.forgotten_until();
            let added = renewal.added.iter().cloned().flatten();
            let new: Vec<_> = added
                .filter_map(|at| Some((ids.get(at)?, events.get(at)?)))
                .filter(|(id, event)| {
                    !is_end_in_sight
                        && !before.contains(id)
                        && (forgotten_until.is_none() || event.began_at() > forgotten_until)
                })
                .map(|(id, _)| id.clone())
                .collect();
            let now: HashSet<_> = ids.iter().collect();
            self.unseen.retain(|id| now.contains(id));
            self.unseen.extend(new);
        }
        self.events = events.to_vec();
        self.ids = ids;
        renewal
    }

    /// A full feed has only forgotten what happened before anything that is still in it. So whatever began by then isn't
    /// new when it turns up, but has come back.
    fn forgotten_until(&self) -> Option<i64> {
        let is_full = self.events.len() >= LivePicture::MOST_EVENTS;
        self.events
            .iter()
            .filter(|_| is_full)
            .filter_map(LiveEvent::latest_at)
            .min()
    }
}

fn renewal(before: &[RowId], now: &[RowId]) -> Renewal {
    let mut renewal = Renewal {
        kept: vec![None; before.len()],
        ..Renewal::default()
    };
    for operation in capture_diff_slices(Algorithm::Myers, before, now) {
        let (tag, gone, added) = operation.as_tag_tuple();
        if tag == DiffTag::Equal {
            for (place, at) in renewal.kept.iter_mut().skip(gone.start).zip(added) {
                *place = Some(at);
            }
            continue;
        }
        renewal.gone.extend((!gone.is_empty()).then_some(gone));
        renewal.added.extend((!added.is_empty()).then_some(added));
    }
    renewal.gone.reverse();
    renewal
}

#[cfg(test)]
mod tests {
    use lustrum_model::Timestamp;
    use proptest::prelude::*;

    use super::{super::super::testing::*, *};

    /// Does with a list of names what a list on the screen does with its rows.
    fn applied(renewal: &Renewal, before: &[RowId], now: &[RowId]) -> Vec<RowId> {
        let mut rows = before.to_vec();
        for gone in &renewal.gone {
            rows.drain(gone.clone());
        }
        for added in &renewal.added {
            rows.splice(added.start..added.start, now[added.clone()].iter().cloned());
        }
        rows
    }

    fn with(events: &[LiveEvent]) -> Rows {
        let mut rows = Rows::default();
        rows.renew(events, true);
        rows
    }

    #[test]
    fn a_row_that_changes_stays_where_it_is() {
        let mut rows = with(&[call("a", 1, None), call("b", 2, None)]);
        let ended = [call("a", 1, Some(5)), call("b", 2, None)];
        assert_eq!(rows.renew(&ended, false), None);
        assert_eq!((rows.events(), rows.unseen()), (ended.as_slice(), 0));

        // Its exact start is only known once it has ended.
        let exact = [call("a", 1, Some(5)), call("b", 3, Some(9))];
        assert_eq!(rows.renew(&exact, false), None);
    }

    #[test]
    fn rows_that_come_above_the_end_count_as_new_and_move_nothing() {
        let mut rows = with(&[call("a", 1, None), call("d", 4, None)]);
        let now = [
            call("a", 1, None),
            call("b", 2, None),
            call("c", 3, None),
            call("d", 4, None),
        ];
        let renewal = rows.renew(&now, false).unwrap();
        assert!(renewal.gone.is_empty());
        assert_eq!(renewal.added.iter().cloned().flatten().collect::<Vec<_>>(), [1, 2]);
        let heir = |at| (renewal.heir_of(at).at, renewal.heir_of(at).was_at);
        assert_eq!((heir(0), heir(1)), ((0, Some(0)), (3, Some(1))));
        assert_eq!(rows.unseen(), 2);
        assert!(rows.see_all());
        assert_eq!(rows.unseen(), 0);
    }

    #[test]
    fn nothing_is_new_while_the_end_is_in_sight() {
        let mut rows = with(&[call("a", 1, None)]);
        rows.renew(&[call("a", 1, None), call("b", 2, None)], true);
        assert_eq!(rows.unseen(), 0);
    }

    #[test]
    fn the_next_row_takes_the_place_of_one_that_goes() {
        let before = [
            call("a", 1, None),
            call("b", 2, None),
            call("c", 3, None),
            call("d", 4, None),
        ];
        let heir = |now: &[LiveEvent], at| {
            let heir = with(&before).renew(now, false).unwrap().heir_of(at);
            (heir.at, heir.was_at)
        };
        assert_eq!(heir(&[before[2].clone(), before[3].clone()], 0), (0, Some(2)));
        assert_eq!(heir(&[before[0].clone(), before[3].clone()], 1), (1, Some(3)));
        // What came in between stands above what is being read.
        let between = [before[0].clone(), call("new", 3, None), before[3].clone()];
        assert_eq!(heir(&between, 2), (2, Some(3)));
        // The end takes the place if nothing that came later is left.
        assert_eq!(heir(&before[..2], 3), (2, None));
        // With another feed altogether, reading begins at its start.
        assert_eq!(heir(&[call("x", 7, None), call("y", 8, None)], 2), (0, None));
        assert_eq!(heir(&before[..2], 99), (2, None));
    }

    #[test]
    fn a_row_that_moves_is_neither_new_nor_what_is_being_read() {
        let mut rows = with(&[call("a", 1, None), call("b", 2, None), call("c", 3, None)]);
        let now = [call("b", 2, None), call("c", 3, None), call("a", 9, None)];
        let renewal = rows.renew(&now, false).unwrap();
        assert_eq!(rows.unseen(), 0);
        assert_eq!(renewal.heir_of(0), Heir { at: 0, was_at: Some(1) });
        assert_eq!(rows.position(&RowId::of(&now[2])), Some(2));
    }

    #[test]
    fn what_a_full_feed_had_forgotten_is_not_new_when_it_comes_back() {
        let most = LivePicture::MOST_EVENTS as Timestamp;
        let full: Vec<_> = (0..most).map(|at| call(&at.to_string(), at + 10, None)).collect();
        let now = |began_at| {
            let mut now = full.clone();
            now[0] = call("from before", began_at, Some(5000));
            now[1] = call("new", 4000, None);
            now.sort_by_key(LiveEvent::began_at);
            now
        };
        // One from the same time as the earliest that is left can have been forgotten too.
        for began_at in [5, 10] {
            let mut rows = with(&full);
            rows.renew(&now(began_at), false);
            assert_eq!(rows.unseen(), 1, "{began_at}");
        }
        // While there was room, nothing had been forgotten.
        let mut rows = with(&full[1..]);
        rows.renew(&now(5), false);
        assert_eq!(rows.unseen(), 2);
    }

    #[test]
    fn one_unseen_that_goes_does_not_count_any_more() {
        let mut rows = with(&[call("a", 1, None)]);
        rows.renew(&[call("a", 1, None), ended("pear", 5)], false);
        assert_eq!(rows.unseen(), 1);
        rows.renew(&[call("a", 1, None)], false);
        assert_eq!(rows.unseen(), 0);
    }

    #[test]
    fn events_of_one_thing_and_no_others_have_the_same_id() {
        let events = [
            turn("a", 1, 2),
            call("a", 1, None),
            of_subagent("pear", call("a", 1, None)),
            started("pear", 1),
            started("plum", 1),
            ended("pear", 3),
            compaction("a", 1),
        ];
        for (at, one) in events.iter().enumerate() {
            for (other_at, other) in events.iter().enumerate() {
                let is_same = RowId::of(one) == RowId::of(other);
                assert_eq!(is_same, at == other_at, "{one:?} and {other:?}");
                assert_eq!(is_same, one.is_same(other));
            }
        }
        assert_eq!(RowId::of(&ended("pear", 3)), RowId::of(&ended("pear", 9)));
    }

    /// Feeds as the picture of the running sessions has them, with events that come, change, move, go and come back.
    fn feeds() -> impl Strategy<Value = Vec<Vec<LiveEvent>>> {
        let event = (0..40_u8, 0..30_i64, proptest::option::of(0..30_i64));
        let events = proptest::collection::vec(event, 0..30).prop_map(|events| {
            let mut picture: Vec<LiveEvent> = Vec::new();
            for (id, started_at, took) in events {
                let new = call(&id.to_string(), started_at, took.map(|took| started_at + took));
                picture.retain(|old| !old.is_same(&new));
                picture.push(new);
            }
            LivePicture::feed_of(picture)
        });
        proptest::collection::vec(events, 2..8)
    }

    fn longest_common_subsequence(one: &[RowId], other: &[RowId]) -> usize {
        let mut lengths = vec![0; other.len() + 1];
        for id in one {
            let mut diagonal = 0;
            for (at, with) in other.iter().enumerate() {
                let above = lengths[at + 1];
                lengths[at + 1] = if id == with {
                    diagonal + 1
                } else {
                    above.max(lengths[at])
                };
                diagonal = above;
            }
        }
        lengths[other.len()]
    }

    proptest! {
        #[test]
        fn the_rows_on_the_screen_are_always_those_of_the_feed(feeds in feeds(), top in 0..30_usize) {
            let mut rows = Rows::default();
            for feed in feeds {
                let before = rows.ids().to_vec();
                let unseen = rows.unseen.clone();
                let renewal = rows.renew(&feed, false).unwrap_or_else(|| renewal(&before, &before));
                let now: Vec<_> = feed.iter().map(RowId::of).collect();
                prop_assert_eq!(rows.ids(), now.as_slice());
                prop_assert_eq!(rows.events(), feed.as_slice());
                prop_assert_eq!(applied(&renewal, &before, &now), now.clone());

                let kept = renewal.kept.iter().flatten().count();
                prop_assert_eq!(kept, longest_common_subsequence(&before, &now));

                let heir = renewal.heir_of(top);
                prop_assert!(heir.at <= now.len());
                if let Some(was_at) = heir.was_at {
                    prop_assert!(was_at >= top);
                    prop_assert_eq!(&now[heir.at], &before[was_at]);
                }
                // Whatever stayed is on the same side of what is being read as before.
                let (above, below) = renewal.kept.split_at(top.min(before.len()));
                prop_assert!(above.iter().flatten().all(|at| *at < heir.at));
                prop_assert!(below.iter().flatten().all(|at| *at >= heir.at));

                let expected: HashSet<_> = now
                    .iter()
                    .filter(|id| unseen.contains(id) || !before.contains(id))
                    .cloned()
                    .collect();
                prop_assert_eq!(&rows.unseen, &expected);
            }
        }
    }
}
