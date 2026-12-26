use std::{collections::HashMap, hash::Hash, ops::Range};

use lustrum_model::Timestamp;

pub fn length(range: &Range<Timestamp>) -> u64 {
    u64::try_from(range.end - range.start).unwrap_or(0)
}

pub fn lengths<K: Eq + Hash>(ranges: HashMap<K, Vec<Range<Timestamp>>>) -> HashMap<K, u64> {
    let ranges = ranges.into_iter();
    ranges
        .map(|(key, ranges)| (key, ranges.iter().map(length).sum()))
        .collect()
}

/// `None` if nothing of the range is within the other.
pub fn clipped(range: &Range<Timestamp>, within: &Range<Timestamp>) -> Option<Range<Timestamp>> {
    let clipped = range.start.max(within.start)..range.end.min(within.end);
    (!clipped.is_empty()).then_some(clipped)
}

/// Joins ranges that overlap or touch, so that no moment is in two of them.
fn united(mut ranges: Vec<Range<Timestamp>>) -> Vec<Range<Timestamp>> {
    ranges.sort_unstable_by_key(|range| range.start);
    ranges.dedup_by(|next, last| {
        let is_joined = next.start <= last.end;
        if is_joined {
            last.end = last.end.max(next.end);
        }
        is_joined
    });
    ranges
}

/// Only ranges with the same key are joined.
pub fn united_by_key<K: Eq + Hash>(
    ranges: impl Iterator<Item = (K, Range<Timestamp>)>,
) -> HashMap<K, Vec<Range<Timestamp>>> {
    let mut by_key: HashMap<K, Vec<_>> = HashMap::new();
    for (key, range) in ranges {
        by_key.entry(key).or_default().push(range);
    }
    by_key.into_iter().map(|(key, ranges)| (key, united(ranges))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_clipped_at_both_ends() {
        for (range, expected) in [
            (0..30, Some(10..20)),
            (0..15, Some(10..15)),
            (15..30, Some(15..20)),
            (12..18, Some(12..18)),
            (0..10, None),
            (20..30, None),
        ] {
            assert_eq!(clipped(&range, &(10..20)), expected, "{range:?}");
        }
    }

    #[test]
    fn ranges_that_overlap_or_touch_become_one() {
        for (ranges, expected) in [
            (vec![(0, 10), (10, 20)], vec![(0, 20)]),
            (vec![(15, 30), (0, 20)], vec![(0, 30)]),
            (vec![(0, 30), (5, 10), (25, 28)], vec![(0, 30)]),
            (vec![(11, 20), (0, 10)], vec![(0, 10), (11, 20)]),
            (Vec::new(), Vec::new()),
        ] {
            let united = united(ranges.iter().map(|&(start, end)| start..end).collect());
            let united: Vec<_> = united.into_iter().map(|range| (range.start, range.end)).collect();
            assert_eq!(united, expected, "{ranges:?}");
        }
    }

    #[test]
    fn an_overlap_counts_once_within_a_key_and_again_for_another() {
        let ranges = [("shop", 0..10), ("site", 5..15), ("shop", 5..20), ("site", 15..16)];
        let lengths = lengths(united_by_key(ranges.into_iter()));
        assert_eq!(lengths, HashMap::from([("shop", 20), ("site", 11)]));
    }
}
