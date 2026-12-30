//! Where the bars of a chart are from left to right, in physical pixels.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bands {
    room: Range<i32>,
    count: usize,
    bar_width: i32,
}

impl Bands {
    pub fn new(room: Range<i32>, count: usize, share: f32, widest: i32) -> Self {
        let distance = room.len() as f32 / count.max(1) as f32;
        // Below that, neighbours would touch.
        let most = (distance.floor() as i32 - 1).clamp(1, widest.max(1));
        Self {
            room,
            count,
            bar_width: ((distance * share).round() as i32).clamp(1, most),
        }
    }

    pub fn distance(&self) -> f32 {
        self.room.len() as f32 / self.count.max(1) as f32
    }

    pub fn slot(&self, bar: usize) -> Range<i32> {
        let edge = |bar: usize| {
            let share = bar as i64 * self.room.len() as i64 / self.count.max(1) as i64;
            self.room.start + share as i32
        };
        edge(bar)..edge(bar + 1)
    }

    pub fn bar(&self, bar: usize) -> Range<i32> {
        let start = (bar as f32 + 0.5) * self.distance() - self.bar_width as f32 / 2.0;
        // A half would be rounded up for some and down for others.
        let start = self.room.start + (start + 0.001).round() as i32;
        // Rounding can lead a pixel too far if a bar has less than two.
        let slot = self.slot(bar);
        let start = start.min(slot.end - self.bar_width).max(slot.start);
        start..start + self.bar_width
    }

    /// How far from the left edge so many bars end, with the room around them. That can be a part of one.
    pub fn position(&self, bars: f32) -> f32 {
        self.room.start as f32 + bars * self.distance()
    }

    pub fn middle(&self, bar: usize) -> f32 {
        let bar = self.bar(bar);
        (bar.start + bar.end) as f32 / 2.0
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn bars_are_in_the_middle_of_equal_parts() {
        let cost = Bands::new(40..1144, 30, 0.6, 40);
        assert_eq!((cost.bar(0), cost.bar(29)), (47..69, 1115..1137));
        let sessions = Bands::new(20..496, 30, 0.7, 40);
        assert_eq!((sessions.bar(0), sessions.bar(1)), (22..33, 38..49));
    }

    #[test]
    fn a_single_bar_is_not_wider_than_others() {
        let bands = Bands::new(40..1144, 1, 0.6, 40);
        assert_eq!(bands.bar(0), 572..612);
        assert_eq!(bands.slot(0), 40..1144);
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn bars_never_overlap_and_stay_inside(count in 1_usize..=120, width in 120_i32..4000, share in 0.3_f32..1.0) {
            let bands = Bands::new(10..10 + width, count, share, 40);
            let mut last = 10;
            for bar in 0..count {
                let pixels = bands.bar(bar);
                prop_assert!(pixels.start >= last, "{} at {:?}", bar, pixels);
                prop_assert!(!pixels.is_empty());
                last = pixels.end;
                let slot = bands.slot(bar);
                prop_assert!(!slot.is_empty());
                prop_assert!(slot.start <= pixels.start && slot.end >= pixels.end);
                if bar > 0 {
                    prop_assert_eq!(bands.slot(bar - 1).end, slot.start);
                }
            }
            prop_assert!(last <= 10 + width);
            prop_assert_eq!(bands.slot(count - 1).end, 10 + width);
        }
    }

    #[test]
    fn a_bar_is_always_in_its_own_slot() {
        for count in 1..=120 {
            for width in count..=600 {
                let bands = Bands::new(40..40 + width, count as usize, 0.64, 24);
                for bar in 0..count as usize {
                    let (slot, bar) = (bands.slot(bar), bands.bar(bar));
                    assert!(slot.start <= bar.start && bar.end <= slot.end, "{bar:?} in {slot:?}");
                }
            }
        }
    }
}
