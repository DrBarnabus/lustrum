use gpui_kit::{
    App, BorderStyle, Bounds, Corners, Hsla, Path, PathBuilder, Pixels, Point, ShapedLine, SharedString, TextAlign,
    TextRun, Window, fill, point, px, quad, size, transparent_black,
};

use super::drawing::{Align, Drawing, Shape};

const TEXT_SIZE: Pixels = px(11.);
const LINE_HEIGHT: Pixels = px(14.);

pub fn paint(drawing: Drawing, axis: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let origin = whole_pixels(axis.origin, window.scale_factor());
    for layer in drawing.layers {
        window.paint_layer(|window| {
            for shape in layer {
                paint_shape(shape, origin, axis.size.width, window, cx);
            }
        });
    }
}

pub fn whole_pixels(origin: Point<Pixels>, scale_factor: f32) -> Point<Pixels> {
    origin.map(|at| px((at.as_f32() * scale_factor).round() / scale_factor))
}

fn paint_shape(shape: Shape, origin: Point<Pixels>, width: Pixels, window: &mut Window, cx: &mut App) {
    let at = |x: f32, y: f32| origin + point(px(x), px(y));
    match shape {
        Shape::Box { x, y, colour, radius } => {
            let bounds = Bounds::from_corners(at(x.start, y.start), at(x.end, y.end));
            window.paint_quad(fill(bounds, colour).corner_radii(px(radius)));
        }
        Shape::Ring {
            x,
            y,
            colour,
            width,
            radius,
            inside,
        } => {
            let bounds = Bounds::from_corners(at(x.start, y.start), at(x.end, y.end));
            window.paint_quad(quad(
                bounds,
                Corners::all(px(radius)),
                inside.unwrap_or(transparent_black()),
                px(width),
                colour,
                BorderStyle::Solid,
            ));
        }
        Shape::Polygon { points, colour } => {
            if let Some(path) = path(PathBuilder::fill(), &points, true, at) {
                window.paint_path(path, colour);
            }
        }
        Shape::Line { points, width, colour } => {
            if let Some(path) = path(PathBuilder::stroke(px(width)), &points, false, at) {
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
                Align::MiddleWithinAxis => (px(x) - line.width() / 2.).min(width - line.width()).max(px(0.)),
                Align::Right => px(x) - line.width(),
            };
            let corner = origin + point(left, px(top));
            if let Some(background) = background {
                window.paint_quad(fill(Bounds::new(corner, size(line.width(), LINE_HEIGHT)), background));
            }
            let painted = line.paint(corner, LINE_HEIGHT, TextAlign::Left, None, window, cx);
            if let Err(error) = painted {
                tracing::warn!("could not draw a text of the timeline: {error}");
            }
        }
    }
}

fn path(
    mut builder: PathBuilder,
    points: &[(f32, f32)],
    is_closed: bool,
    at: impl Fn(f32, f32) -> Point<Pixels>,
) -> Option<Path> {
    let points: Vec<_> = points.iter().map(|(x, y)| at(*x, *y)).collect();
    builder.add_polygon(&points, is_closed);
    let path = builder.build();
    path.inspect_err(|error| tracing::warn!("could not build a path of the timeline: {error}"))
        .ok()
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
