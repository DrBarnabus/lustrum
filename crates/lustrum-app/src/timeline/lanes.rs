use std::ops::Range;

use super::layout::Layout;

pub const MOST_WITH_OWN_LANE: usize = 12;

pub const MAIN_HEIGHT: f32 = 60.0;
pub const SUBAGENT_HEIGHT: f32 = 32.0;
const GROUPED_MAIN_HEIGHT: f32 = 54.0;
pub const GROUPED_ROW_HEIGHT: f32 = 18.0;
pub const LEAST_GROUP_HEIGHT: f32 = 58.0;
pub const GROUP_PADDING: f32 = 6.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub top: f32,
    pub height: f32,
    look: Look,
    pub content: Content,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Thread(usize),
    ClosedGroup(usize),
    OpenGroup { group: usize, rows: Vec<Vec<usize>> },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lanes {
    lanes: Vec<Lane>,
    is_grouped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub work: f32,
    pub call: f32,
    pub failure: f32,
    pub compaction: f32,
    pub has_names: bool,
}

impl Look {
    const MAIN: Self = Self {
        work: 42.0,
        call: 20.0,
        failure: 32.0,
        compaction: 52.0,
        has_names: true,
    };
    const GROUPED_MAIN: Self = Self {
        work: 36.0,
        call: 16.0,
        failure: 28.0,
        compaction: 46.0,
        has_names: true,
    };
    const SUBAGENT: Self = Self {
        work: 22.0,
        call: 10.0,
        failure: 18.0,
        compaction: 26.0,
        has_names: false,
    };
    const GROUPED: Self = Self {
        work: 14.0,
        call: 6.0,
        failure: 14.0,
        compaction: 14.0,
        has_names: false,
    };
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row<'a> {
    pub top: f32,
    pub height: f32,
    pub look: Look,
    pub threads: &'a [usize],
}

impl Row<'_> {
    pub fn middle(&self) -> f32 {
        self.top + self.height / 2.0
    }

    pub fn around_middle(&self, height: f32) -> Range<f32> {
        self.middle() - height / 2.0..self.middle() + height / 2.0
    }
}

impl Lane {
    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

impl Lanes {
    pub fn new(layout: &Layout, is_grouped: bool, is_open: impl Fn(usize) -> bool) -> Self {
        let (main_height, main_look) = if is_grouped {
            (GROUPED_MAIN_HEIGHT, Look::GROUPED_MAIN)
        } else {
            (MAIN_HEIGHT, Look::MAIN)
        };
        let main = layout.main_thread();
        let main = main.map(|main| (main_height, main_look, Content::Thread(main)));
        let mut lanes = Self {
            lanes: Vec::new(),
            is_grouped,
        };
        if is_grouped {
            let groups = (0..layout.groups().len()).map(|group| {
                if !is_open(group) {
                    return (LEAST_GROUP_HEIGHT, Look::GROUPED, Content::ClosedGroup(group));
                }
                let threads = layout.group(group).map_or(&[][..], |group| &group.threads);
                let rows = layout.packed(threads.iter().copied());
                let height = 2.0 * GROUP_PADDING + GROUPED_ROW_HEIGHT * rows.len() as f32;
                let content = Content::OpenGroup { group, rows };
                (height.max(LEAST_GROUP_HEIGHT), Look::GROUPED, content)
            });
            lanes.extend(main.into_iter().chain(groups));
        } else {
            let subagents = layout.subagents();
            let subagents = subagents.map(|subagent| (SUBAGENT_HEIGHT, Look::SUBAGENT, Content::Thread(subagent)));
            lanes.extend(main.into_iter().chain(subagents));
        }
        lanes
    }

    fn extend(&mut self, lanes: impl Iterator<Item = (f32, Look, Content)>) {
        for (height, look, content) in lanes {
            let top = self.height();
            self.lanes.push(Lane {
                top,
                height,
                look,
                content,
            });
        }
    }

    pub fn is_grouped(&self) -> bool {
        self.is_grouped
    }

    pub fn height(&self) -> f32 {
        self.lanes.last().map_or(0.0, Lane::bottom)
    }

    pub fn within(&self, heights: Range<f32>) -> &[Lane] {
        let first = self.lanes.partition_point(|lane| lane.bottom() <= heights.start);
        let end = self.lanes.partition_point(|lane| lane.top < heights.end);
        self.lanes.get(first..end).unwrap_or_default()
    }

    pub fn at(&self, height: f32) -> Option<&Lane> {
        let place = self.lanes.partition_point(|lane| lane.bottom() <= height);
        self.lanes.get(place).filter(|lane| lane.top <= height)
    }

    pub fn rows(&self) -> impl DoubleEndedIterator<Item = Row<'_>> {
        self.lanes.iter().flat_map(Lane::rows)
    }

    pub fn heights_of(&self, layout: &Layout, thread: usize) -> Option<Range<f32>> {
        let row = self.rows().find(|row| row.threads.contains(&thread));
        if let Some(row) = row {
            return Some(row.top..row.top + row.height);
        }
        let group = layout.group_of(thread)?;
        let lane = self.lanes.iter().find(|lane| lane.group() == Some(group))?;
        Some(lane.top..lane.bottom())
    }
}

impl Lane {
    pub fn group(&self) -> Option<usize> {
        match self.content {
            Content::Thread(_) => None,
            Content::ClosedGroup(group) | Content::OpenGroup { group, .. } => Some(group),
        }
    }

    pub fn rows(&self) -> impl DoubleEndedIterator<Item = Row<'_>> {
        let (alone, packed): (&[usize], &[Vec<usize>]) = match &self.content {
            Content::Thread(thread) => (std::slice::from_ref(thread), &[]),
            Content::ClosedGroup(_) => (&[], &[]),
            Content::OpenGroup { rows, .. } => (&[], rows),
        };
        let alone = (!alone.is_empty()).then_some(Row {
            top: self.top,
            height: self.height,
            look: self.look,
            threads: alone,
        });
        let packed = packed.iter().enumerate().map(|(place, threads)| Row {
            top: self.top + GROUP_PADDING + place as f32 * GROUPED_ROW_HEIGHT,
            height: GROUPED_ROW_HEIGHT,
            look: self.look,
            threads,
        });
        alone.into_iter().chain(packed)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        super::made_up::{afternoon, many_subagents, session, thread},
        *,
    };
    use lustrum_model::ThreadId;

    #[test]
    fn every_thread_has_its_own_lane_unless_they_are_grouped() {
        let layout = Layout::new(Arc::new(afternoon()), None);
        let lanes = Lanes::new(&layout, false, |_| false);
        let threads: Vec<_> = lanes.rows().map(|row| row.threads.to_vec()).collect();
        assert_eq!(threads, [[0], [1], [2], [3], [4], [5]]);
        assert_eq!(lanes.height(), MAIN_HEIGHT + 5.0 * SUBAGENT_HEIGHT);
        assert_eq!(lanes.heights_of(&layout, 2), Some(92.0..124.0));
    }

    #[test]
    fn an_open_group_has_rows_and_a_closed_one_stands_for_its_threads() {
        let layout = Layout::new(Arc::new(many_subagents()), None);
        let lanes = Lanes::new(&layout, true, |group| group == 1);
        let groups: Vec<_> = lanes.lanes.iter().map(Lane::group).collect();
        assert_eq!(groups, [None, Some(0), Some(1), Some(2), Some(3)]);

        let in_rows: usize = lanes.lanes[2].rows().map(|row| row.threads.len()).sum();
        assert_eq!(in_rows, layout.groups()[1].threads.len());
        assert_eq!(lanes.lanes[1].rows().count(), 0);
        let closed = layout.groups()[0].threads[0];
        assert_eq!(
            lanes.heights_of(&layout, closed),
            Some(lanes.lanes[1].top..lanes.lanes[1].bottom())
        );
    }

    #[test]
    fn lanes_touch_and_each_height_belongs_to_one() {
        let layout = Layout::new(Arc::new(many_subagents()), None);
        for is_grouped in [true, false] {
            let lanes = Lanes::new(&layout, is_grouped, |group| group % 2 == 0);
            for pair in lanes.lanes.windows(2) {
                assert_eq!(pair[0].bottom(), pair[1].top);
                assert_eq!(lanes.within(pair[0].top..pair[1].top), &pair[..1]);
            }
            for lane in &lanes.lanes {
                let rows: Vec<_> = lane.rows().collect();
                for pair in rows.windows(2) {
                    assert_eq!(pair[0].top + pair[0].height, pair[1].top);
                }
                if let Content::OpenGroup { .. } = lane.content {
                    assert_eq!(rows.first().map(|row| row.top), Some(lane.top + GROUP_PADDING));
                }
            }
            for row in lanes.rows() {
                let lane = lanes.at(row.middle()).unwrap();
                assert!(lane.top <= row.top && row.top + row.height <= lane.bottom());
                assert_eq!(
                    lanes.within(row.middle()..row.middle() + 0.1),
                    std::slice::from_ref(lane)
                );
            }
            assert_eq!(lanes.at(lanes.height()), None);
            assert_eq!(lanes.at(-1.0), None);
        }
    }

    #[test]
    fn a_session_without_threads_has_no_lanes() {
        for threads in [vec![], vec![thread(ThreadId::Main)]] {
            let count = threads.len();
            let layout = Layout::new(Arc::new(session(threads)), None);
            assert_eq!(Lanes::new(&layout, false, |_| false).lanes.len(), count);
        }
    }
}
