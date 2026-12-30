#[cfg(test)]
mod tests;

use std::{borrow::Cow, collections::HashMap};

use jiff::tz::TimeZone;
use lustrum_format::{count, exact_count, one_line};
use lustrum_model::{SessionKey, ThreadId, Timestamp};

use super::{
    UnknownTimeZone,
    bands::Bands,
    calendar::Calendar,
    details::Details,
    picture::{Area, Canvas, Grid, Picture, Place},
    scale::Scale,
    trend::{self, Margins, TimeFrame},
    view::{Direction, Figure},
    zone_of,
};
use crate::{
    timeline::{Selection, type_name},
    ui::drawing::Shape,
    wording::UNTITLED,
};

pub(super) const FILLED: f32 = 8.0;
pub(super) const HOLLOW: f32 = 9.0;
pub(super) const WIDTH_OF_HOLLOW: f32 = 1.6;
const REACH: f32 = 12.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compaction {
    pub session: SessionKey,
    pub session_title: Option<String>,
    pub thread: ThreadId,
    pub subagent_type: Option<String>,
    pub id: String,
    pub occurred_at: Timestamp,
    pub tokens_before: Option<u64>,
    pub tokens_after: Option<u64>,
    pub triggered_by: Option<String>,
}

/// Where a click on a compaction leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InSession {
    pub session: SessionKey,
    pub at: Selection,
}

/// Each compaction at the size of its context before it: filled for the main thread, hollow for a subagent.
#[derive(Debug, Clone)]
pub struct CompactionsOverTime {
    calendar: Calendar,
    zone: TimeZone,
    /// Those whose size is known, in the order of time.
    dots: Vec<Dot>,
    places: HashMap<Identity, usize>,
    total: u64,
    without_size: usize,
    scale: Scale,
}

#[derive(Debug, Clone)]
struct Dot {
    compaction: Compaction,
    tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Identity {
    session: SessionKey,
    thread: ThreadId,
    id: String,
}

impl Identity {
    fn of(compaction: &Compaction) -> Self {
        Self {
            session: compaction.session.clone(),
            thread: compaction.thread.clone(),
            id: compaction.id.clone(),
        }
    }
}

impl CompactionsOverTime {
    /// `starts` are those of all buckets of the answer. `total` also counts the compactions that aren't among the latest
    /// ones in `compactions`.
    pub fn new(
        frame: &TimeFrame,
        starts: impl IntoIterator<Item = Timestamp>,
        total: u64,
        compactions: Vec<Compaction>,
    ) -> Result<Self, UnknownTimeZone> {
        let starts: Vec<_> = starts.into_iter().collect();
        let listed = compactions.len();
        let dots = compactions.into_iter().filter_map(|compaction| {
            Some(Dot {
                tokens: compaction.tokens_before?,
                compaction,
            })
        });
        let mut dots: Vec<_> = dots.collect();
        dots.sort_by_cached_key(|dot| (dot.compaction.occurred_at, Identity::of(&dot.compaction)));
        let places = dots.iter().enumerate();
        Ok(Self {
            calendar: frame.calendar(&starts)?,
            zone: zone_of(&frame.filter)?,
            places: places
                .map(|(place, dot)| (Identity::of(&dot.compaction), place))
                .collect(),
            total: total.max(listed as u64),
            without_size: listed - dots.len(),
            scale: Scale::of_counts(dots.iter().map(|dot| dot.tokens).max().unwrap_or(0)),
            dots,
        })
    }

    fn compaction(&self, dot: usize) -> Option<&Compaction> {
        self.dots.get(dot).map(|dot| &dot.compaction)
    }
}

impl Dot {
    fn sizes(&self) -> String {
        let before = count(self.tokens);
        let sizes = match self.compaction.tokens_after {
            Some(after) => format!("{before} to {}", count(after)),
            None => format!("{before}, size after it not known"),
        };
        match self.compaction.triggered_by.as_deref() {
            None => sizes,
            Some("auto") => format!("{sizes}, automatic"),
            Some(other) => format!("{sizes}, {}", one_line(other)),
        }
    }
}

impl Compaction {
    fn title(&self) -> Cow<'_, str> {
        one_line(self.session_title.as_deref().unwrap_or(UNTITLED))
    }

    fn thread_name(&self) -> Cow<'_, str> {
        match self.thread {
            ThreadId::Main => "Main thread".into(),
            ThreadId::Subagent(_) => type_name(self.subagent_type.as_deref()),
        }
    }
}

fn draw(area: &Area, is_filled: bool, canvas: &Canvas) -> Shape {
    let slate = canvas.colours.slate;
    if is_filled {
        return area.circle(slate);
    }
    Shape::Ring {
        x: area.x.clone(),
        y: area.y.clone(),
        colour: slate,
        width: WIDTH_OF_HOLLOW,
        radius: (area.x.end - area.x.start) / 2.0,
        inside: Some(canvas.colours.page),
    }
}

impl Figure for CompactionsOverTime {
    type Mark = usize;
    type Click = InSession;

    const HEIGHT: f32 = trend::HEIGHT;
    const LEAST_WIDTH: f32 = trend::LEAST_WIDTH;

    fn chart_id(&self) -> &'static str {
        "compactions-over-time"
    }

    fn summary(&self) -> String {
        const TITLE: &str = "Compactions, by context size";
        let Some(period) = self.calendar.period() else {
            return format!("{TITLE}. Nothing was recorded");
        };
        let listed = (self.dots.len() + self.without_size) as u64;
        let number = match self.total {
            0 => "There were none".to_owned(),
            total if total > listed => format!("The latest {} of {}", exact_count(listed), exact_count(total)),
            total => format!("There were {}", exact_count(total)),
        };
        let without_size = match self.without_size {
            0 => String::new(),
            without_size => format!(", {} of them without a known size", exact_count(without_size as u64)),
        };
        format!("{TITLE}, {period}. {number}{without_size}")
    }

    fn picture(&self, canvas: &Canvas) -> Picture<usize> {
        let sizes = self.scale.amounts();
        let sizes: Vec<_> = sizes.map(|size| (self.scale.share(size), count(size))).collect();
        let Margins { left, top, .. } = Margins::OF_EFFICIENCY;
        let foot = Margins::OF_EFFICIENCY.foot(canvas);
        let grid = Grid::new(canvas, left, top..foot, &sizes);
        let room = canvas.physical(grid.left)..canvas.physical_width();
        let bands = Bands::new(room, self.calendar.spans.len(), 1.0, i32::MAX);
        let mut picture = Picture {
            shapes: grid.shapes,
            is_nearest_meant: true,
            ..Picture::default()
        };
        picture.shapes.extend(trend::dates(&self.calendar, &bands, canvas));
        for (mark, Dot { compaction, tokens }) in self.dots.iter().enumerate() {
            let x = bands.position(self.calendar.position(compaction.occurred_at)) / canvas.scale_factor;
            let y = foot - (foot - top) * self.scale.share(*tokens) as f32;
            let is_filled = compaction.thread == ThreadId::Main;
            let area = canvas.around((x, y), if is_filled { FILLED } else { HOLLOW });
            picture.shapes.push(draw(&area, is_filled, canvas));
            picture.places.push(Place {
                mark,
                reach: Area {
                    x: x - REACH..x + REACH,
                    y: y - REACH..y + REACH,
                },
                area,
            });
        }
        picture
    }

    fn first_stop(&self) -> Option<usize> {
        self.dots.len().checked_sub(1)
    }

    fn next(&self, dot: usize, direction: Direction) -> Option<usize> {
        let last = self.first_stop()?;
        match direction {
            Direction::Before => dot.checked_sub(1),
            Direction::After => Some(dot + 1).filter(|dot| *dot <= last),
            Direction::First => Some(0),
            Direction::Last => Some(last),
            Direction::Above | Direction::Below => None,
        }
    }

    fn same(&self, earlier: &Self, dot: usize) -> Option<usize> {
        self.places.get(&Identity::of(earlier.compaction(dot)?)).copied()
    }

    fn stop_after(&self, earlier: &Self, dot: usize) -> Option<usize> {
        let at = earlier.compaction(dot)?.occurred_at;
        self.same(earlier, dot).or_else(|| {
            let dots = self.dots.iter().enumerate();
            let nearest = dots.min_by_key(|(_, dot)| dot.compaction.occurred_at.abs_diff(at));
            nearest.map(|(place, _)| place)
        })
    }

    fn name(&self, dot: usize) -> String {
        self.dots.get(dot).map_or_else(String::new, |dot| {
            let compaction = &dot.compaction;
            format!(
                "{}, {}, {}, {}",
                self.calendar.time(compaction.occurred_at, &self.zone),
                dot.sizes(),
                compaction.title(),
                compaction.thread_name()
            )
        })
    }

    fn details(&self, dot: usize) -> Details {
        self.dots.get(dot).map_or_else(Details::default, |dot| {
            let compaction = &dot.compaction;
            Details {
                title: dot.sizes(),
                is_title_strong: true,
                lines: vec![compaction.title().into_owned()],
                note: Some(format!(
                    "{}, {}. Click for its timeline",
                    compaction.thread_name(),
                    self.calendar.time(compaction.occurred_at, &self.zone)
                )),
                ..Details::default()
            }
        })
    }

    fn id(&self, dot: usize) -> String {
        self.compaction(dot).map_or_else(String::new, |compaction| {
            let Compaction {
                session, thread, id, ..
            } = compaction;
            let thread = match thread {
                ThreadId::Main => "",
                ThreadId::Subagent(id) => id,
            };
            format!("{} {} {thread} {id}", session.agent_type, session.id)
        })
    }

    fn click(&self, dot: usize) -> Option<InSession> {
        self.compaction(dot).map(|compaction| InSession {
            session: compaction.session.clone(),
            at: Selection::Compaction {
                thread: compaction.thread.clone(),
                id: compaction.id.clone(),
                occurred_at: compaction.occurred_at,
            },
        })
    }
}
