use std::ops::Range;

use gpui_kit::{Bounds, Corners, Hsla, Pixels, Point, SharedString};

use super::scale::Scale;
use crate::ui::{
    Colours,
    drawing::{ASCENT, Align, Shape, bounds_of},
};

const RING_DISTANCE: f32 = 4.0;
pub const LEAST_HEIGHT_IN_RING: f32 = 4.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub x: Range<f32>,
    pub y: Range<f32>,
}

impl Area {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.x.contains(&x) && self.y.contains(&y)
    }

    fn distance_from_middle(&self, x: f32, y: f32) -> f32 {
        let middle = |edges: &Range<f32>| f32::midpoint(edges.start, edges.end);
        (x - middle(&self.x)).hypot(y - middle(&self.y))
    }

    pub fn bounds(&self, origin: Point<Pixels>) -> Bounds<Pixels> {
        bounds_of(&self.x, &self.y, origin)
    }

    pub fn filled(&self, colour: Hsla, corners: Corners<f32>) -> Shape {
        let Self { x, y } = self.clone();
        Shape::Box { x, y, colour, corners }
    }

    pub fn circle(&self, colour: Hsla) -> Shape {
        self.filled(colour, Corners::all((self.x.end - self.x.start) / 2.0))
    }

    /// Of a bar that is round at its top.
    pub fn radius_that_fits(&self, radius: f32) -> f32 {
        let Self { x, y } = self;
        radius.min(y.end - y.start).min((x.end - x.start) / 4.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Place<K> {
    pub mark: K,
    /// Pointing in here means the mark, unless an earlier place is there as well.
    pub reach: Area,
    pub area: Area,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picture<K> {
    /// From back to front.
    pub shapes: Vec<Shape>,
    pub places: Vec<Place<K>>,
    /// Of several places at a pointer, the one whose middle is nearest is meant instead of the first.
    pub is_nearest_meant: bool,
}

impl<K> Default for Picture<K> {
    fn default() -> Self {
        Self {
            shapes: Vec::new(),
            places: Vec::new(),
            is_nearest_meant: false,
        }
    }
}

impl<K: Copy + PartialEq> Picture<K> {
    pub fn at(&self, x: f32, y: f32) -> Option<K> {
        let mut there = self.places.iter().filter(|place| place.reach.contains(x, y));
        let place = if self.is_nearest_meant {
            // The later one of two at the same place is drawn over the other.
            let distance = |place: &&Place<K>| place.area.distance_from_middle(x, y);
            there
                .rev()
                .min_by(|one, other| distance(one).total_cmp(&distance(other)))
        } else {
            there.next()
        };
        place.map(|place| place.mark)
    }

    pub fn ring(&self, mark: K) -> Option<Area> {
        let Area { x, y } = &self.places.iter().find(|place| place.mark == mark)?.area;
        let top = y.start.min(y.end - LEAST_HEIGHT_IN_RING) - RING_DISTANCE;
        Some(Area {
            x: x.start - RING_DISTANCE..x.end + RING_DISTANCE,
            y: top..y.end + RING_DISTANCE,
        })
    }
}

pub struct Canvas<'a> {
    pub width: f32,
    pub height: f32,
    pub scale_factor: f32,
    pub colours: &'static Colours,
    pub measure: &'a dyn Fn(&str) -> f32,
}

impl Canvas<'_> {
    pub fn physical(&self, length: f32) -> i32 {
        (length * self.scale_factor).round() as i32
    }

    pub fn physical_width(&self) -> i32 {
        self.physical(self.width).max(1)
    }

    pub fn area(&self, x: Range<i32>, y: Range<i32>) -> Area {
        let logical =
            |pixels: Range<i32>| pixels.start as f32 / self.scale_factor..pixels.end as f32 / self.scale_factor;
        Area {
            x: logical(x),
            y: logical(y),
        }
    }

    /// Its edges are on whole physical pixels, or a circle in it wouldn't be round.
    pub fn around(&self, (x, y): (f32, f32), diameter: f32) -> Area {
        let size = self.physical(diameter).max(1);
        let from = |middle: f32| {
            let start = (middle * self.scale_factor - size as f32 / 2.0).round() as i32;
            start..start + size
        };
        self.area(from(x), from(y))
    }

    pub fn line(&self, x: Range<f32>, y: f32, colour: Hsla) -> Shape {
        let top = self.physical(y);
        let thickness = self.physical(1.0).max(1);
        let area = self.area(self.physical(x.start)..self.physical(x.end), top..top + thickness);
        area.filled(colour, Corners::default())
    }

    pub fn text(&self, text: impl Into<SharedString>, x: f32, top: f32, colour: Hsla) -> Shape {
        Shape::Text {
            text: text.into(),
            x,
            top,
            align: Align::Left,
            colour,
            drop_if_wider_than: f32::INFINITY,
            background: None,
        }
    }

    pub fn text_below(&self, text: String, middle: f32, top: f32) -> Shape {
        let width = (self.measure)(&text);
        self.text(text, self.beside_middle(middle, width), top, self.colours.quiet_text)
    }

    pub fn beside_middle(&self, middle: f32, width: f32) -> f32 {
        (middle - width / 2.0).min(self.width - width).max(0.0)
    }
}

pub struct Grid {
    pub left: f32,
    pub shapes: Vec<Shape>,
}

impl Grid {
    const GAP: f32 = 8.0;

    pub fn new(
        canvas: &Canvas,
        least_left: f32,
        heights: Range<f32>,
        scale: &Scale,
        write: impl Fn(u64) -> String,
    ) -> Self {
        let amounts = scale.amounts().map(|amount| (scale.share(amount), write(amount)));
        let amounts: Vec<_> = amounts.collect();
        let widths: Vec<_> = amounts.iter().map(|(_, text)| (canvas.measure)(text)).collect();
        let left = widths
            .iter()
            .fold(least_left, |left, width| left.max((width + Self::GAP).ceil()));
        let mut shapes = Vec::new();
        for ((share, text), width) in amounts.into_iter().zip(widths) {
            let y = heights.end - (heights.end - heights.start) * share as f32;
            let colour = if share == 0.0 {
                canvas.colours.strong_line
            } else {
                canvas.colours.hairline
            };
            shapes.push(canvas.line(left..canvas.width, y, colour));
            let x = left - Self::GAP - width;
            shapes.push(canvas.text(text, x, y + 4.0 - ASCENT, canvas.colours.quiet_text));
        }
        Self { left, shapes }
    }
}

pub fn round_at_top(radius: f32) -> Corners<f32> {
    Corners {
        top_left: radius,
        top_right: radius,
        ..Corners::default()
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use crate::ui::LIGHT;

    pub fn canvas(width: f32, scale_factor: f32) -> Canvas<'static> {
        Canvas {
            width,
            height: 204.0,
            scale_factor,
            colours: &LIGHT,
            measure: &|text| 6.0 * text.chars().count() as f32,
        }
    }

    pub fn texts<K>(picture: &Picture<K>) -> Vec<&str> {
        let texts = picture.shapes.iter().filter_map(|shape| match shape {
            Shape::Text { text, .. } => Some(text.as_ref()),
            _ => None,
        });
        texts.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::canvas, *};

    #[test]
    fn the_earlier_of_two_places_is_meant() {
        let place = |mark, y: Range<f32>| Place {
            mark,
            reach: Area {
                x: 0.0..10.0,
                y: y.clone(),
            },
            area: Area { x: 2.0..8.0, y },
        };
        let picture = Picture {
            shapes: Vec::new(),
            places: vec![place('a', 5.0..10.0), place('b', 0.0..20.0)],
            is_nearest_meant: false,
        };
        assert_eq!(picture.at(5.0, 7.0), Some('a'));
        assert_eq!(picture.at(5.0, 12.0), Some('b'));
        assert_eq!(picture.at(10.0, 7.0), None);
        assert_eq!(
            picture.ring('b').unwrap(),
            Area {
                x: -2.0..12.0,
                y: -4.0..24.0
            }
        );
        assert_eq!(picture.ring('c'), None);
    }

    #[test]
    fn long_amounts_get_more_room() {
        let canvas = canvas(600.0, 1.0);
        let grid = |amount: &str| Grid::new(&canvas, 40.0, 12.0..180.0, &Scale::of_counts(1), |_| amount.to_owned());
        assert_eq!(grid("$120").left, 40.0);
        assert_eq!(grid("$120,000").left, 56.0);
    }

    #[test]
    fn a_line_is_on_whole_physical_pixels() {
        for scale_factor in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let canvas = canvas(600.0, scale_factor);
            let Shape::Box { x, y, .. } = canvas.line(40.0..600.0, 12.3, canvas.colours.hairline) else {
                panic!("a line is a box");
            };
            for edge in [x.start, x.end, y.start, y.end] {
                let physical = edge * scale_factor;
                assert!(
                    (physical - physical.round()).abs() < 1e-3,
                    "{physical} at {scale_factor}"
                );
            }
        }
    }
}
