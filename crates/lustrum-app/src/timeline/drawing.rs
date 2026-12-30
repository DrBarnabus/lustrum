//! What is drawn where, as shapes that only have to be painted.

use std::{collections::BTreeMap, ops::Range, rc::Rc};

use gpui_kit::{Corners, Hsla};
use jiff::tz::TimeZone;
use lustrum_model::{Outcome, Timestamp};

use super::{
    details::{self, Times},
    lanes::{Content, Lanes, Row},
    layout::{Calls, Item, Layout, Thread},
    marks::Mark,
    steps::Steps,
    ticks::Tick,
    zoom::{Scale, Zoom},
};
use crate::ui::{
    Colours,
    drawing::{ASCENT, Align, LINE_HEIGHT, Shape, data_colour},
};

/// Which of the colours of data a model has, or `None` for the one that all the others share.
pub type ModelColours = Rc<dyn Fn(&str) -> Option<usize>>;

pub const STRIP_HEIGHT: f32 = 40.0;
pub const AXIS_HEIGHT: f32 = 30.0;
pub const CONTEXT_HEIGHT: f32 = 98.0;
pub const CONTEXT_TOP: f32 = 18.0;
pub const CONTEXT_BASE: f32 = 94.0;

const NARROWEST_CALL: f32 = 1.5;
const NARROWEST_FAILURE: f32 = 2.5;
const NARROWEST_DENIED: f32 = 5.0;
const WIDTH_OF_COMPACTION: f32 = 2.0;
const NARROWEST_WITH_CROSS: f32 = 14.0;
const NARROWEST_WITH_NAME: f32 = 36.0;
const NAME_PADDING: f32 = 6.0;
const CROSS: f32 = 3.5;
const WEAK: f32 = 0.5;
const RING_DISTANCE: f32 = 3.0;
const BASE_OF_GROUP: f32 = 49.0;
const HEIGHT_PER_AGENT: f32 = 5.0;
const MOST_HEIGHT_OF_GROUP: f32 = 45.0;

/// From back to front. Within a layer, text is always in front.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Drawing {
    pub layers: Vec<Vec<Shape>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Back,
    Lines,
    Work,
    Unfinished,
    Calls,
    Denied,
    Failures,
    Front,
    Selection,
}

pub struct Artist<'a> {
    pub layout: &'a Layout,
    pub lanes: &'a Lanes,
    pub zoom: &'a Zoom,
    pub scale: Scale,
    pub scale_factor: f32,
    pub zone: &'a TimeZone,
    pub ticks: &'a [Tick],
    pub selected: Option<Item>,
    pub colours: &'static Colours,
    pub model_colours: &'a ModelColours,
}

impl Drawing {
    fn add(&mut self, layer: Layer, shapes: impl IntoIterator<Item = Shape>) {
        let place = layer as usize;
        if self.layers.len() <= place {
            self.layers.resize_with(place + 1, Vec::new);
        }
        if let Some(layer) = self.layers.get_mut(place) {
            layer.extend(shapes);
        }
    }

    pub fn compaction_sign(colours: &Colours) -> Self {
        let line = Shape::Box {
            x: 6.0..8.0,
            y: 2.0..14.0,
            colour: colours.text,
            corners: Corners::default(),
        };
        let head = Shape::Polygon {
            points: vec![(3.0, 1.0), (11.0, 1.0), (7.0, 6.0)],
            colour: colours.text,
        };
        Self {
            layers: vec![vec![line, head]],
        }
    }

    pub fn denied_sign(colours: &Colours) -> Self {
        let outline = Shape::Ring {
            x: 3.0..11.0,
            y: 3.0..11.0,
            colour: colours.slate,
            width: 1.0,
            radius: 0.0,
            inside: None,
        };
        Self {
            layers: vec![vec![outline]],
        }
    }

    pub fn unfinished_sign(colours: &Colours) -> Self {
        let part = |x, colour| Shape::Box {
            x,
            y: 3.0..11.0,
            colour,
            corners: Corners::default(),
        };
        let weak = shade(colours.slate, WEAK, colours);
        Self {
            layers: vec![vec![part(1.0..3.0, colours.slate), part(3.0..13.0, weak)]],
        }
    }

    #[cfg(test)]
    pub fn shapes(&self) -> impl Iterator<Item = &Shape> {
        self.layers.iter().flatten()
    }
}

pub fn physical_pixels(width: f32, scale_factor: f32) -> i32 {
    ((width * scale_factor).round() as i32).max(1)
}

/// Half a pixel is rounded down, or short calls in a row would hide the gaps between them.
pub fn narrowest_call(scale_factor: f32) -> i32 {
    ((NARROWEST_CALL * scale_factor - 0.5).ceil() as i32).max(1)
}

pub fn narrowest_denied(scale_factor: f32) -> i32 {
    physical_pixels(NARROWEST_DENIED, scale_factor)
}

pub fn narrowest_failure(scale_factor: f32) -> i32 {
    physical_pixels(NARROWEST_FAILURE, scale_factor)
}

pub fn width_of_compaction(scale_factor: f32) -> i32 {
    physical_pixels(WIDTH_OF_COMPACTION, scale_factor)
}

pub fn colour_of(model: Option<&str>, model_colours: &ModelColours, colours: &Colours) -> Hsla {
    data_colour(model.and_then(|model| model_colours(model)), colours)
}

pub fn faint(colour: Hsla, colours: &Colours) -> Hsla {
    let is_dark = colours.page.l < 0.5;
    shade(colour, if is_dark { 0.3 } else { 0.2 }, colours)
}

pub fn shade(colour: Hsla, strength: f32, colours: &Colours) -> Hsla {
    colours.page.blend(colour.opacity(strength))
}

pub fn round_context_size(tokens: u64) -> u64 {
    const ROUND: [u64; 7] = [10, 20, 30, 40, 60, 80, 100];
    let magnitude = 10_u64.pow(tokens.max(1).ilog10().saturating_sub(1));
    let round = ROUND.iter().map(|number| number * magnitude);
    round
        .into_iter()
        .find(|number| *number >= tokens)
        .unwrap_or(tokens)
        .max(1000)
}

impl Artist<'_> {
    fn width(&self) -> f32 {
        self.logical(self.scale.width())
    }

    fn logical(&self, pixels: i32) -> f32 {
        pixels as f32 / self.scale_factor
    }

    fn x_of(&self, pixels: &Range<i32>) -> Option<Range<f32>> {
        let shown = pixels.start.max(0)..pixels.end.min(self.scale.width());
        (!shown.is_empty()).then(|| self.logical(shown.start)..self.logical(shown.end))
    }

    fn x_at(&self, at: Timestamp) -> f32 {
        self.scale.position(at) as f32 / self.scale_factor
    }

    fn time_at(&self, x: f32) -> Timestamp {
        self.scale.time(f64::from(x * self.scale_factor)) as Timestamp
    }

    fn line_width(&self, width: f32) -> f32 {
        self.logical(physical_pixels(width, self.scale_factor))
    }

    pub fn colour_of(&self, model: Option<&str>) -> Hsla {
        colour_of(model, self.model_colours, self.colours)
    }

    pub fn colour_of_thread(&self, thread: usize) -> Hsla {
        self.colour_of(self.layout.detail(thread).and_then(|detail| detail.model.as_deref()))
    }

    pub fn colour_of_group(&self, group: usize) -> Hsla {
        let model = self.layout.group(group).and_then(|group| group.common_model.as_deref());
        model.map_or(self.colours.slate, |model| self.colour_of(Some(model)))
    }

    fn boxes<'b>(
        &'b self,
        marks: &'b [Mark],
        y: Range<f32>,
        colour: Hsla,
        radius: f32,
    ) -> impl Iterator<Item = Shape> + 'b {
        marks.iter().filter_map(move |mark| {
            let x = self.x_of(&mark.pixels)?;
            let is_narrow = x.end - x.start < 4.0 * radius;
            Some(Shape::Box {
                x,
                y: y.clone(),
                colour,
                corners: Corners::all(if is_narrow { 0.0 } else { radius }),
            })
        })
    }

    fn grid(&self, drawing: &mut Drawing, y: Range<f32>) {
        let lines = self.ticks.iter().filter_map(|tick| {
            let pixel = self.scale.pixel(tick.at).min(self.scale.width() - 1);
            let width = physical_pixels(1.0, self.scale_factor);
            Some(Shape::Box {
                x: self.x_of(&(pixel..pixel + width))?,
                y: y.clone(),
                colour: self.colours.hairline,
                corners: Corners::default(),
            })
        });
        drawing.add(Layer::Back, lines);
    }

    pub fn axis(&self) -> Drawing {
        let mut drawing = Drawing::default();
        self.grid(&mut drawing, AXIS_HEIGHT - 4.0..AXIS_HEIGHT);
        let labels = self.ticks.iter().map(|tick| Shape::Text {
            text: tick.label.clone().into(),
            x: self.x_at(tick.at),
            top: 21.0 - ASCENT,
            align: Align::MiddleWithinWidth,
            colour: self.colours.quiet_text,
            drop_if_wider_than: f32::INFINITY,
            background: None,
        });
        drawing.add(Layer::Front, labels);
        drawing
    }

    pub fn strip(&self) -> Drawing {
        const MAIN: Range<f32> = 5.0..13.0;
        const SUBAGENTS: Range<f32> = 16.0..36.0;
        const HANDLE: (f32, f32) = (8.0, 18.0);
        let mut drawing = Drawing::default();
        let colours = self.colours;
        let artist = Artist {
            scale: Scale::new(Zoom::new(self.layout.time()).shown(), self.scale.width()),
            ..*self
        };
        let width = self.width();
        drawing.add(
            Layer::Back,
            [Shape::Box {
                x: 0.0..width,
                y: 0.0..STRIP_HEIGHT,
                colour: colours.track,
                corners: Corners::all(4.0),
            }],
        );
        if let Some(main) = self.layout.main_thread() {
            let marks = artist.layout.thread(main).map(|main| main.work.marks(&artist.scale, 1));
            let colour = self.colour_of_thread(main);
            drawing.add(Layer::Work, artist.boxes(&marks.unwrap_or_default(), MAIN, colour, 1.0));
        }
        let rows = self.layout.packed_subagents();
        let distance = (5.0_f32).min((SUBAGENTS.end - SUBAGENTS.start) / rows.len().max(1) as f32);
        let height = if distance >= 5.0 {
            4.0
        } else {
            (distance * 0.7).max(1.0)
        };
        for (place, threads) in rows.iter().enumerate() {
            let top = SUBAGENTS.start + place as f32 * distance;
            for thread in threads {
                let marks = self
                    .layout
                    .thread(*thread)
                    .map(|thread| thread.work.marks(&artist.scale, 1));
                let colour = self.colour_of_thread(*thread);
                let bars = artist.boxes(marks.as_deref().unwrap_or_default(), top..top + height, colour, 0.0);
                drawing.add(Layer::Calls, bars);
            }
        }
        let shares = self.zoom.shares();
        let shown = shares.start as f32 * width..shares.end as f32 * width;
        let outside = [0.0..shown.start, shown.end..width];
        drawing.add(
            Layer::Failures,
            outside.into_iter().filter(|x| x.end > x.start).map(|x| Shape::Box {
                x,
                y: 0.0..STRIP_HEIGHT,
                colour: colours.page.opacity(0.65),
                corners: Corners::default(),
            }),
        );
        let frame = |x: Range<f32>, y: Range<f32>, radius, inside| Shape::Ring {
            x,
            y,
            colour: colours.quiet_text,
            width: 1.5,
            radius,
            inside,
        };
        drawing.add(Layer::Front, [frame(shown.clone(), 0.0..STRIP_HEIGHT, 4.0, None)]);
        let (handle_width, handle_height) = HANDLE;
        let top = (STRIP_HEIGHT - handle_height) / 2.0;
        drawing.add(
            Layer::Selection,
            [shown.start, shown.end].map(|x| {
                let x = x - handle_width / 2.0..x + handle_width / 2.0;
                frame(x, top..top + handle_height, 3.0, Some(colours.page))
            }),
        );
        drawing
    }

    pub fn lanes(&self, heights: &Range<f32>) -> Drawing {
        let mut drawing = Drawing::default();
        self.grid(&mut drawing, heights.clone());
        if !self.lanes.is_grouped() {
            self.lines_to_subagents(&mut drawing, heights);
        }
        for lane in self.lanes.within(heights.clone()) {
            if lane.group().is_some() {
                drawing.add(
                    Layer::Back,
                    [Shape::Box {
                        x: 0.0..self.width(),
                        y: lane.top..lane.top + self.line_width(1.0),
                        colour: self.colours.hairline,
                        corners: Corners::default(),
                    }],
                );
            }
            if let Content::ClosedGroup(group) = lane.content {
                self.closed_group(&mut drawing, group, lane.top);
            }
            for row in lane.rows() {
                if row.top < heights.end && row.top + row.height > heights.start {
                    self.row(&mut drawing, &row);
                }
            }
        }
        drawing.add(Layer::Selection, self.selected.and_then(|item| self.ring(item)));
        drawing
    }

    fn row(&self, drawing: &mut Drawing, row: &Row<'_>) {
        let shown = self.zoom.shown();
        let begun = |time: &Range<Timestamp>| Times::new(self.layout, self.zone).to_the_minute(time.start);
        for place in row.threads {
            let Some(thread) = self.layout.thread(*place) else {
                continue;
            };
            let note = match &thread.time {
                None => Some((Align::Left, "Nothing recorded yet".to_owned())),
                Some(time) if (time.end as f64) < shown.start => {
                    Some((Align::Left, format!("\u{2039} {}", begun(time))))
                }
                Some(time) if time.start as f64 > shown.end => {
                    Some((Align::Right, format!("{} \u{203a}", begun(time))))
                }
                Some(_) => None,
            };
            let Some((align, text)) = note else {
                self.thread(drawing, row, *place, thread);
                continue;
            };
            if let [_] = row.threads {
                let text = Shape::Text {
                    text: text.into(),
                    x: if align == Align::Left { 5.0 } else { self.width() - 5.0 },
                    top: row.middle() - 7.0,
                    align,
                    colour: self.colours.quiet_text,
                    drop_if_wider_than: f32::INFINITY,
                    background: Some(self.colours.page),
                };
                drawing.add(Layer::Front, [text]);
            }
        }
    }

    fn thread(&self, drawing: &mut Drawing, row: &Row<'_>, place: usize, thread: &Thread) {
        let look = row.look;
        let colour = self.colour_of_thread(place);
        let call_heights = row.around_middle(look.call);
        let work = thread.work.marks(&self.scale, 1);
        let radius = if look.work > 20.0 { 3.0 } else { 2.0 };
        let faint = faint(colour, self.colours);
        drawing.add(
            Layer::Work,
            self.boxes(&work, row.around_middle(look.work), faint, radius),
        );

        let narrowest = narrowest_call(self.scale_factor);
        let succeeded = thread.succeeded.spans.marks(&self.scale, narrowest);
        let failures = thread
            .failures
            .spans
            .marks(&self.scale, narrowest_failure(self.scale_factor));
        let denied = thread
            .denied
            .spans
            .marks(&self.scale, narrowest_denied(self.scale_factor));
        let in_front = [&succeeded, &failures, &denied];
        self.unfinished(drawing, row, place, &thread.unfinished, &in_front, colour);
        drawing.add(Layer::Calls, self.boxes(&succeeded, call_heights.clone(), colour, 0.0));
        if look.has_names {
            let names = succeeded.iter().filter_map(|mark| {
                let call = thread.succeeded.call(mark.only?)?;
                self.name(place, call, &mark.pixels, row.middle(), self.colours.on_colour)
            });
            drawing.add(Layer::Front, names);
        }
        let outlines = denied.iter().filter_map(|mark| {
            Some(Shape::Ring {
                x: self.x_of(&mark.pixels)?,
                y: call_heights.clone(),
                colour,
                width: self.line_width(1.0),
                radius: 0.0,
                inside: Some(faint),
            })
        });
        drawing.add(Layer::Denied, outlines);
        self.failures(drawing, row, &failures);
        self.compactions(drawing, row, thread);
    }

    fn unfinished(
        &self,
        drawing: &mut Drawing,
        row: &Row<'_>,
        place: usize,
        calls: &Calls,
        in_front: &[&Vec<Mark>],
        colour: Hsla,
    ) {
        let narrowest = narrowest_call(self.scale_factor);
        let marks = calls.spans.marks(&self.scale, narrowest);
        let heights = row.around_middle(row.look.call);
        let weak = shade(colour, WEAK, self.colours);
        drawing.add(Layer::Unfinished, self.boxes(&marks, heights.clone(), weak, 0.0));
        let starts: Vec<_> = marks
            .iter()
            .filter(|mark| !mark.spans.is_empty())
            .map(|mark| Mark {
                pixels: mark.pixels.start..mark.pixels.start + narrowest,
                ..mark.clone()
            })
            .collect();
        drawing.add(Layer::Unfinished, self.boxes(&starts, heights, colour, 0.0));
        if !row.look.has_names {
            return;
        }
        let names = marks.iter().filter_map(|mark| {
            let call = calls.call(mark.only?)?;
            let start = mark.pixels.start.max(0);
            let others = in_front.iter().copied().flatten().map(|other| &other.pixels);
            let next = others.filter(|other| other.end > start).map(|other| other.start).min();
            let free = start..next.unwrap_or(i32::MAX).min(mark.pixels.end);
            self.name(place, call, &free, row.middle(), self.colours.text)
        });
        drawing.add(Layer::Front, names);
    }

    fn name(&self, thread: usize, call: usize, pixels: &Range<i32>, middle: f32, colour: Hsla) -> Option<Shape> {
        let x = self.x_of(pixels)?;
        let room = x.end - x.start - 2.0 * NAME_PADDING;
        if room < NARROWEST_WITH_NAME - 2.0 * NAME_PADDING {
            return None;
        }
        Some(Shape::Text {
            text: details::short_name(self.layout.call(thread, call)?).into_owned().into(),
            x: x.start + NAME_PADDING,
            top: middle - 7.0,
            align: Align::Left,
            colour,
            drop_if_wider_than: room,
            background: None,
        })
    }

    fn failures(&self, drawing: &mut Drawing, row: &Row<'_>, marks: &[Mark]) {
        let look = row.look;
        let heights = row.around_middle(look.failure);
        drawing.add(
            Layer::Failures,
            self.boxes(marks, heights, self.colours.failure_mark, 0.0),
        );
        if look.failure <= NARROWEST_WITH_CROSS {
            return;
        }
        let wide = marks.iter().filter_map(|mark| {
            mark.only?;
            self.x_of(&mark.pixels)
                .filter(|x| x.end - x.start >= NARROWEST_WITH_CROSS)
        });
        let middle = row.middle();
        let crosses = wide.flat_map(|x| {
            let centre = f32::midpoint(x.start, x.end);
            [-CROSS, CROSS].map(|rise| Shape::Line {
                points: vec![(centre - CROSS, middle - rise), (centre + CROSS, middle + rise)],
                width: 1.6,
                colour: self.colours.on_colour,
                has_round_ends: false,
            })
        });
        drawing.add(Layer::Front, crosses);
    }

    fn compactions(&self, drawing: &mut Drawing, row: &Row<'_>, thread: &Thread) {
        const HEAD: (f32, f32) = (4.0, 6.0);
        let width = width_of_compaction(self.scale_factor);
        let heights = row.around_middle(row.look.compaction);
        for mark in thread.compactions.marks(&self.scale, width) {
            let start = mark.pixels.start - width / 2;
            let Some(x) = self.x_of(&(start..start + width)) else {
                continue;
            };
            let centre = f32::midpoint(x.start, x.end);
            let (half, height) = HEAD;
            let top = heights.start - 1.0;
            drawing.add(
                Layer::Front,
                [
                    Shape::Box {
                        x,
                        y: heights.clone(),
                        colour: self.colours.text,
                        corners: Corners::default(),
                    },
                    Shape::Polygon {
                        points: vec![(centre - half, top), (centre + half, top), (centre, top + height)],
                        colour: self.colours.text,
                    },
                ],
            );
        }
    }

    fn lines_to_subagents(&self, drawing: &mut Drawing, heights: &Range<f32>) {
        let mut lines: BTreeMap<(usize, i32), f32> = BTreeMap::new();
        for lane in self.lanes.within(heights.clone()) {
            let Content::Thread(subagent) = lane.content else {
                continue;
            };
            let thread = self.layout.thread(subagent);
            let Some((parent, time)) = thread.and_then(|thread| thread.parent.zip(thread.time.as_ref())) else {
                continue;
            };
            let bottom = lines.entry((parent, self.scale.pixel(time.start))).or_default();
            *bottom = bottom.max(lane.top);
        }
        for ((parent, pixel), bottom) in lines {
            let Some(row) = self.lanes.rows().find(|row| row.threads == [parent]) else {
                continue;
            };
            let top = row.around_middle(row.look.work).end + 1.0;
            let width = physical_pixels(1.0, self.scale_factor);
            let Some(x) = self.x_of(&(pixel..pixel + width)) else {
                continue;
            };
            let y = top.max(heights.start)..(bottom + 5.0).min(heights.end);
            if y.start < y.end {
                drawing.add(
                    Layer::Lines,
                    [Shape::Box {
                        x,
                        y,
                        colour: self.colours.strong_line,
                        corners: Corners::default(),
                    }],
                );
            }
        }
    }

    fn closed_group(&self, drawing: &mut Drawing, place: usize, top: f32) {
        const MARK: f32 = 5.0;
        let Some(group) = self.layout.group(place) else { return };
        let colour = self.colour_of_group(place);
        let base = top + BASE_OF_GROUP;
        let per_agent = HEIGHT_PER_AGENT.min(MOST_HEIGHT_OF_GROUP / group.at_work.most().max(1) as f32);
        self.area(
            drawing,
            &group.at_work,
            base,
            per_agent,
            1.5,
            (colour, faint(colour, self.colours)),
        );
        let failures = group.failures.marks(&self.scale, narrowest_failure(self.scale_factor));
        let below = base + 1.0..base + 1.0 + MARK;
        drawing.add(
            Layer::Failures,
            self.boxes(&failures, below, self.colours.failure_mark, 0.0),
        );

        drawing.add(Layer::Front, self.most_at_once(&group.at_work, top, base, per_agent));
    }

    fn most_at_once(&self, at_work: &Steps, top: f32, base: f32, per_agent: f32) -> Option<Shape> {
        const ROOM: f32 = 60.0;
        const DISTANCE: f32 = 6.0;
        let shown = self.zoom.shown();
        let shown = shown.start as Timestamp..shown.end as Timestamp;
        let (at, most) = at_work.peak(&shown).filter(|(_, most)| *most > 1)?;
        let is_free = |x: &Range<f32>| {
            let is_within = x.start >= 0.0 && x.end <= self.width();
            is_within
                && at_work
                    .peak(&(self.time_at(x.start)..self.time_at(x.end)))
                    .is_none_or(|(_, most)| most == 0)
        };
        let around = at_work.stretch_around(at);
        let left = self.x_at(around.start) - DISTANCE;
        let right = self.x_at(around.end) + DISTANCE;
        let above = base - most as f32 * per_agent - 3.0;
        let (x, align, line) = if is_free(&(left - ROOM..left)) {
            (left, Align::Right, base - DISTANCE)
        } else if is_free(&(right..right + ROOM)) {
            (right, Align::Left, base - DISTANCE)
        } else if above - ASCENT > top {
            let end = at_work.next_change(at).unwrap_or(at).min(shown.end);
            (
                f32::midpoint(self.x_at(at), self.x_at(end)),
                Align::MiddleWithinWidth,
                above,
            )
        } else {
            return None;
        };
        Some(Shape::Text {
            text: format!("{most} at once").into(),
            x,
            top: line - ASCENT,
            align,
            colour: self.colours.text,
            drop_if_wider_than: ROOM,
            background: None,
        })
    }

    fn area(
        &self,
        drawing: &mut Drawing,
        steps: &Steps,
        base: f32,
        height_of_one: f32,
        line_width: f32,
        (line, fill): (Hsla, Hsla),
    ) {
        let line_pixels = physical_pixels(line_width, self.scale_factor);
        let thickness = self.logical(line_pixels);
        let y_of = |value: u64| base - value as f32 * height_of_one;
        for column in steps.columns(&self.scale) {
            let is_change = column.values.least < column.values.most;
            let drawn = if is_change {
                column.pixels.start..column.pixels.start + line_pixels
            } else {
                column.pixels.clone()
            };
            let (top, bottom) = (y_of(column.values.most), y_of(column.values.least));
            let Some((below, along)) = self.x_of(&column.pixels).zip(self.x_of(&drawn)) else {
                continue;
            };
            if column.values.most > 0 {
                drawing.add(
                    Layer::Work,
                    [Shape::Box {
                        x: below,
                        y: top..base,
                        colour: fill,
                        corners: Corners::default(),
                    }],
                );
            }
            drawing.add(
                Layer::Calls,
                [Shape::Box {
                    x: along,
                    y: top - thickness / 2.0..bottom + thickness / 2.0,
                    colour: line,
                    corners: Corners::default(),
                }],
            );
        }
    }

    pub fn context(&self) -> Drawing {
        let mut drawing = Drawing::default();
        self.grid(&mut drawing, 0.0..CONTEXT_BASE);
        let colours = self.colours;
        let line = |y: f32, colour| Shape::Box {
            x: 0.0..self.width(),
            y: y..y + self.line_width(1.0),
            colour,
            corners: Corners::default(),
        };
        let middle = f32::midpoint(CONTEXT_TOP, CONTEXT_BASE);
        drawing.add(
            Layer::Back,
            [line(CONTEXT_TOP, colours.hairline), line(middle, colours.hairline)],
        );
        drawing.add(Layer::Selection, [line(CONTEXT_BASE, colours.strong_line)]);
        let Some(main) = self.layout.main_thread() else {
            return drawing;
        };
        let Some((thread, detail)) = self.layout.thread(main).zip(self.layout.detail(main)) else {
            return drawing;
        };
        let largest = round_context_size(thread.context.most());
        let height_of_one = (CONTEXT_BASE - CONTEXT_TOP) / largest as f32;
        let fill = shade(colours.slate, 0.18, colours);
        self.area(
            &mut drawing,
            &thread.context,
            CONTEXT_BASE,
            height_of_one,
            2.0,
            (colours.slate, fill),
        );

        const ROOM: f32 = 34.0;
        let y_of = |tokens: u64| CONTEXT_BASE - tokens as f32 * height_of_one;
        let mut taken = 0.0;
        let marks = thread.compactions.marks(&self.scale, 1);
        for (place, mark) in marks.iter().enumerate() {
            let Some(x) = self.x_of(&(mark.pixels.start..mark.pixels.start + physical_pixels(1.0, self.scale_factor)))
            else {
                continue;
            };
            let (left, right) = (x.start - 6.0, x.end + 6.0);
            drawing.add(
                Layer::Front,
                [Shape::Box {
                    x,
                    y: 4.0..CONTEXT_BASE,
                    colour: colours.text,
                    corners: Corners::default(),
                }],
            );
            let Some(compaction) = mark.only.and_then(|place| detail.compactions.get(place)) else {
                continue;
            };
            let text = |tokens: u64, above: f32, x, align| Shape::Text {
                text: lustrum_format::count(tokens).into(),
                x,
                top: (y_of(tokens) - above - ASCENT).clamp(4.0, CONTEXT_BASE - 16.0),
                align,
                colour: colours.text,
                drop_if_wider_than: ROOM,
                background: None,
            };
            if let Some(before) = compaction.tokens_before.filter(|_| left - ROOM >= taken) {
                drawing.add(Layer::Front, [text(before, 6.0, left, Align::Right)]);
            }
            taken = right;
            let next = marks.get(place + 1).map_or(i32::MAX, |next| next.pixels.start);
            let room_for_next = ROOM;
            let end = self.logical(next.min(self.scale.width())) - room_for_next;
            let Some(after) = compaction.tokens_after.filter(|_| right + ROOM <= end) else {
                continue;
            };
            const DISTANCE: f32 = 14.0;
            let below = self.time_at(right)..self.time_at(right + ROOM);
            let highest = thread.context.peak(&below).map_or(0, |(_, most)| most);
            if y_of(highest) > y_of(after) - DISTANCE - ASCENT + LINE_HEIGHT {
                drawing.add(Layer::Front, [text(after, DISTANCE, right, Align::Left)]);
                taken = right + ROOM;
            }
        }
        drawing
    }

    pub fn place_of(&self, item: Item) -> Option<(Range<f32>, Range<f32>)> {
        let row = self.lanes.rows().find(|row| row.threads.contains(&item.thread()))?;
        let look = row.look;
        let time = self.layout.time_of(item)?;
        let start = self.scale.pixel(time.start);
        let (narrowest, height) = match item {
            Item::Thread(_) => (1, look.work),
            Item::Call { thread, call } => match self.layout.call(thread, call)?.outcome {
                Some(Outcome::Failed) => (narrowest_failure(self.scale_factor), look.failure),
                Some(Outcome::Denied) => (narrowest_denied(self.scale_factor), look.call),
                Some(Outcome::Succeeded) | None => (narrowest_call(self.scale_factor), look.call),
            },
            Item::Compaction { .. } => (width_of_compaction(self.scale_factor), look.compaction),
            Item::Moment { .. } => (narrowest_call(self.scale_factor), look.work),
        };
        let end = self.scale.pixel_after(time.end).max(start + narrowest);
        let is_centred = matches!(item, Item::Compaction { .. });
        let shift = if is_centred { narrowest / 2 } else { 0 };
        Some((
            self.logical(start - shift)..self.logical(end - shift),
            row.around_middle(height),
        ))
    }

    fn ring(&self, item: Item) -> Option<Shape> {
        let (x, y) = self.place_of(item)?;
        if x.end < 0.0 || x.start > self.width() {
            return None;
        }
        let furthest = 2.0 * RING_DISTANCE;
        Some(Shape::Ring {
            x: (x.start - RING_DISTANCE).max(-furthest)..(x.end + RING_DISTANCE).min(self.width() + furthest),
            y: y.start - RING_DISTANCE..y.end + RING_DISTANCE,
            colour: self.colours.accent,
            width: 2.0,
            radius: 3.0,
            inside: None,
        })
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use lustrum_model::{SessionDetail, ThreadDetail, ThreadId, ToolCallDetail};
    use proptest::prelude::*;

    use super::{
        super::{
            made_up::{
                HOUR, MINUTE, SECOND, afternoon, call, compaction, failed, largest, main_thread, many_subagents,
                session, subagent, thread, unfinished, working,
            },
            ticks::ticks,
        },
        *,
    };
    use crate::ui::LIGHT;

    pub const WIDTH: i32 = 940;

    pub fn with_artist<T>(
        detail: SessionDetail,
        now: Option<Timestamp>,
        is_grouped: bool,
        look_at: impl FnOnce(&mut Zoom),
        draw: impl FnOnce(Artist<'_>) -> T,
    ) -> T {
        let layout = Layout::new(Arc::new(detail), now);
        let lanes = Lanes::new(&layout, is_grouped, |group| group % 2 == 1);
        let mut zoom = Zoom::new(layout.time());
        look_at(&mut zoom);
        let model_colours: ModelColours = Rc::new(|model| Some(model.len() % 7));
        draw(Artist {
            layout: &layout,
            lanes: &lanes,
            scale: Scale::new(zoom.shown(), WIDTH),
            scale_factor: 1.0,
            zone: &TimeZone::UTC,
            ticks: &ticks(zoom.shown(), &TimeZone::UTC, 10),
            zoom: &zoom,
            selected: None,
            colours: &LIGHT,
            model_colours: &model_colours,
        })
    }

    fn lanes_of(detail: SessionDetail, now: Option<Timestamp>, look_at: impl FnOnce(&mut Zoom)) -> Drawing {
        with_artist(detail, now, false, look_at, |artist| {
            artist.lanes(&(0.0..artist.lanes.height()))
        })
    }

    fn boxes(drawing: &Drawing, wanted: Hsla) -> Vec<(Range<f32>, Range<f32>)> {
        let boxes = drawing.shapes().filter_map(|shape| match shape {
            Shape::Box { x, y, colour, .. } if *colour == wanted => Some((x.clone(), y.clone())),
            _ => None,
        });
        boxes.collect()
    }

    fn texts(drawing: &Drawing) -> Vec<String> {
        let texts = drawing.shapes().filter_map(|shape| match shape {
            Shape::Text { text, .. } => Some(text.to_string()),
            _ => None,
        });
        texts.collect()
    }

    #[test]
    fn a_failure_is_taller_than_a_call_and_has_a_cross_if_it_is_wide() {
        let calls = vec![
            call("a", "Read", 0..10 * SECOND),
            failed(call("b", "Bash", 20 * SECOND..40 * SECOND)),
            failed(call("c", "Bash", 50 * SECOND..50 * SECOND)),
            call("d", "Read", 60 * SECOND..100 * SECOND),
        ];
        let drawing = lanes_of(session(vec![main_thread(calls)]), None, |_| {});
        let failures = boxes(&drawing, LIGHT.failure_mark);
        assert_eq!(failures, [(188.0..376.0, 14.0..46.0), (470.0..473.0, 14.0..46.0)]);
        assert_eq!(boxes(&drawing, LIGHT.others)[0], (0.0..94.0, 20.0..40.0));
        let lines = drawing.shapes().filter(|shape| matches!(shape, Shape::Line { .. }));
        assert_eq!(lines.count(), 2);
    }

    #[test]
    fn a_failure_is_never_hidden_by_the_calls_around_it() {
        let mut calls: Vec<_> = (0..5000)
            .map(|number| call(number.to_string(), "Read", number * SECOND..number * SECOND + 900))
            .collect();
        calls[2500] = failed(calls[2500].clone());
        let drawing = lanes_of(session(vec![main_thread(calls)]), None, |_| {});
        let failures = boxes(&drawing, LIGHT.failure_mark);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].0.contains(&470.5), "{failures:?}");
        let layer_of = |colour| {
            let is_in = |layer: &Vec<Shape>| {
                layer
                    .iter()
                    .any(|shape| matches!(shape, Shape::Box { colour: other, .. } if *other == colour))
            };
            drawing.layers.iter().position(is_in)
        };
        assert!(layer_of(LIGHT.failure_mark) > layer_of(LIGHT.others));
    }

    #[test]
    fn an_unfinished_call_reaches_until_now_behind_the_others() {
        let calls = vec![
            unfinished(call("a", "Bash", 0..0)),
            call("b", "Read", MINUTE..2 * MINUTE),
        ];
        let drawing = lanes_of(session(vec![main_thread(calls)]), Some(10 * MINUTE), |_| {});
        let weak = shade(LIGHT.others, 0.5, &LIGHT);
        assert_eq!(boxes(&drawing, weak), [(0.0..940.0, 20.0..40.0)]);
        assert_eq!(boxes(&drawing, LIGHT.others).len(), 2);
    }

    #[test]
    fn calls_left_open_by_a_finished_session_are_not_joined() {
        let detail = session(vec![main_thread(vec![
            call("a", "Read", 0..MINUTE),
            unfinished(call("b", "Bash", HOUR..HOUR)),
            unfinished(call("c", "Bash", 5 * HOUR..5 * HOUR)),
            call("d", "Read", 10 * HOUR - MINUTE..10 * HOUR),
        ])]);
        let weak = shade(LIGHT.others, WEAK, &LIGHT);
        let drawing = lanes_of(detail.clone(), None, |_| {});
        assert_eq!(
            boxes(&drawing, weak),
            [(94.0..95.0, 20.0..40.0), (470.0..471.0, 20.0..40.0)]
        );

        let drawing = lanes_of(detail, Some(10 * HOUR), |_| {});
        assert_eq!(
            boxes(&drawing, weak),
            [(94.0..469.0, 20.0..40.0), (470.0..940.0, 20.0..40.0)]
        );
    }

    #[test]
    fn a_short_call_is_one_physical_pixel_wide_at_a_scale_of_one() {
        assert_eq!([1.0, 1.25, 1.5, 2.0].map(narrowest_call), [1, 2, 2, 3]);
    }

    #[test]
    fn the_name_of_an_unfinished_call_ends_before_the_next_call() {
        let names = |next: Timestamp| {
            let open = unfinished(ToolCallDetail {
                descriptor: Some("cargo test".to_owned()),
                ..call("a", "Bash", 0..0)
            });
            let calls = vec![open, call("b", "Read", next..next)];
            let drawing = lanes_of(session(vec![main_thread(calls)]), Some(940 * SECOND), |_| {});
            let rooms = drawing.shapes().filter_map(|shape| match shape {
                Shape::Text { drop_if_wider_than, .. } => Some(*drop_if_wider_than),
                _ => None,
            });
            rooms.collect::<Vec<_>>()
        };
        assert_eq!(names(200 * SECOND), [188.0]);
        assert_eq!(names(20 * SECOND), [0.0; 0]);
    }

    #[test]
    fn a_call_during_a_longer_one_has_the_only_name_where_it_is() {
        let named = |id: &str, name: &str, seconds: Range<i64>| ToolCallDetail {
            descriptor: Some(name.to_owned()),
            ..call(id, "Bash", seconds.start * SECOND..seconds.end * SECOND)
        };
        let calls = vec![
            named("long", "cargo build", 0..94),
            named("short", "git status", 40..50),
        ];
        let drawing = lanes_of(session(vec![main_thread(calls.clone())]), None, |_| {});
        assert_eq!(texts(&drawing), ["cargo build", "git status"]);
        assert_eq!(
            boxes(&drawing, LIGHT.others),
            [
                (0.0..399.0, 20.0..40.0),
                (400.0..500.0, 20.0..40.0),
                (501.0..940.0, 20.0..40.0)
            ]
        );

        let calls = calls.into_iter().map(failed).collect();
        let drawing = lanes_of(session(vec![main_thread(calls)]), None, |_| {});
        let lines = drawing.shapes().filter(|shape| matches!(shape, Shape::Line { .. }));
        assert_eq!(lines.count(), 2 * 2);
    }

    #[test]
    fn a_denied_call_is_an_outline() {
        let denied = ToolCallDetail {
            outcome: Some(Outcome::Denied),
            ..call("a", "Bash", 50 * SECOND..70 * SECOND)
        };
        let calls = vec![
            call("b", "Read", 0..10 * SECOND),
            denied,
            call("c", "Read", 90 * SECOND..94 * SECOND),
        ];
        let drawing = lanes_of(session(vec![main_thread(calls)]), None, |_| {});
        let outlines = drawing.shapes().filter_map(|shape| match shape {
            Shape::Ring { x, y, .. } => Some((x.clone(), y.clone())),
            _ => None,
        });
        assert_eq!(outlines.collect::<Vec<_>>(), [(500.0..505.0, 20.0..40.0)]);
        assert_eq!(boxes(&drawing, LIGHT.others).len(), 2);
    }

    #[test]
    fn what_happens_at_the_last_instant_is_drawn() {
        let main = ThreadDetail {
            compactions: vec![compaction("a", HOUR, 9, 1)],
            ..main_thread(vec![call("a", "Read", 0..HOUR), failed(call("b", "Bash", HOUR..HOUR))])
        };
        for look_at in [|_: &mut Zoom| {}, |zoom: &mut Zoom| zoom.zoom(7.0, 1.0)] {
            let drawing = lanes_of(session(vec![main.clone()]), None, look_at);
            assert_eq!(boxes(&drawing, LIGHT.failure_mark), [(939.0..940.0, 14.0..46.0)]);
            let heads = drawing.shapes().filter(|shape| matches!(shape, Shape::Polygon { .. }));
            assert_eq!(heads.count(), 1);
        }
    }

    #[test]
    fn the_strip_shows_the_gaps_in_the_work_of_a_subagent() {
        let calls = vec![
            call("a", "Read", 0..HOUR),
            unfinished(call("b", "Bash", 3 * HOUR..3 * HOUR)),
        ];
        let stopped = working(subagent("one", "Explore", calls), &[0..HOUR, 2 * HOUR..3 * HOUR]);
        let detail = session(vec![main_thread(vec![call("m", "Read", 0..10 * HOUR)]), stopped]);
        with_artist(
            detail,
            None,
            false,
            |_| {},
            |artist| {
                let bars = boxes(&artist.strip(), LIGHT.others);
                assert_eq!(bars[1..], [(0.0..94.0, 16.0..20.0), (188.0..282.0, 16.0..20.0)]);
            },
        );
    }

    #[test]
    fn a_compaction_is_a_line_with_a_triangle() {
        let main = ThreadDetail {
            compactions: vec![compaction("a", 50 * SECOND, 168_000, 24_000)],
            ..main_thread(vec![call("a", "Read", 0..100 * SECOND)])
        };
        let drawing = lanes_of(session(vec![main]), None, |_| {});
        assert_eq!(boxes(&drawing, LIGHT.text), [(469.0..471.0, 4.0..56.0)]);
        let heads = drawing.shapes().filter(|shape| matches!(shape, Shape::Polygon { .. }));
        assert_eq!(heads.count(), 1);
    }

    #[test]
    fn a_line_leads_from_a_thread_to_each_subagent_it_started() {
        let calls = |from: i64| vec![call("a", "Read", from * SECOND..100 * SECOND)];
        let nested = ThreadDetail {
            parent: Some(ThreadId::Subagent("one".to_owned())),
            ..subagent("two", "Explore", calls(50))
        };
        let detail = session(vec![
            main_thread(calls(0)),
            subagent("one", "Explore", calls(10)),
            nested,
        ]);
        let drawing = lanes_of(detail, None, |_| {});
        assert_eq!(
            boxes(&drawing, LIGHT.strong_line),
            [(94.0..95.0, 52.0..65.0), (470.0..471.0, 88.0..97.0)]
        );
    }

    #[test]
    fn a_thread_out_of_sight_says_where_it_is() {
        let detail = session(vec![
            main_thread(vec![call("a", "Read", 0..10 * HOUR)]),
            subagent("one", "Explore", vec![call("a", "Read", HOUR..HOUR + MINUTE)]),
            subagent("two", "Explore", vec![call("a", "Read", 9 * HOUR..9 * HOUR + MINUTE)]),
            thread(ThreadId::Subagent("three".to_owned())),
        ]);
        let drawing = lanes_of(detail, None, |zoom| zoom.zoom(5.0, 0.5));
        let notes = texts(&drawing);
        assert_eq!(notes[1..], ["\u{2039} 01:00", "09:00 \u{203a}", "Nothing recorded yet"]);
    }

    #[test]
    fn a_thread_out_of_sight_says_its_day_if_there_are_several() {
        let detail = session(vec![
            main_thread(vec![call("a", "Read", 0..30 * HOUR)]),
            subagent("one", "Explore", vec![call("a", "Read", 25 * HOUR..26 * HOUR)]),
        ]);
        let drawing = lanes_of(detail, None, |zoom| zoom.zoom(10.0, 0.0));
        assert!(texts(&drawing).contains(&"2 Jan 01:00 \u{203a}".to_owned()));
    }

    #[test]
    fn a_closed_group_says_how_many_were_at_once() {
        with_artist(
            many_subagents(),
            None,
            true,
            |_| {},
            |artist| {
                let drawing = artist.lanes(&(0.0..artist.lanes.height()));
                let texts = texts(&drawing);
                assert!(texts.contains(&"6 at once".to_owned()), "{texts:?}");
            },
        );
    }

    #[test]
    fn the_context_size_has_its_numbers_only_where_there_is_room() {
        let numbers = |look_at: fn(&mut Zoom), detail: SessionDetail| {
            with_artist(detail, None, false, look_at, |artist| texts(&artist.context()))
        };
        assert_eq!(numbers(|_| {}, afternoon()), ["168K", "24K", "162K", "26K"]);
        assert!(numbers(|_| {}, largest()).len() < 5);
    }

    #[test]
    fn the_number_after_a_compaction_is_beside_the_line_and_never_on_it() {
        let sizes = |sizes: &[(i64, u64)]| {
            let sizes = sizes.iter().map(|(minute, tokens)| lustrum_model::ContextSize {
                occurred_at: minute * MINUTE,
                tokens: *tokens,
            });
            ThreadDetail {
                compactions: vec![compaction("a", 20 * MINUTE, 160_000, 24_000)],
                context_over_time: sizes.collect(),
                ..main_thread(vec![call("a", "Read", 0..100 * MINUTE)])
            }
        };
        let numbers = |main| {
            with_artist(
                session(vec![main]),
                None,
                false,
                |_| {},
                |artist| {
                    let drawing = artist.context();
                    let texts = drawing.shapes().filter_map(|shape| match shape {
                        Shape::Text { text, x, .. } => Some((text.to_string(), *x)),
                        _ => None,
                    });
                    texts.collect::<Vec<_>>()
                },
            )
        };
        let slow = numbers(sizes(&[(0, 160_000), (30, 24_000), (90, 60_000)]));
        assert_eq!(slow[1], ("24K".to_owned(), 195.0));
        let steep = numbers(sizes(&[(0, 160_000), (22, 90_000)]));
        assert_eq!(steep.len(), 1, "{steep:?}");
    }

    #[test]
    fn a_message_seconds_after_a_compaction_leaves_the_number_between_the_line_and_the_graph() {
        let sizes = [(0, 573_614), (5 * HOUR + 8 * SECOND, 135_235)];
        let sizes = sizes.map(|(occurred_at, tokens)| lustrum_model::ContextSize { occurred_at, tokens });
        let main = ThreadDetail {
            compactions: vec![compaction("a", 5 * HOUR, 573_614, 71_345)],
            context_over_time: sizes.to_vec(),
            ..main_thread(vec![call("a", "Read", 0..9 * HOUR)])
        };
        with_artist(
            session(vec![main]),
            None,
            false,
            |_| {},
            |artist| {
                let drawing = artist.context();
                let number = drawing.shapes().find_map(|shape| match shape {
                    Shape::Text { text, x, top, .. } if text.as_ref() == "71K" => Some((*x, *top)),
                    _ => None,
                });
                let (x, top) = number.expect("the size after the compaction");
                let marker = boxes(&drawing, LIGHT.text)[0].0.clone();
                assert!(x > marker.end);
                let graph = boxes(&drawing, LIGHT.slate);
                let beside = graph
                    .iter()
                    .filter(|(across, _)| across.end > x && across.start < x + 34.0);
                assert!(beside.clone().count() > 0);
                for (_, down) in beside {
                    assert!(down.start >= top + LINE_HEIGHT, "{down:?} under {top}");
                }
                let bottom = CONTEXT_BASE - 71_345.0 * (CONTEXT_BASE - CONTEXT_TOP) / 600_000.0;
                let dips = graph.iter().filter(|(_, down)| (down.end - 1.0 - bottom).abs() < 0.01);
                assert_eq!(dips.map(|(across, _)| across.start).collect::<Vec<_>>(), [marker.start]);
            },
        );
    }

    #[test]
    fn the_top_of_the_context_size_is_round_and_so_is_its_half() {
        for (tokens, top) in [
            (0, 1000),
            (999, 1000),
            (24_000, 30_000),
            (168_000, 200_000),
            (200_000, 200_000),
            (200_001, 300_000),
            (850_000, 1_000_000),
        ] {
            assert_eq!(round_context_size(tokens), top, "{tokens}");
        }
    }

    #[test]
    fn a_subagent_without_a_model_is_grey_and_a_group_of_several_models_slate() {
        let of = |id: &str, model: Option<&str>| ThreadDetail {
            model: model.map(str::to_owned),
            ..subagent(id, "Explore", vec![call("a", "Read", 0..MINUTE)])
        };
        let detail = session(vec![of("one", None), of("two", Some("a")), of("three", Some("bb"))]);
        with_artist(
            detail,
            None,
            true,
            |_| {},
            |artist| {
                assert_eq!(artist.colour_of_thread(0), LIGHT.others);
                assert_eq!(artist.colour_of_thread(1), LIGHT.data[1]);
                assert_eq!(artist.colour_of_thread(2), LIGHT.data[2]);
                assert_eq!(artist.colour_of_group(0), LIGHT.slate);
            },
        );
    }

    #[test]
    fn the_strip_dims_what_is_not_shown() {
        with_artist(
            afternoon(),
            None,
            false,
            |zoom| zoom.zoom(4.0, 0.5),
            |artist| {
                let dimmed = boxes(&artist.strip(), LIGHT.page.opacity(0.65));
                let x: Vec<_> = dimmed
                    .into_iter()
                    .map(|(x, _)| (x.start.round(), x.end.round()))
                    .collect();
                assert_eq!(x, [(0.0, 353.0), (588.0, 940.0)]);
            },
        );
    }

    #[test]
    fn a_session_with_nothing_in_it_can_be_drawn() {
        for threads in [vec![], vec![thread(ThreadId::Main)]] {
            for is_grouped in [true, false] {
                with_artist(
                    session(threads.clone()),
                    None,
                    is_grouped,
                    |_| {},
                    |artist| {
                        artist.strip();
                        artist.axis();
                        artist.context();
                        assert!(boxes(&artist.lanes(&(0.0..500.0)), LIGHT.others).is_empty());
                    },
                );
            }
        }
    }

    #[test]
    fn the_largest_session_is_drawn_with_no_more_marks_than_there_are_pixels() {
        const KINDS: usize = 6;
        let detail = largest();
        for factor in [1.0, 3.0, 50.0, 5000.0] {
            for is_grouped in [true, false] {
                with_artist(
                    detail.clone(),
                    None,
                    is_grouped,
                    |zoom| zoom.zoom(factor, 0.4),
                    |artist| {
                        let drawing = artist.lanes(&(0.0..artist.lanes.height()));
                        let rows = artist.lanes.rows().count() + artist.layout.groups().len();
                        let most = rows * WIDTH as usize * KINDS;
                        assert!(drawing.shapes().count() < most / 4, "{factor}");
                    },
                );
            }
        }
    }

    fn some_calls() -> impl Strategy<Value = Vec<ToolCallDetail>> {
        let made_up = (0..HOUR, prop_oneof![Just(0), 0..SECOND, 0..HOUR], 0..4);
        let calls = prop::collection::vec(made_up, 1..120);
        calls.prop_map(|calls| {
            let calls = calls.into_iter().enumerate().map(|(index, (start, length, outcome))| {
                let made_up = call(index.to_string(), "Read", start..start + length);
                match outcome {
                    0 => failed(made_up),
                    1 => unfinished(made_up),
                    _ => made_up,
                }
            });
            calls.collect()
        })
    }

    proptest! {
        #[test]
        fn every_failure_in_sight_is_drawn(calls in some_calls(), factor in 1.0..200.0, anchor in 0.0..1.0) {
            with_artist(session(vec![main_thread(calls)]), None, false, |zoom| zoom.zoom(factor, anchor), |artist| {
                let drawing = artist.lanes(&(0.0..60.0));
                let drawn = boxes(&drawing, LIGHT.failure_mark);
                for time in artist.layout.threads()[0].failures.spans.times() {
                    let start = artist.scale.pixel(time.start);
                    if start >= 0 && time.start as f64 <= artist.zoom.shown().end {
                        let middle = start as f32 + 0.5;
                        // One pixel can separate it from the failure before it.
                        let is_drawn = |x: f32| drawn.iter().any(|(drawn, _)| drawn.contains(&x));
                        prop_assert!(is_drawn(middle) || is_drawn(middle + 1.0), "{time:?}");
                    }
                }
                Ok(())
            })?;
        }

        #[test]
        fn nothing_is_drawn_beyond_the_ends_of_the_axis(
            calls in some_calls(),
            factor in 1.0..200.0,
            anchor in 0.0..1.0,
        ) {
            let drawing = lanes_of(session(vec![main_thread(calls)]), None, |zoom| zoom.zoom(factor, anchor));
            for shape in drawing.shapes() {
                if let Shape::Box { x, .. } = shape {
                    prop_assert!(x.start >= 0.0 && x.end <= WIDTH as f32 && x.start < x.end, "{shape:?}");
                }
            }
        }
    }
}
