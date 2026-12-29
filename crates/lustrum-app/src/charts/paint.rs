use gpui_kit::{
    App, BorderStyle, Bounds, Corners, Hsla, Pixels, Point, ShapedLine, SharedString, TextAlign, TextRun, Window, fill,
    point, px, quad, transparent_black,
};

use super::picture::{Area, LINE_HEIGHT, Shape};

const TEXT_SIZE: Pixels = px(11.);

/// `origin` is the left top corner of the chart.
pub fn paint(shapes: &[Shape], origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    for shape in shapes {
        match shape {
            Shape::Box { area, colour, radii } => {
                let (top, foot) = (px(radii.0), px(radii.1));
                let corners = Corners {
                    top_left: top,
                    top_right: top,
                    bottom_left: foot,
                    bottom_right: foot,
                };
                window.paint_quad(fill(bounds_of(area, origin), *colour).corner_radii(corners));
            }
            Shape::Outline {
                area,
                colour,
                width,
                radius,
            } => window.paint_quad(quad(
                bounds_of(area, origin),
                Corners::all(px(*radius)),
                transparent_black(),
                px(*width),
                *colour,
                BorderStyle::Solid,
            )),
            Shape::Text { text, x, top, colour } => {
                let line = shape_text(text.clone(), *colour, window);
                let corner = origin + point(px(*x), px(*top));
                if let Err(error) = line.paint(corner, px(LINE_HEIGHT), TextAlign::Left, None, window, cx) {
                    tracing::warn!("could not draw a text of a chart: {error}");
                }
            }
        }
    }
}

pub fn bounds_of(Area { x, y }: &Area, origin: Point<Pixels>) -> Bounds<Pixels> {
    let corner = |x: f32, y: f32| origin + point(px(x), px(y));
    Bounds::from_corners(corner(x.start, y.start), corner(x.end, y.end))
}

/// The physical pixel that everything is counted from, so that every edge is sharp.
pub fn whole_pixels(origin: Point<Pixels>, scale_factor: f32) -> Point<Pixels> {
    origin.map(|at| px((at.as_f32() * scale_factor).round() / scale_factor))
}

/// In the font of the element that is being drawn.
pub fn width_of(text: &str, window: &Window) -> f32 {
    shape_text(text.to_owned().into(), transparent_black(), window)
        .width()
        .as_f32()
}

fn shape_text(text: SharedString, colour: Hsla, window: &Window) -> ShapedLine {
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
