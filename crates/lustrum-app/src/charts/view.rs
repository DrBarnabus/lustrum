use std::fmt::Debug;

use gpui_kit::{
    Action, AnyView, App, AvailableSpace, Bounds, Context, CursorStyle, DispatchPhase, Entity, EventEmitter,
    FocusHandle, Hitbox, HitboxBehavior, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseExitEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, Role, SharedString, StatefulInteractiveElement,
    Styled, TestSupportExt, Window, canvas, div, point, px,
};

use super::{
    CONTEXT, ClickMark, FirstMark, LastMark, MarkAbove, MarkAfter, MarkBefore, MarkBelow,
    details::Details,
    picture::{Area, Canvas, Picture},
};
use crate::{
    data::Slice,
    ui::{
        ActiveColours, ScrollIntoView, TextStyles,
        drawing::{Shape, paint, whole_pixels, width_of},
        hover::{Hover, Hoverable, show_text, text_about},
        size,
    },
};

const RING_RADIUS: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Before,
    After,
    Above,
    Below,
    First,
    Last,
}

impl Direction {
    pub fn next(self, from: usize, count: usize) -> Option<usize> {
        let last = count.checked_sub(1)?;
        match self {
            Self::Before => from.checked_sub(1),
            Self::After => Some(from + 1).filter(|next| *next <= last),
            Self::First => Some(0),
            Self::Last => Some(last),
            Self::Above | Self::Below => None,
        }
    }
}

/// What a chart shows, worked out from an answer of the service. It knows nothing of windows.
pub trait Figure: 'static {
    /// One of the marks, which only means something to the figure that it came from.
    type Mark: Copy + PartialEq + Debug;
    /// What a click tells whoever shows the chart.
    type Click: 'static;

    /// Less if whatever contains the chart has less room for it.
    const HEIGHT: f32;
    const LEAST_WIDTH: f32;

    /// Tells it from the other charts of its page.
    fn chart_id(&self) -> &'static str;
    fn summary(&self) -> String;
    fn picture(&self, canvas: &Canvas) -> Picture<Self::Mark>;
    fn first_stop(&self) -> Option<Self::Mark>;
    fn next(&self, mark: Self::Mark, direction: Direction) -> Option<Self::Mark>;
    /// The mark that stands for the same as one of an earlier figure.
    fn same(&self, earlier: &Self, mark: Self::Mark) -> Option<Self::Mark>;
    fn stop_after(&self, earlier: &Self, mark: Self::Mark) -> Option<Self::Mark> {
        self.same(earlier, mark)
    }
    fn name(&self, mark: Self::Mark) -> String;
    fn details(&self, mark: Self::Mark) -> Details;
    /// What a mark is, whatever its numbers are.
    fn id(&self, mark: Self::Mark) -> String;
    /// `None` if nothing can be behind the mark, such as one that the filter leaves out.
    fn click(&self, mark: Self::Mark) -> Option<Self::Click>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clicked<C = Slice>(pub C);

impl<F: Figure> EventEmitter<Clicked<F::Click>> for Chart<F> {}

pub struct Chart<F: Figure> {
    figure: F,
    picture: Picture<F::Mark>,
    bounds: Bounds<Pixels>,
    /// Where the keyboard is, or was when the chart last had the focus.
    current: Option<F::Mark>,
    hover: Hover<F::Mark>,
    pressed: Option<F::Mark>,
    focus: FocusHandle,
}

impl<F: Figure> Hoverable for Chart<F> {
    type Target = F::Mark;

    fn hover(&mut self) -> &mut Hover<F::Mark> {
        &mut self.hover
    }

    fn target_at(&self, pointer: Point<Pixels>, _: &Window) -> Option<F::Mark> {
        let from_corner = pointer - self.bounds.origin;
        self.picture.at(from_corner.x.as_f32(), from_corner.y.as_f32())
    }
}

impl<F: Figure> Chart<F> {
    pub fn new(figure: F, cx: &mut Context<Self>) -> Self {
        Self {
            figure,
            picture: Picture::default(),
            bounds: Bounds::default(),
            current: None,
            hover: Hover::new(),
            pressed: None,
            focus: cx.focus_handle(),
        }
    }

    pub fn figure(&self) -> &F {
        &self.figure
    }

    /// Whatever is pointed at or has the focus stays, if the new figure has it as well.
    pub fn set_figure(&mut self, figure: F, cx: &mut Context<Self>) {
        let same = |mark: Option<F::Mark>| figure.same(&self.figure, mark?);
        self.current = self.current.and_then(|mark| figure.stop_after(&self.figure, mark));
        self.pressed = same(self.pressed);
        self.hover.renew(same(self.hover.target()));
        // The mouse may do something before the new figure is drawn.
        self.picture.places.retain_mut(|place| {
            let mark = same(Some(place.mark));
            place.mark = mark.unwrap_or(place.mark);
            mark.is_some()
        });
        self.figure = figure;
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    fn stop(&self, window: &Window) -> Option<F::Mark> {
        let is_focused = self.focus.is_focused(window);
        self.current.or_else(|| self.figure.first_stop()).filter(|_| is_focused)
    }

    fn go(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let Some(from) = self.current.or_else(|| self.figure.first_stop()) else {
            return;
        };
        self.current = Some(self.figure.next(from, direction).unwrap_or(from));
        cx.notify();
    }

    fn click(&mut self, mark: F::Mark, cx: &mut Context<Self>) {
        self.current = Some(mark);
        if let Some(click) = self.figure.click(mark) {
            cx.emit(Clicked(click));
        }
        cx.notify();
    }

    fn draw(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &App) {
        let measure = |text: &str| width_of(text, window);
        self.picture = self.figure.picture(&Canvas {
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
            scale_factor: window.scale_factor(),
            colours: cx.colours(),
            measure: &measure,
        });
        self.bounds = bounds;
        // Otherwise the focus would move to whatever comes first in the next figure.
        self.current = self.stop(window).or(self.current);
    }

    fn explained(&self, window: &Window) -> Option<F::Mark> {
        if window.last_input_was_keyboard() {
            self.stop(window)
        } else {
            self.hover.explained()
        }
    }

    fn ring(&self, window: &Window, cx: &App) -> Option<Shape> {
        let mark = self.stop(window).filter(|_| window.last_input_was_keyboard())?;
        let width = size::FOCUS_RING_WIDTH.as_f32();
        let Area { x, y } = self.picture.ring(mark)?;
        Some(Shape::Ring {
            x,
            y,
            colour: cx.colours().accent,
            width,
            radius: RING_RADIUS,
            inside: None,
        })
    }
}

#[cfg(test)]
impl<F: Figure> Chart<F> {
    pub fn place_of(&self, name: &str) -> Option<Point<Pixels>> {
        let place = self
            .picture
            .places
            .iter()
            .find(|place| self.figure.name(place.mark) == name)?;
        Some(place.area.bounds(self.bounds.origin).origin)
    }

    pub fn explained_name(&self) -> Option<String> {
        self.hover.shown().map(|mark| self.figure.name(mark))
    }
}

impl<F: Figure> Render for Chart<F> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_reachable = self.figure.first_stop().is_some();
        let stop = self.stop(window).map(|mark| {
            let name = SharedString::from(self.figure.name(mark));
            let area = self.picture.ring(mark).unwrap_or(Area {
                x: 0.0..1.0,
                y: 0.0..1.0,
            });
            let bounds = area.bounds(Point::default());
            // A screen reader takes another ID for another mark.
            div()
                .id(SharedString::from(self.figure.id(mark)))
                .test_support()
                .role(if self.figure.click(mark).is_some() {
                    Role::Button
                } else {
                    Role::Label
                })
                .aria_label(name)
                .aria_active_descendant()
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width)
                .h(bounds.size.height)
        });
        let chart = cx.entity();
        div()
            .id(self.figure.chart_id())
            .test_support()
            .role(Role::Group)
            .aria_label(self.figure.summary())
            .key_context(CONTEXT)
            .track_focus(&self.focus.clone().tab_stop(is_reachable))
            .on_action(going::<MarkBefore, F>(Direction::Before, &chart))
            .on_action(going::<MarkAfter, F>(Direction::After, &chart))
            .on_action(going::<MarkAbove, F>(Direction::Above, &chart))
            .on_action(going::<MarkBelow, F>(Direction::Below, &chart))
            .on_action(going::<FirstMark, F>(Direction::First, &chart))
            .on_action(going::<LastMark, F>(Direction::Last, &chart))
            .on_action(cx.listener(|chart, _: &ClickMark, window, cx| {
                if let Some(mark) = chart.stop(window) {
                    chart.click(mark, cx);
                }
            }))
            .relative()
            .w_full()
            .min_w(px(F::LEAST_WIDTH))
            .h(px(F::HEIGHT))
            .min_h(px(F::HEIGHT / 2.0))
            .axis()
            .tabular_figures()
            .child(drawing(chart))
            .children(stop)
            .scroll_into_view()
    }
}

fn going<A: Action, F: Figure>(
    direction: Direction,
    chart: &Entity<Chart<F>>,
) -> impl Fn(&A, &mut Window, &mut App) + use<A, F> {
    let chart = chart.clone();
    move |_, _, cx| chart.update(cx, |chart, cx| chart.go(direction, cx))
}

fn drawing<F: Figure>(chart: Entity<Chart<F>>) -> impl IntoElement {
    let for_painting = chart.clone();
    canvas(
        move |bounds, window, cx| {
            let origin = whole_pixels(bounds.origin, window.scale_factor());
            let bounds = Bounds::new(origin, bounds.size);
            let seen = window.content_mask().bounds.intersect(&bounds);
            chart.update(cx, |chart, cx| {
                chart.draw(bounds, window, cx);
                chart.look_again(bounds, window, cx);
            });
            explain(&chart, &seen, window, cx);
            window.insert_hitbox(bounds, HitboxBehavior::Normal)
        },
        move |_, hitbox, window, cx| {
            let shapes = for_painting.update(cx, |chart, _| std::mem::take(&mut chart.picture.shapes));
            let chart = for_painting.read(cx);
            let bounds = chart.bounds;
            let shapes = shapes.into_iter().chain(chart.ring(window, cx));
            paint(shapes, bounds, window, cx);
            handle_mouse(&for_painting, &hitbox, window, cx);
        },
    )
    .size_full()
}

fn explain<F: Figure>(chart: &Entity<Chart<F>>, seen: &Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let is_by_keyboard = window.last_input_was_keyboard();
    let mark = chart.read(cx).explained(window);
    let ring = mark.and_then(|mark| {
        let chart = chart.read(cx);
        Some(chart.picture.ring(mark)?.bounds(chart.bounds.origin))
    });
    let ring = ring.filter(|ring| !is_by_keyboard || ring.intersects(seen));
    let text = text_about(chart, ring.and(mark), window, cx, |mark, window, cx| {
        Some(chart.read(cx).figure.details(mark).view(window, cx))
    });
    let Some((text, ring)) = text.zip(ring) else { return };
    let pointer = if is_by_keyboard {
        beside(ring, &text, window, cx)
    } else {
        chart.read(cx).hover.pointer()
    };
    show_text(text, pointer, window);
}

/// GPUI puts a text right of the pointer if there is room, and otherwise left of it.
fn beside(mark: Bounds<Pixels>, text: &AnyView, window: &mut Window, cx: &mut App) -> Point<Pixels> {
    let size = text
        .clone()
        .into_any_element()
        .layout_as_root(AvailableSpace::min_size(), window, cx);
    let fits = mark.right() + size.width < window.viewport_size().width;
    point(if fits { mark.right() } else { mark.left() }, mark.top())
}

fn handle_mouse<F: Figure>(chart: &Entity<Chart<F>>, hitbox: &Hitbox, window: &mut Window, cx: &mut App) {
    let pointed_at = chart.read(cx).hover.target();
    if pointed_at.is_some_and(|mark| chart.read(cx).figure.click(mark).is_some()) {
        window.set_cursor_style(CursorStyle::PointingHand, hitbox);
    }
    let (of_move, area) = (chart.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let is_over = area.is_hovered(window);
        of_move.update(cx, |chart, cx| {
            if is_over {
                chart.point_at(event.position, window, cx);
            } else {
                chart.hover.forget(cx);
            }
        });
    });
    let of_exit = chart.clone();
    window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| {
        of_exit.update(cx, |chart, cx| chart.hover.forget(cx));
    });
    let (of_press, area) = (chart.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && area.is_hovered(window) {
            of_press.update(cx, |chart, _| chart.pressed = chart.target_at(event.position, window));
        }
    });
    let (of_release, area) = (chart.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
            return;
        }
        let is_over = area.is_hovered(window);
        of_release.update(cx, |chart, cx| {
            let pressed = chart.pressed.take().filter(|_| is_over);
            if let Some(mark) = pressed.filter(|mark| chart.target_at(event.position, window) == Some(*mark)) {
                chart.click(mark, cx);
            }
        });
    });
}
