#[cfg(test)]
mod tests;

use std::{cmp::Reverse, ops::Range};

use lustrum_format::{count, money, money_with_cents};
use lustrum_model::{Cost, Filter, Group, Overview, OverviewRequest, ProjectKey, StackBy};

use super::{
    UnknownTimeZone,
    bands::Bands,
    calendar::{Calendar, Phase, Span, ticks},
    details::{Details, Part},
    groups::names_of,
    picture::{Area, Canvas, Grid, LEAST_HEIGHT_IN_RING, Picture, Place, round_at_top},
    scale::{Scale, round_money},
    stack::stack,
    view::{Direction, Figure},
    zone_of,
};
use crate::{
    data::Slice,
    data_colours::ColourPlaces,
    ui::drawing::{LINE_HEIGHT, Shape, data_colour},
};

const TOP: f32 = 12.0;
const FOOT: f32 = 180.0;
const HEIGHT: f32 = 204.0;
const DATES_TOP: f32 = 187.0;
const LEFT: f32 = 40.0;
const SHARE_OF_BAR: f32 = 0.6;
const WIDEST_BAR: f32 = 40.0;
const GAP: f32 = 2.0;
const RADIUS: f32 = 3.0;
const LOWEST_BAR: f32 = 2.0;
const UNKNOWN_HEIGHT: f32 = 8.0;
const DISTANCE_OF_DATES: f32 = 52.0;
const DISTANCE_OF_LABELS: f32 = 6.0;
const MOST_LISTED: usize = 12;

#[derive(Debug, Clone)]
pub struct CostOverTime {
    filter: Filter,
    calendar: Calendar,
    /// Those with a colour of their own in its order, and then the others from the highest cost to the lowest.
    rows: Vec<Row>,
    kinds: Vec<Kind>,
    bars: Vec<Bar>,
    scale: Scale,
    is_by_model: bool,
}

#[derive(Debug, Clone)]
struct Row {
    group: Group,
    name: String,
    colour: Option<usize>,
    costs: Vec<Cost>,
    total: Cost,
}

/// One row with a colour of its own, or all others that have a known cost.
#[derive(Debug, Clone)]
struct Kind {
    rows: Range<usize>,
    name: String,
    colour: Option<usize>,
    total: Cost,
}

#[derive(Debug, Clone)]
struct Bar {
    cost: Cost,
    /// By the place of their kind, without those that cost nothing.
    parts: Vec<(usize, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CostMark {
    bar: usize,
    kind: Option<usize>,
}

pub(super) struct Entry<'a> {
    pub kind: usize,
    pub name: &'a str,
    pub colour: Option<usize>,
    pub amount: String,
}

impl CostOverTime {
    pub fn new(request: &OverviewRequest, overview: &Overview, places: &ColourPlaces) -> Result<Self, UnknownTimeZone> {
        let series = &overview.cost_over_time;
        let starts: Vec<_> = series.buckets.iter().map(|bucket| bucket.starts_at).collect();
        let calendar = Calendar::new(
            series.bucket_size,
            &starts,
            overview.period,
            request.now,
            &zone_of(&request.filter)?,
        );
        let names = names_of(series.stacks.iter().map(|stack| &stack.group));
        let rows = series.stacks.iter().zip(names).map(|(stack, name)| {
            let in_bar = |span: &Span| sum(stack.costs.get(span.buckets.clone()).unwrap_or_default());
            let costs: Vec<_> = calendar.spans.iter().map(in_bar).collect();
            Row {
                group: stack.group.clone(),
                name,
                colour: places.of(&stack.group),
                total: sum(&costs),
                costs,
            }
        });
        let mut rows: Vec<_> = rows.collect();
        rows.sort_by_key(|row| match row.colour {
            Some(place) => (0, place, Reverse(0)),
            None => (1, 0, Reverse(known(&row.total))),
        });
        let kinds = kinds_of(&rows);
        let bars = calendar.spans.iter().enumerate().map(|(bar, span)| {
            let buckets = series.buckets.get(span.buckets.clone()).unwrap_or_default();
            let costs: Vec<_> = buckets.iter().map(|bucket| bucket.cost).collect();
            let parts = kinds.iter().enumerate().filter_map(|(place, kind)| {
                let nanodollars = known(&cost_of(kind, &rows, bar));
                (nanodollars > 0).then_some((place, nanodollars))
            });
            Bar {
                cost: sum(&costs),
                parts: parts.collect(),
            }
        });
        let bars: Vec<_> = bars.collect();
        Ok(Self {
            filter: request.filter.clone(),
            scale: Scale::of_money(bars.iter().map(|bar| known(&bar.cost)).max().unwrap_or(0)),
            is_by_model: request.stack_by == StackBy::Model,
            calendar,
            rows,
            kinds,
            bars,
        })
    }

    pub fn title(&self) -> String {
        format!("Cost per {}", self.calendar.step.unit())
    }

    pub(super) fn is_by_model(&self) -> bool {
        self.is_by_model
    }

    pub(super) fn legend(&self) -> impl Iterator<Item = Entry<'_>> {
        self.kinds.iter().enumerate().map(|(place, kind)| Entry {
            kind: place,
            name: &kind.name,
            colour: kind.colour,
            amount: amount(&kind.total),
        })
    }

    pub(super) fn slice_of_kind(&self, kind: usize) -> Slice {
        let rows = self.kinds.get(kind).and_then(|kind| self.rows.get(kind.rows.clone()));
        let mut slice = Slice::default();
        for row in rows.unwrap_or_default() {
            match &row.group {
                Group::Model(model) => slice.models.push(model.clone()),
                Group::Project(project) => slice.projects.push(project.as_ref().map(|project| ProjectKey {
                    root_path: project.root_path.clone(),
                    host: project.host.clone(),
                })),
                _ => {}
            }
        }
        slice
    }

    fn highest(&self) -> Option<usize> {
        let bars = self.bars.iter().enumerate();
        let highest = bars.max_by_key(|(place, bar)| (known(&bar.cost), Reverse(*place)));
        let highest = highest.filter(|(_, bar)| known(&bar.cost) > 0);
        highest.map(|(place, _)| place)
    }

    fn has(&self, mark: CostMark) -> bool {
        self.bars.get(mark.bar).is_some_and(|bar| match mark.kind {
            Some(kind) => bar.parts.iter().any(|(place, _)| *place == kind),
            None => true,
        })
    }

    fn draw_bar(
        &self,
        place: usize,
        bands: &Bands,
        canvas: &Canvas,
        picture: &mut Picture<CostMark>,
    ) -> Option<Range<i32>> {
        let bar = self.bars.get(place)?;
        let foot = canvas.physical(FOOT);
        let (x, slot) = (bands.bar(place), bands.slot(place));
        let whole = CostMark { bar: place, kind: None };
        let mut top = foot;
        if !bar.parts.is_empty() {
            let room = foot - canvas.physical(TOP);
            let height = (f64::from(room) * self.scale.share(known(&bar.cost))).round() as i32;
            let height = height.max(canvas.physical(LOWEST_BAR));
            let costs: Vec<_> = bar.parts.iter().map(|(_, nanodollars)| *nanodollars).collect();
            let heights = stack(&costs, height, canvas.physical(GAP), canvas.physical(1.0));
            let mut reach = foot;
            for (part, ((kind, _), up)) in bar.parts.iter().zip(&heights).enumerate() {
                top = foot - up.end;
                let above = heights.get(part + 1).map_or(top - canvas.physical(GAP), |next| {
                    foot - i32::midpoint(up.end, next.start)
                });
                let area = canvas.area(x.clone(), top..foot - up.start);
                let is_top = part + 1 == heights.len();
                let radius = if is_top { round_corners(&area, RADIUS) } else { 0.0 };
                let colour = self.kinds.get(*kind).and_then(|kind| kind.colour);
                let shape = area.filled(data_colour(colour, canvas.colours), round_at_top(radius));
                picture.shapes.push(shape);
                picture.places.push(Place {
                    mark: CostMark {
                        kind: Some(*kind),
                        ..whole
                    },
                    reach: canvas.area(slot.clone(), above..reach),
                    area,
                });
                reach = above;
            }
        } else if bar.cost.nanodollars.is_none() {
            top = foot - canvas.physical(UNKNOWN_HEIGHT);
            let Area { x, y } = canvas.area(x.clone(), top..foot);
            picture.shapes.push(Shape::Ring {
                x,
                y,
                colour: canvas.colours.others,
                width: canvas.physical(1.0) as f32 / canvas.scale_factor,
                radius: 0.0,
                inside: None,
            });
        }
        picture.places.push(Place {
            mark: whole,
            reach: canvas.area(slot, 0..canvas.physical(HEIGHT)),
            area: canvas.area(x, top..foot),
        });
        Some(top..foot)
    }

    fn labels(&self, bands: &Bands, tops: &[f32], canvas: &Canvas) -> Vec<Shape> {
        let running = self.calendar.spans.iter().position(|span| span.phase == Phase::Running);
        let highest = self.highest();
        let amount = highest
            .and_then(|bar| self.bars.get(bar))
            .map(|bar| at_least(&bar.cost, "≥ ", money));
        let above = |bar: usize, text: String| Label::new(text, bar, bands, tops, canvas);
        let labels = match (highest.zip(amount), running) {
            (Some((highest, amount)), Some(running)) if highest == running => {
                vec![above(highest, format!("{amount} so far"))]
            }
            (Some((highest, amount)), Some(running)) => {
                let so_far = above(running, "so far".to_owned());
                let amount = above(highest, amount);
                match amount.start_beside(&so_far, canvas.width) {
                    Some(start) => vec![Label { start, ..amount }, so_far],
                    None => vec![amount],
                }
            }
            (Some((highest, amount)), None) => vec![above(highest, amount)],
            (None, Some(running)) => vec![above(running, "so far".to_owned())],
            (None, None) => Vec::new(),
        };
        let labels = labels.into_iter();
        labels
            .map(|label| canvas.text(label.text, label.start, label.top, canvas.colours.text))
            .collect()
    }
}

struct Label {
    text: String,
    start: f32,
    width: f32,
    top: f32,
}

impl Label {
    fn new(text: String, bar: usize, bands: &Bands, tops: &[f32], canvas: &Canvas) -> Self {
        let width = (canvas.measure)(&text);
        let start = canvas.beside_middle(bands.middle(bar) / canvas.scale_factor, width);
        let below = tops.iter().enumerate().filter(|(bar, _)| {
            let Area { x, .. } = canvas.area(bands.bar(*bar), 0..0);
            x.start < start + width && start < x.end
        });
        // The ring around a bar without any height would strike through the text.
        let lowest = FOOT - LEAST_HEIGHT_IN_RING;
        let highest = below.fold(lowest, |highest, (_, top)| highest.min(*top));
        Self {
            text,
            start,
            width,
            top: (highest - LINE_HEIGHT - 2.0).max(0.0),
        }
    }

    fn start_beside(&self, other: &Self, width: f32) -> Option<f32> {
        let left = other.start - DISTANCE_OF_LABELS - self.width;
        let right = other.start + other.width + DISTANCE_OF_LABELS;
        let is_apart = self.start <= left || self.start >= right || (self.top - other.top).abs() >= LINE_HEIGHT;
        if is_apart {
            Some(self.start)
        } else if left >= 0.0 {
            Some(left)
        } else {
            Some(right).filter(|right| right + self.width <= width)
        }
    }
}

impl Figure for CostOverTime {
    type Mark = CostMark;

    const ID: &'static str = "cost-over-time";
    const HEIGHT: f32 = HEIGHT;
    const LEAST_WIDTH: f32 = 240.0;

    fn summary(&self) -> String {
        let title = self.title();
        let Some(period) = self.calendar.period() else {
            return format!("{title}. Nothing was recorded");
        };
        let by = match (self.rows.is_empty(), self.is_by_model) {
            (true, _) => "",
            (false, true) => ", stacked by model",
            (false, false) => ", stacked by project",
        };
        let highest = self
            .highest()
            .and_then(|bar| self.bars.get(bar).zip(self.calendar.spans.get(bar)));
        let highest = highest.map_or_else(
            || "Nothing in it has a known cost above $0.00".to_owned(),
            |(bar, span)| {
                format!(
                    "The highest is {}, {}",
                    amount_in_words(&bar.cost),
                    self.calendar.words(span)
                )
            },
        );
        format!("{title}, {period}{by}. {highest}")
    }

    fn picture(&self, canvas: &Canvas) -> Picture<CostMark> {
        let amounts: Vec<_> = self
            .scale
            .amounts()
            .map(|amount| (self.scale.share(amount), round_money(amount)))
            .collect();
        let grid = Grid::new(canvas, LEFT, TOP..FOOT, &amounts);
        let mut picture = Picture {
            shapes: grid.shapes,
            places: Vec::new(),
        };
        let room = canvas.physical(grid.left)..canvas.physical_width();
        let bands = Bands::new(room, self.bars.len(), SHARE_OF_BAR, canvas.physical(WIDEST_BAR));
        let bars = (0..self.bars.len()).filter_map(|bar| self.draw_bar(bar, &bands, canvas, &mut picture));
        let tops: Vec<_> = bars.map(|heights| heights.start as f32 / canvas.scale_factor).collect();
        picture.shapes.extend(self.labels(&bands, &tops, canvas));
        let distance = bands.distance() / canvas.scale_factor;
        let dates = ticks(&self.calendar, distance, DISTANCE_OF_DATES).into_iter();
        picture.shapes.extend(
            dates.map(|tick| canvas.text_below(tick.label, bands.middle(tick.bar) / canvas.scale_factor, DATES_TOP)),
        );
        picture
    }

    fn first_stop(&self) -> Option<CostMark> {
        let bar = self.calendar.latest()?;
        Some(CostMark { bar, kind: None })
    }

    fn next(&self, mark: CostMark, direction: Direction) -> Option<CostMark> {
        let CostMark { bar, kind } = mark;
        let parts = &self.bars.get(bar)?.parts;
        let is_there = |bar: &usize| self.has(CostMark { bar: *bar, kind });
        let in_bar = |bar| CostMark { bar, kind };
        let in_kind = |(kind, _): &(usize, u64)| CostMark { bar, kind: Some(*kind) };
        match direction {
            Direction::Before => (0..bar).rev().find(is_there).map(in_bar),
            Direction::After => (bar + 1..self.bars.len()).find(is_there).map(in_bar),
            Direction::First => (0..self.bars.len()).find(is_there).map(in_bar),
            Direction::Last => (0..self.bars.len()).rev().find(is_there).map(in_bar),
            Direction::Above => parts
                .iter()
                .find(|(place, _)| kind.is_none_or(|kind| *place > kind))
                .map(in_kind),
            Direction::Below => {
                let kind = kind?;
                let below = parts.iter().rev().find(|(place, _)| *place < kind);
                Some(below.map_or(CostMark { bar, kind: None }, in_kind))
            }
        }
    }

    fn same(&self, earlier: &Self, mark: CostMark) -> Option<CostMark> {
        let bar = self.calendar.find(earlier.calendar.spans.get(mark.bar)?.starts_at)?;
        let kind = match mark.kind {
            None => None,
            Some(kind) => {
                let group = |figure: &Self, kind: &Kind| {
                    // All others stay what they are, whoever is among them.
                    kind.colour
                        .and_then(|_| Some(figure.rows.get(kind.rows.start)?.group.clone()))
                };
                let wanted = group(earlier, earlier.kinds.get(kind)?);
                Some(self.kinds.iter().position(|kind| group(self, kind) == wanted)?)
            }
        };
        Some(CostMark { bar, kind }).filter(|mark| self.has(*mark))
    }

    fn stop_after(&self, earlier: &Self, mark: CostMark) -> Option<CostMark> {
        let whole = CostMark { kind: None, ..mark };
        self.same(earlier, mark).or_else(|| self.same(earlier, whole))
    }

    fn name(&self, mark: CostMark) -> String {
        let Some((bar, span)) = self.bars.get(mark.bar).zip(self.calendar.spans.get(mark.bar)) else {
            return String::new();
        };
        let date = self.calendar.words(span);
        let date = match span.phase {
            Phase::Over => date,
            Phase::Running => format!("{date} so far"),
            Phase::ToCome => return format!("{date}, still to come"),
        };
        match mark.kind.and_then(|kind| self.kinds.get(kind)) {
            None => format!("{date}, {}", amount_in_words(&bar.cost)),
            Some(kind) => {
                format!(
                    "{date}, {}, {}",
                    kind.name,
                    amount_in_words(&cost_of(kind, &self.rows, mark.bar))
                )
            }
        }
    }

    fn details(&self, mark: CostMark) -> Details {
        let Some((bar, span)) = self.bars.get(mark.bar).zip(self.calendar.spans.get(mark.bar)) else {
            return Details::default();
        };
        let title = span.title();
        if span.phase == Phase::ToCome {
            return Details {
                title,
                note: Some("Still to come".to_owned()),
                ..Details::default()
            };
        }
        Details {
            title: if span.phase == Phase::Running {
                format!("{title}, so far")
            } else {
                title
            },
            amount: amount(&bar.cost),
            parts: self.parts_of(mark),
            is_by_model: self.is_by_model,
            note: note(&bar.cost),
        }
    }

    fn filter(&self) -> &Filter {
        &self.filter
    }

    fn id(&self, mark: CostMark) -> String {
        let starts_at = self.calendar.spans.get(mark.bar).map_or(0, |span| span.starts_at);
        let kind = mark.kind.and_then(|kind| self.kinds.get(kind));
        let part = kind.map(|kind| kind.colour.map_or("others", |_| kind.name.as_str()));
        format!("{starts_at} {}", part.unwrap_or_default())
    }

    fn slice(&self, mark: CostMark) -> Slice {
        let span = self.calendar.spans.get(mark.bar);
        let hour = span.and_then(|span| span.hour.as_ref());
        Slice {
            dates: span.map(|span| span.dates),
            hours: hour.map(|hour| hour.hour).into_iter().collect(),
            ..mark.kind.map(|kind| self.slice_of_kind(kind)).unwrap_or_default()
        }
    }
}

impl CostOverTime {
    fn parts_of(&self, mark: CostMark) -> Vec<Part> {
        let used = self.rows.iter().enumerate().filter_map(|(place, row)| {
            let cost = row.costs.get(mark.bar)?;
            (*cost != Cost::ZERO).then_some((place, row, cost))
        });
        let mut used: Vec<_> = used.collect();
        used.sort_by_key(|(_, row, cost)| (row.colour.is_none(), row.colour, Reverse(known(cost))));

        let meant = mark.kind.and_then(|kind| self.kinds.get(kind));
        let others = meant.filter(|kind| kind.colour.is_none());
        if let Some(others) = others {
            used.retain(|(place, ..)| !others.rows.contains(place));
        }
        let most = MOST_LISTED - usize::from(others.is_some());
        let rest = if used.len() > most {
            used.split_off(most - 1)
        } else {
            Vec::new()
        };
        let listed = used.into_iter().map(|(place, row, cost)| Part {
            colour: row.colour,
            name: row.name.clone(),
            amount: amount(cost),
            is_meant: meant.is_some_and(|kind| kind.rows.contains(&place)),
        });
        let mut parts: Vec<_> = listed.collect();
        if let Some(others) = others {
            let place = parts.partition_point(|part| part.colour.is_some());
            let others = Part {
                colour: None,
                name: others.name.clone(),
                amount: amount(&cost_of(others, &self.rows, mark.bar)),
                is_meant: true,
            };
            parts.insert(place, others);
        }
        if !rest.is_empty() {
            let costs: Vec<_> = rest.iter().map(|(_, _, cost)| **cost).collect();
            parts.push(Part {
                colour: None,
                name: format!("{} more", rest.len()),
                amount: amount(&sum(&costs)),
                is_meant: false,
            });
        }
        parts
    }
}

fn kinds_of(rows: &[Row]) -> Vec<Kind> {
    let own = rows.partition_point(|row| row.colour.is_some());
    let kinds = rows.iter().enumerate().take(own).map(|(place, row)| Kind {
        rows: place..place + 1,
        name: row.name.clone(),
        colour: row.colour,
        total: row.total,
    });
    let others: Vec<_> = rows.iter().skip(own).take_while(|row| known(&row.total) > 0).collect();
    let totals: Vec<_> = others.iter().map(|row| row.total).collect();
    let others = Kind {
        rows: own..own + others.len(),
        name: match others.as_slice() {
            [one] => one.name.clone(),
            others => format!("{} others", others.len()),
        },
        colour: None,
        total: sum(&totals),
    };
    kinds.chain([others]).filter(|kind| known(&kind.total) > 0).collect()
}

fn cost_of(kind: &Kind, rows: &[Row], bar: usize) -> Cost {
    let rows = rows.get(kind.rows.clone()).unwrap_or_default();
    let costs: Vec<_> = rows.iter().filter_map(|row| row.costs.get(bar)).copied().collect();
    sum(&costs)
}

fn known(cost: &Cost) -> u64 {
    cost.nanodollars.unwrap_or(0)
}

fn sum(costs: &[Cost]) -> Cost {
    let nanodollars = costs.iter().map(known).fold(0, u64::saturating_add);
    let unpriced_tokens = costs
        .iter()
        .map(|cost| cost.unpriced_tokens)
        .fold(0, u64::saturating_add);
    let is_unknown = nanodollars == 0 && costs.iter().any(|cost| cost.nanodollars.is_none());
    Cost {
        nanodollars: (!is_unknown).then_some(nanodollars),
        unpriced_tokens,
    }
}

fn at_least(cost: &Cost, sign: &str, write: fn(u64) -> String) -> String {
    match cost.nanodollars {
        None => "No price".to_owned(),
        Some(nanodollars) if cost.unpriced_tokens > 0 => format!("{sign}{}", write(nanodollars)),
        Some(nanodollars) => write(nanodollars),
    }
}

fn amount(cost: &Cost) -> String {
    at_least(cost, "≥ ", money_with_cents)
}

fn amount_in_words(cost: &Cost) -> String {
    match cost.nanodollars {
        None => format!("{} tokens without a known price", count(cost.unpriced_tokens)),
        Some(_) => at_least(cost, "at least ", money_with_cents),
    }
}

fn note(cost: &Cost) -> Option<String> {
    let tokens = count(cost.unpriced_tokens);
    match (cost.nanodollars, cost.unpriced_tokens) {
        (_, 0) => None,
        (Some(_), _) => Some(format!("Without {tokens} tokens that have no known price")),
        (None, _) => Some(format!("{tokens} tokens have no known price")),
    }
}

fn round_corners(Area { x, y }: &Area, radius: f32) -> f32 {
    radius.min(y.end - y.start).min((x.end - x.start) / 4.0)
}
