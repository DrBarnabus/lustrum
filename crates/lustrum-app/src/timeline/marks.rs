//! What a row of times looks like on a number of pixels.

use std::ops::Range;

use lustrum_model::Timestamp;

use super::zoom::Scale;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Spans {
    times: Vec<Range<Timestamp>>,
    latest_ends_so_far: Vec<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub pixels: Range<i32>,
    /// Empty for the rest of one that others began during.
    pub spans: Range<usize>,
    /// Set if every pixel belongs to the one that begins in it.
    pub only: Option<usize>,
}

const NARROWEST_TO_TELL_APART: usize = 4;

struct Marks {
    marks: Vec<Mark>,
    reach: i32,
}

impl Marks {
    fn add(&mut self, mark: Mark) {
        let start = mark.pixels.start;
        let is_covered = self.reach >= start;
        self.draw_rest_until(start - 1);
        self.reach = self.reach.max(mark.pixels.end);
        if let Some(last) = self.marks.last_mut().filter(|_| is_covered) {
            // Without this, many short ones in a row would look like a fence, whatever their times are.
            let is_dense = last.spans.len() > 1 && mark.pixels.len() < NARROWEST_TO_TELL_APART;
            let is_close = !last.spans.is_empty() && (last.pixels.start..start).len() < NARROWEST_TO_TELL_APART;
            if is_dense || is_close {
                last.pixels.end = last.pixels.end.max(mark.pixels.end);
                last.spans.end = mark.spans.end;
                last.only = None;
                return;
            }
            last.pixels.end = last.pixels.end.min(start - 1);
        }
        self.marks.push(mark);
    }

    fn draw_rest_until(&mut self, limit: i32) {
        let end = self.reach.min(limit);
        let Some(last) = self.marks.last_mut().filter(|last| last.pixels.end < end) else {
            return;
        };
        let rest = last.pixels.end + 1..end;
        let is_telling = last.only.is_some() && last.pixels.len() >= NARROWEST_TO_TELL_APART;
        if !is_telling && rest.len() < NARROWEST_TO_TELL_APART {
            last.pixels.end = end;
            last.only = None;
        } else if !rest.is_empty() {
            let spans = last.spans.end..last.spans.end;
            self.marks.push(Mark {
                pixels: rest,
                spans,
                only: None,
            });
        }
    }
}

impl Spans {
    pub fn new(times: impl IntoIterator<Item = Range<Timestamp>>) -> Self {
        let mut times: Vec<_> = times
            .into_iter()
            .map(|time| time.start..time.end.max(time.start))
            .collect();
        times.sort_by_key(|time| time.start);
        let latest_ends_so_far = times
            .iter()
            .scan(Timestamp::MIN, |latest, time| {
                *latest = time.end.max(*latest);
                Some(*latest)
            })
            .collect();
        Self {
            times,
            latest_ends_so_far,
        }
    }

    pub fn times(&self) -> &[Range<Timestamp>] {
        &self.times
    }

    /// Where several overlap, the last to begin is in front, as it is for [`Spans::at`].
    pub fn marks(&self, scale: &Scale, narrowest: i32) -> Vec<Mark> {
        let mut marks = Marks {
            marks: Vec::new(),
            reach: i32::MIN,
        };
        let mut index = self
            .latest_ends_so_far
            .partition_point(|end| scale.pixel_after(*end) <= -narrowest);
        while let Some(time) = self.times.get(index) {
            let start = scale.pixel(time.start);
            if start >= scale.width() {
                break;
            }
            let next = index + self.count_from(index, |later| scale.pixel(later.start) <= start);
            let end = self
                .latest_end_of(index..next)
                .map_or(start, |end| scale.pixel_after(end));
            marks.add(Mark {
                pixels: start..end.max(start + narrowest),
                spans: index..next,
                only: (next == index + 1).then_some(index),
            });
            index = next;
        }
        marks.draw_rest_until(i32::MAX);
        marks.marks
    }

    fn latest_end_of(&self, spans: Range<usize>) -> Option<Timestamp> {
        let latest = |span: usize| self.latest_ends_so_far.get(span).copied();
        let end = latest(spans.end.checked_sub(1)?)?;
        let before = spans.start.checked_sub(1).and_then(latest);
        if before.is_none_or(|before| before < end) {
            return Some(end);
        }
        self.times.get(spans)?.iter().map(|time| time.end).max()
    }

    pub fn at(&self, position: f64, scale: &Scale, narrowest: i32, reach: f64) -> Option<usize> {
        let mut nearest = None;
        let after = self
            .times
            .partition_point(|time| f64::from(scale.pixel(time.start)) <= position + reach);
        let candidates = self
            .times
            .iter()
            .zip(&self.latest_ends_so_far)
            .enumerate()
            .take(after)
            .rev();
        for (index, (time, latest_end)) in candidates {
            let furthest = |end: Timestamp, start: i32| f64::from(scale.pixel_after(end).max(start + narrowest));
            let start = scale.pixel(time.start);
            if furthest(*latest_end, start) < position - reach {
                break;
            }
            let distance = (f64::from(start) - position)
                .max(position - furthest(time.end, start))
                .max(0.0);
            if distance == 0.0 {
                return Some(index);
            }
            if distance <= reach && nearest.is_none_or(|(least, _)| distance < least) {
                nearest = Some((distance, index));
            }
        }
        nearest.map(|(_, index)| index)
    }

    fn count_from(&self, index: usize, is_wanted: impl Fn(&Range<Timestamp>) -> bool) -> usize {
        let rest = self.times.get(index..).unwrap_or_default();
        let mut reach = 1;
        while rest.get(reach).is_some_and(&is_wanted) {
            reach *= 2;
        }
        let within = rest.get(..rest.len().min(reach + 1)).unwrap_or_default();
        within.partition_point(is_wanted)
    }
}

#[cfg(test)]
#[expect(clippy::single_range_in_vec_init, reason = "ranges are what is compared")]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const NARROWEST: i32 = 2;

    fn marks(times: &[Range<Timestamp>], shown: Range<f64>, width: i32) -> Vec<Range<i32>> {
        let marks = Spans::new(times.to_vec()).marks(&Scale::new(&shown, width), NARROWEST);
        marks.into_iter().map(|mark| mark.pixels).collect()
    }

    #[test]
    fn neighbours_come_apart_when_zoomed_into() {
        let times = [0..10, 12..20, 20..30];
        assert_eq!(marks(&times, 0.0..1000.0, 100), [0..4]);
        assert_eq!(marks(&times, 0.0..100.0, 100), [0..10, 12..19, 20..30]);
    }

    #[test]
    fn a_call_during_a_longer_one_ends_where_it_ended() {
        let spans = Spans::new([0..100, 40..50]);
        let marks = spans.marks(&Scale::new(&(0.0..100.0), 100), NARROWEST);
        let marks: Vec<_> = marks.into_iter().map(|mark| (mark.pixels, mark.only)).collect();
        assert_eq!(marks, [(0..39, Some(0)), (40..50, Some(1)), (51..100, None)]);
    }

    #[test]
    fn the_rest_of_a_long_call_and_a_short_one_stand_alone_only_where_they_can_be_told_apart() {
        type Drawn = &'static [(Range<i32>, Option<usize>)];
        let cases: [(&[Range<Timestamp>], Drawn); 12] = [
            // Behind a single call that is wide enough to be told apart, however little is left.
            (&[0..53, 40..50], &[(0..39, Some(0)), (40..50, Some(1)), (51..53, None)]),
            (&[0..47, 40..44], &[(0..39, Some(0)), (40..44, Some(1)), (45..47, None)]),
            // Behind a narrower one, only if the rest is wide enough itself.
            (&[0..47, 40..43], &[(0..39, Some(0)), (40..47, None)]),
            (&[0..48, 40..43], &[(0..39, Some(0)), (40..43, Some(1)), (44..48, None)]),
            // Two that began together are no single call, however wide.
            (&[0..53, 40..50, 40..45], &[(0..39, Some(0)), (40..53, None)]),
            // The next call ends the rest one pixel before itself, and that pixel doesn't count.
            (
                &[0..100, 40..43, 48..58],
                &[(0..39, Some(0)), (40..47, None), (48..58, Some(2)), (59..100, None)],
            ),
            (
                &[0..100, 40..43, 49..59],
                &[
                    (0..39, Some(0)),
                    (40..43, Some(1)),
                    (44..48, None),
                    (49..59, Some(2)),
                    (60..100, None),
                ],
            ),
            // A call is joined to the one before if that one began too close to be told apart.
            (&[0..100, 3..13], &[(0..100, None)]),
            (&[0..100, 4..14], &[(0..3, Some(0)), (4..14, Some(1)), (15..100, None)]),
            // After several that are drawn as one, a narrow call joins them and a wider one doesn't.
            (&[10..20, 10..20, 18..21], &[(10..21, None)]),
            (&[10..20, 10..20, 18..22], &[(10..17, None), (18..22, Some(2))]),
            // Those that begin on one pixel are judged together.
            (&[10..20, 10..20, 18..19, 18..40], &[(10..17, None), (18..40, None)]),
        ];
        for (times, expected) in cases {
            let spans = Spans::new(times.to_vec());
            let drawn = spans.marks(&Scale::new(&(0.0..100.0), 100), NARROWEST);
            let drawn: Vec<_> = drawn.into_iter().map(|mark| (mark.pixels, mark.only)).collect();
            assert_eq!(drawn, expected, "{times:?}");
        }
    }

    #[test]
    fn many_short_ones_during_a_long_one_are_not_a_fence() {
        let short = (0..30).map(|number| 10 + number * 3..10 + number * 3);
        let times: Vec<_> = [0..200].into_iter().chain(short).collect();
        assert_eq!(marks(&times, 0.0..200.0, 200), [0..9, 10..99, 100..200]);
    }

    #[test]
    fn many_short_ones_in_a_row_are_a_single_mark() {
        let mut times: Vec<_> = (0..50).map(|number| number..number).collect();
        assert_eq!(marks(&times, 0.0..100.0, 100), [0..51]);
        times.push(50..90);
        assert_eq!(marks(&times, 0.0..100.0, 100), [0..49, 50..90]);
    }

    #[test]
    fn what_began_before_or_ends_after_what_is_shown_reaches_the_edge() {
        let marks = marks(&[0..500, 10..20, 700..5000], 100.0..1000.0, 90);
        assert!(marks[0].start <= 0);
        assert_eq!(marks[0].end, 40);
        assert_eq!(marks[1].start, 60);
        assert!(marks[1].end >= 90);
    }

    #[test]
    fn only_a_long_call_is_found_among_the_many_before() {
        let mut times = vec![0..1_000_000];
        times.extend((1..1000).map(|start| start..start + 1));
        let spans = Spans::new(times);
        let scale = Scale::new(&(500_000.0..501_000.0), 100);
        assert_eq!(spans.marks(&scale, NARROWEST).len(), 1);
        assert_eq!(spans.at(50.0, &scale, NARROWEST, 0.0), Some(0));
    }

    #[test]
    fn the_last_to_start_is_the_one_under_the_pointer() {
        let spans = Spans::new([0..100, 40..50, 200..200]);
        let scale = Scale::new(&(0.0..300.0), 300);
        for (position, reach, expected) in [
            (10.0, 0.0, Some(0)),
            (45.0, 0.0, Some(1)),
            (60.0, 0.0, Some(0)),
            (103.0, 2.0, None),
            (103.0, 3.0, Some(0)),
            (201.0, 0.0, Some(2)),
            (197.0, 3.0, Some(2)),
            (290.0, 3.0, None),
        ] {
            let found = spans.at(position, &scale, NARROWEST, reach);
            assert_eq!(found, expected, "{position} with {reach}");
        }
    }

    #[test]
    fn beside_two_calls_the_nearer_one_is_found_and_the_later_one_between_them() {
        let spans = Spans::new([0..10, 20..30]);
        let scale = Scale::new(&(0.0..100.0), 100);
        for (position, expected) in [(13.0, 0), (15.0, 1), (17.0, 1)] {
            assert_eq!(spans.at(position, &scale, NARROWEST, 8.0), Some(expected), "{position}");
        }
    }

    fn some_times() -> impl Strategy<Value = Vec<Range<Timestamp>>> {
        let time = (0..5000_i64, prop_oneof![Just(0), 0..20_i64, 0..3000_i64]);
        prop::collection::vec(time.prop_map(|(start, length)| start..start + length), 0..200)
    }

    proptest! {
        #[test]
        fn marks_cover_exactly_what_happened_and_never_overlap(
            times in some_times(),
            start in 0.0..4000.0,
            length in 1.0..5000.0,
            width in 1..400,
        ) {
            let spans = Spans::new(times);
            let scale = Scale::new(&(start..start + length), width);
            let marks = spans.marks(&scale, NARROWEST);
            prop_assert!(marks.len() <= (width + NARROWEST + MARGIN) as usize);
            for pair in marks.windows(2) {
                prop_assert!(pair[0].pixels.end < pair[1].pixels.start, "{pair:?}");
            }

            let mut expected = vec![false; width as usize];
            for time in spans.times() {
                let first = scale.pixel(time.start);
                let end = scale.pixel_after(time.end).max(first + NARROWEST);
                for pixel in first.max(0)..end.min(width) {
                    expected[pixel as usize] = true;
                }
            }
            for (pixel, expected) in (0..width).zip(expected) {
                let is_drawn = marks.iter().any(|mark| mark.pixels.contains(&pixel));
                let is_between = marks
                    .iter()
                    .any(|mark| mark.pixels.start == pixel + 1 || mark.pixels.end == pixel);
                prop_assert!(is_drawn == expected || (is_between && expected), "{pixel}: {marks:?}");
            }
        }

        #[test]
        fn whatever_is_drawn_can_be_found(times in some_times(), length in 1.0..5000.0, width in 1..400) {
            let spans = Spans::new(times);
            let scale = Scale::new(&(0.0..length), width);
            for mark in spans.marks(&scale, NARROWEST) {
                for pixel in mark.pixels.start..mark.pixels.end.min(width) {
                    let found = spans.at(f64::from(pixel) + 0.5, &scale, NARROWEST, 0.0);
                    prop_assert!(found.is_some(), "{pixel} in {mark:?}");
                    prop_assert!(mark.only.is_none() || found == mark.only, "{found:?} at {pixel} in {mark:?}");
                }
            }
        }

        #[test]
        fn every_time_that_is_shown_begins_in_one_mark(times in some_times(), length in 1.0..5000.0) {
            let spans = Spans::new(times);
            let scale = Scale::new(&(0.0..length), 300);
            let marks = spans.marks(&scale, NARROWEST);
            let begun: Vec<_> = marks.iter().flat_map(|mark| mark.spans.clone()).collect();
            let shown = spans.times().iter().filter(|time| scale.pixel(time.start) < 300).count();
            prop_assert_eq!(begun, (0..shown).collect::<Vec<_>>());
        }
    }

    const MARGIN: i32 = 100;
}
