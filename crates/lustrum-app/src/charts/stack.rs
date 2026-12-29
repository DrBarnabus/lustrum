use std::ops::Range;

/// The pixels of each part, from the foot up. Every part has at least one, so a bar with less room than that grows.
/// `costs` are all above zero.
pub fn stack(costs: &[u64], height: i32, gap: i32, least: i32) -> Vec<Range<i32>> {
    let Some(above) = costs.len().checked_sub(1) else {
        return Vec::new();
    };
    let above = above as i32;
    let room = |gap: i32, least: i32| above * gap + (above + 1) * least;
    let (gap, least) = [(gap, least), (gap.min(1), least), (0, least)]
        .into_iter()
        .find(|(gap, least)| room(*gap, *least) <= height)
        .unwrap_or((0, 1));
    let height = height.max(room(gap, least));

    let least_of = |part: usize| f64::from(if part as i32 == above { least } else { least + gap });
    let mut heights: Vec<Option<f64>> = vec![None; costs.len()];
    let (height_left, cost_left) = loop {
        let taken: f64 = heights.iter().flatten().sum();
        let costs_left = costs.iter().zip(&heights).filter(|(_, taken)| taken.is_none());
        let height_left = f64::from(height) - taken;
        let cost_left: f64 = costs_left.map(|(cost, _)| *cost as f64).sum();
        let mut is_settled = true;
        for (part, (cost, taken)) in costs.iter().zip(&mut heights).enumerate() {
            if taken.is_none() && *cost as f64 / cost_left * height_left < least_of(part) {
                *taken = Some(least_of(part));
                is_settled = false;
            }
        }
        if is_settled {
            break (height_left, cost_left);
        }
    };

    let mut end = 0.0_f64;
    let parts = costs.iter().zip(heights).enumerate().map(|(part, (cost, taken))| {
        let start = end;
        end += taken.unwrap_or_else(|| *cost as f64 / cost_left * height_left);
        let gap = if part as i32 == above { 0 } else { gap };
        start.round() as i32..end.round() as i32 - gap
    });
    parts.collect()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn parts_end_where_their_amounts_do() {
        assert_eq!(stack(&[50, 30, 20], 100, 2, 1), [0..48, 50..78, 80..100]);
        assert_eq!(stack(&[7], 100, 2, 1).first(), Some(&(0..100)));
        assert_eq!(stack(&[], 100, 2, 1), []);
    }

    #[test]
    fn a_tiny_part_stays_visible_beside_a_huge_one() {
        assert_eq!(stack(&[1, 1_000_000_000], 160, 2, 1), [0..1, 3..160]);
        assert_eq!(stack(&[1_000_000_000, 1], 160, 2, 1), [0..157, 159..160]);
    }

    #[test]
    fn a_low_bar_gives_up_its_gaps_and_then_grows() {
        assert_eq!(stack(&[1, 1, 1], 7, 2, 1), [0..1, 3..4, 6..7]);
        assert_eq!(stack(&[1, 1, 1], 5, 2, 1), [0..1, 2..3, 4..5]);
        assert_eq!(stack(&[1, 1, 1], 3, 2, 1), [0..1, 1..2, 2..3]);
        assert_eq!(stack(&[1, 1, 1], 1, 2, 1), [0..1, 1..2, 2..3]);
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn every_part_is_visible_and_none_overlap(
            costs in prop::collection::vec(prop_oneof![1_u64..100, 1_u64..], 1..9),
            height in 1_i32..400,
            gap in 0_i32..5,
            least in 1_i32..4,
        ) {
            let parts = stack(&costs, height, gap, least);
            prop_assert_eq!(parts.len(), costs.len());
            prop_assert_eq!(parts[0].start, 0);
            prop_assert_eq!(parts.last().unwrap().end, height.max(costs.len() as i32));
            for part in &parts {
                prop_assert!(!part.is_empty(), "{:?}", parts);
            }
            for pair in parts.windows(2) {
                prop_assert!(pair[0].end <= pair[1].start, "{:?}", parts);
            }
        }

        #[test]
        fn a_part_that_costs_more_is_not_lower(costs in prop::collection::vec(1_u64.., 2..9), height in 40_i32..400) {
            let parts = stack(&costs, height, 0, 1);
            for (one, cost) in parts.iter().zip(&costs) {
                for (other, other_cost) in parts.iter().zip(&costs) {
                    prop_assert!(cost < other_cost || one.len() + 1 >= other.len(), "{:?}", parts);
                }
            }
        }
    }
}
