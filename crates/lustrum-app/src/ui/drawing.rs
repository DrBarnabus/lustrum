use std::{fmt::Display, ops::Range, sync::Once};

use gpui_kit::{
    App, BorderStyle, Bounds, Corners, Div, Hsla, LineCap, LineJoin, Path, PathBuilder, PathStyle, Pixels, Point,
    ShapedLine, SharedString, StrokeOptions, Styled, TextAlign, TextRun, Window, div, fill, point, px, quad, size,
    transparent_black,
};

use super::Colours;

const TEXT_SIZE: Pixels = px(11.);
pub const LINE_HEIGHT: f32 = 14.0;
pub const ASCENT: f32 = 11.0;

/// In pixels from the left top corner of what is drawn.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Box {
        x: Range<f32>,
        y: Range<f32>,
        colour: Hsla,
        corners: Corners<f32>,
    },
    Ring {
        x: Range<f32>,
        y: Range<f32>,
        colour: Hsla,
        width: f32,
        radius: f32,
        inside: Option<Hsla>,
    },
    Polygon {
        points: Vec<(f32, f32)>,
        colour: Hsla,
    },
    Line {
        points: Vec<(f32, f32)>,
        width: f32,
        colour: Hsla,
        has_round_ends: bool,
    },
    Text {
        text: SharedString,
        x: f32,
        top: f32,
        align: Align,
        colour: Hsla,
        drop_if_wider_than: f32,
        background: Option<Hsla>,
    },
}

impl Shape {
    pub fn plain(x: Range<f32>, y: Range<f32>, colour: Hsla) -> Self {
        let corners = Corners::default();
        Self::Box { x, y, colour, corners }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    MiddleWithinWidth,
    Right,
}

/// From back to front.
pub fn paint(shapes: impl IntoIterator<Item = Shape>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let origin = whole_pixels(bounds.origin, window.scale_factor());
    for shape in shapes {
        paint_shape(shape, origin, bounds.size.width, window, cx);
    }
}

fn paint_shape(shape: Shape, origin: Point<Pixels>, room: Pixels, window: &mut Window, cx: &mut App) {
    match shape {
        Shape::Box { x, y, colour, corners } => {
            window.paint_quad(fill(bounds_of(&x, &y, origin), colour).corner_radii(corners.map(|radius| px(*radius))));
        }
        Shape::Ring {
            x,
            y,
            colour,
            width,
            radius,
            inside,
        } => window.paint_quad(quad(
            bounds_of(&x, &y, origin),
            Corners::all(px(radius)),
            inside.unwrap_or(transparent_black()),
            px(width),
            colour,
            BorderStyle::Solid,
        )),
        Shape::Polygon { points, colour } => {
            if let Some(path) = path(PathBuilder::fill(), &points, true, origin) {
                window.paint_path(path, colour);
            }
        }
        Shape::Line {
            points,
            width,
            colour,
            has_round_ends,
        } => {
            if let Some(path) = path(stroke(width, has_round_ends), &points, false, origin) {
                window.paint_path(path, colour);
            }
        }
        Shape::Text {
            text,
            x,
            top,
            align,
            colour,
            drop_if_wider_than,
            background,
        } => {
            let line = shape_text(text, colour, window);
            if line.width() > px(drop_if_wider_than) {
                return;
            }
            let left = match align {
                Align::Left => px(x),
                Align::MiddleWithinWidth => (px(x) - line.width() / 2.).min(room - line.width()).max(px(0.)),
                Align::Right => px(x) - line.width(),
            };
            let corner = origin + point(left, px(top));
            if let Some(background) = background {
                window.paint_quad(fill(
                    Bounds::new(corner, size(line.width(), px(LINE_HEIGHT))),
                    background,
                ));
            }
            if let Err(error) = line.paint(corner, px(LINE_HEIGHT), TextAlign::Left, None, window, cx) {
                static IS_REPORTED: Once = Once::new();
                report_once(&IS_REPORTED, "could not draw a text", &error);
            }
        }
    }
}

pub fn bounds_of(x: &Range<f32>, y: &Range<f32>, origin: Point<Pixels>) -> Bounds<Pixels> {
    let corner = |x: f32, y: f32| origin + point(px(x), px(y));
    Bounds::from_corners(corner(x.start, y.start), corner(x.end, y.end))
}

pub fn whole_pixels(origin: Point<Pixels>, scale_factor: f32) -> Point<Pixels> {
    origin.map(|at| px((at.as_f32() * scale_factor).round() / scale_factor))
}

pub fn width_of(text: &str, window: &Window) -> f32 {
    shape_text(text.to_owned().into(), transparent_black(), window)
        .width()
        .as_f32()
}

pub fn data_colour(place: Option<usize>, colours: &Colours) -> Hsla {
    let colour = place.and_then(|place| colours.data.get(place));
    colour.copied().unwrap_or(colours.others)
}

pub fn square(colour: Hsla) -> Div {
    div().flex_none().size(px(9.)).rounded(px(2.)).bg(colour)
}

fn stroke(width: f32, has_round_ends: bool) -> PathBuilder {
    PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: if has_round_ends { LineCap::Round } else { LineCap::Butt },
        // A mitre would lead beyond a sharp peak, as if its value were higher.
        line_join: LineJoin::Round,
        ..StrokeOptions::default()
    }))
}

fn path(mut builder: PathBuilder, points: &[(f32, f32)], is_closed: bool, origin: Point<Pixels>) -> Option<Path> {
    let points: Vec<_> = points.iter().map(|(x, y)| origin + point(px(*x), px(*y))).collect();
    builder.add_polygon(&points, is_closed);
    let path = builder.build();
    path.inspect_err(|error| {
        static IS_REPORTED: Once = Once::new();
        report_once(&IS_REPORTED, "could not build a path", error);
    })
    .ok()
}

/// Drawing fails anew in every frame. The error is GPUI's and could quote the text, so it is only logged at debug level.
fn report_once(is_reported: &Once, what: &str, error: &dyn Display) {
    is_reported.call_once(|| {
        tracing::warn!("{what}");
        tracing::debug!("{what}: {error}");
    });
}

fn shape_text(text: SharedString, colour: Hsla, window: &Window) -> ShapedLine {
    // A line of text can't have breaks in it.
    let text = if text.contains(['\n', '\r']) {
        text.replace(['\n', '\r'], " ").into()
    } else {
        text
    };
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(text, TEXT_SIZE, &[run], None)
}
