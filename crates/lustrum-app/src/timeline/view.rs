use std::{ops::Range, rc::Rc, time::Duration};

use gpui_kit::{
    AnyElement, AnyTooltip, App, Bounds, Context, CursorStyle, DispatchPhase, Div, ElementId, Entity, Hitbox,
    HitboxBehavior, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, PinchEvent, Pixels, Point, Render, Role, ScrollEvent, SharedString, Stateful,
    StatefulInteractiveElement, Styled, TestSupportExt, Window, canvas, component::scroll::Scrollbar, div, point,
    prelude::FluentBuilder, px,
};
use lustrum_format::{count, duration, exact_count};
use lustrum_model::Timestamp;

use super::{
    CONTEXT, Drag, FitTimeline, Grip, LANES_CONTEXT, PAN_STEP, PanEarlier, PanLater, SelectAbove, SelectAfter,
    SelectBefore, SelectBelow, SelectFirst, SelectLast, SelectThreadOrCall, Timeline, ZOOM_STEP, ZoomIn, ZoomOut,
    details::{self, Details, clock},
    drawing::{
        AXIS_HEIGHT, Artist, CONTEXT_BASE, CONTEXT_HEIGHT, CONTEXT_TOP, Drawing, STRIP_HEIGHT, colour_of,
        round_context_size, shade,
    },
    lanes::{LEAST_GROUP_HEIGHT, Lane},
    layout::Item,
    neighbours::{Across, InTime, beside},
    pointer::{Hit, hit},
    ticks::{Tick, ticks},
    zoom::Scale,
};
use crate::ui::{
    ActiveColours, Button, Colours, FocusRingInside, HoverText, Icon, Switch, TextStyles,
    drawing::{paint, square, whole_pixels},
    focus_ring_around, hover_details, size,
};

const LABELS_WIDTH: Pixels = px(192.);
const OVERHANG: Pixels = px(4.);
const GAP_AFTER_LABELS: Pixels = px(4.);
const DETAILS_HEIGHT: Pixels = px(52.);
const LEAST_DISTANCE_OF_TICKS: f32 = 90.0;
const HOVER_DELAY: Duration = Duration::from_millis(300);
const LEAST_DRAG: f32 = 3.0;
const HANDLE_REACH: f32 = 7.0;
const LEAST_REACH_OF_MIDDLE: f32 = 3.0;
const ZOOM_PER_PIXEL: f64 = 0.0035;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Strip,
    Axis,
    Lanes,
    Context,
}

impl Render for Timeline {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("timeline")
            .test_support()
            .role(Role::Group)
            .aria_label("Timeline")
            .key_context(CONTEXT)
            .on_action(cx.listener(|timeline, _: &ZoomIn, _, cx| timeline.zoom_by_step(ZOOM_STEP, cx)))
            .on_action(cx.listener(|timeline, _: &ZoomOut, _, cx| timeline.zoom_by_step(1.0 / ZOOM_STEP, cx)))
            .flex()
            .flex_col()
            .w_full()
            .body()
            .child(self.header(cx))
            .child(self.strip(cx))
            .child(self.axis(cx))
            .child(self.lanes(window, cx))
            .child(self.context_size(cx))
            .child(div().h(px(8.)).flex_none())
            .child(self.details(cx))
    }
}

impl Timeline {
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let timeline = cx.entity();
        let switch = self.has_groups().then(|| {
            let choices = [(true, "By type"), (false, "One lane each")];
            Switch::new(
                "lanes-switch",
                "Lanes",
                self.is_grouped,
                choices,
                move |is_grouped, _, cx| {
                    timeline.update(cx, |timeline, cx| timeline.set_grouped(is_grouped, cx));
                },
            )
        });
        let button = |id: &'static str, icon, name: &'static str, factor: f64, cx: &mut Context<Self>| {
            let zoom = cx.listener(move |timeline: &mut Self, _, _, cx| timeline.zoom_by_step(factor, cx));
            Button::with_icon_only(id, icon, name, zoom)
        };
        let [out_name, in_name] = if cfg!(target_os = "macos") {
            ["Zoom out (Cmd+wheel)", "Zoom in (Cmd+wheel)"]
        } else {
            ["Zoom out (Ctrl+wheel)", "Zoom in (Ctrl+wheel)"]
        };
        let zoom_out = button("zoom-out", Icon::Minus, out_name, 1.0 / ZOOM_STEP, cx);
        let zoom_in = button("zoom-in", Icon::Plus, in_name, ZOOM_STEP, cx);
        let fit = Button::new("fit", "Fit", cx.listener(|timeline, _, _, cx| timeline.fit(cx)))
            .name("Show the whole session")
            .shortcut_of(FitTimeline);
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .min_h(px(36.))
            .py(px(4.))
            .child(div().strong().child("Timeline"))
            .children(switch)
            .child(self.legend(cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(6.))
                    .child(
                        zoom_out
                            .disabled(self.zoom.is_whole())
                            .shortcut_of(ZoomOut)
                            .shortcut_context(CONTEXT),
                    )
                    .child(
                        zoom_in
                            .disabled(self.zoom.is_closest())
                            .shortcut_of(ZoomIn)
                            .shortcut_context(CONTEXT),
                    )
                    .child(fit),
            )
    }

    fn legend(&self, cx: &App) -> impl IntoElement + use<> {
        let colours = cx.colours();
        let entry = || div().flex().items_center().gap(px(5.)).whitespace_nowrap();
        let has_unknown = self
            .layout
            .session()
            .threads
            .iter()
            .any(|thread| thread.model.is_none());
        let unknown = has_unknown.then(|| entry().child(square(colours.others)).child("Unknown model"));
        let models = self.layout.models_by_cost().into_iter().map(|model| {
            let square = square(self.colour_of(Some(model), cx));
            entry().distinct_letters().child(square).child(model.to_owned())
        });
        let sign = |width: f32, height: f32, colour: Hsla, radius: f32| {
            let shape = div().w(px(width)).h(px(height)).rounded(px(radius)).bg(colour);
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(14.))
                .child(shape)
        };
        let drawn = |drawing: Drawing| {
            let sign = canvas(
                |_, _, _| {},
                move |bounds, (), window, cx| paint_layers(drawing, bounds, window, cx),
            );
            sign.size(px(14.)).flex_none()
        };
        let threads = self.layout.threads();
        let has_denied = threads.iter().any(|thread| !thread.denied.is_empty());
        let has_unfinished = threads.iter().any(|thread| !thread.unfinished.is_empty());
        let denied = has_denied.then(|| entry().child(drawn(Drawing::denied_sign(colours))).child("Denied"));
        let unfinished = has_unfinished.then(|| {
            let sign = drawn(Drawing::unfinished_sign(colours));
            entry().child(sign).child("Not finished")
        });
        div()
            .flex()
            .flex_1()
            .flex_wrap()
            .min_w_0()
            .gap_x(px(12.))
            .label()
            .children(models)
            .children(unknown)
            .child(div().w(px(1.)).h(px(16.)).bg(colours.hairline))
            .child(
                entry()
                    .child(sign(14., 12., shade(colours.slate, 0.28, colours), 2.))
                    .child("Working"),
            )
            .child(entry().child(sign(8., 8., colours.slate, 0.)).child("Tool call"))
            .child(entry().child(sign(6., 14., colours.failure_mark, 0.)).child("Failed"))
            .children(denied)
            .children(unfinished)
            .child(
                entry()
                    .child(drawn(Drawing::compaction_sign(colours)))
                    .child("Compaction"),
            )
    }

    fn strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let span = self.span(self.layout.time());
        let labels = div()
            .pt(px(3.))
            .axis()
            .child(div().line_height(px(16.)).child("Whole session"))
            .child(quiet(cx).line_height(px(16.)).tabular_figures().child(span));
        beside_axis(labels, self.canvas(Part::Strip, cx)).h(px(STRIP_HEIGHT))
    }

    fn axis(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let unlisted = self.layout.unlisted_tool_calls();
        let note = (unlisted > 0).then(|| {
            quiet(cx)
                .id("unlisted")
                .axis()
                .pt(px(9.))
                .child(match self.layout.unlisted_failures() {
                    0 => not_listed(unlisted),
                    failed => format!("{} not listed, {} failed", exact_count(unlisted), exact_count(failed)),
                })
                .hover_text(
                    "The session has too many calls to list. These took less time and returned less than others.",
                )
        });
        beside_axis(div().children(note), self.canvas(Part::Axis, cx)).h(px(AXIS_HEIGHT))
    }

    fn context_size(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let main = self.layout.main_thread().and_then(|main| self.layout.thread(main));
        let has_sizes = main.is_some_and(|main| !main.context.is_empty());
        let largest = round_context_size(main.map_or(0, |main| main.context.most()));
        let middle = f32::midpoint(CONTEXT_TOP, CONTEXT_BASE);
        let numbers = [(CONTEXT_TOP, largest), (middle, largest / 2), (CONTEXT_BASE, 0)];
        let numbers = numbers.map(|(at, tokens)| {
            div()
                .absolute()
                .right_0()
                .top(px(at - 7.))
                .child(if tokens == 0 { "0".to_owned() } else { count(tokens) })
        });
        let labels = quiet(cx)
            .relative()
            .size_full()
            .axis()
            .tabular_figures()
            .child(
                div()
                    .pt(px(15.))
                    .label()
                    .text_color(cx.colours().text)
                    .child("Context size"),
            )
            .child(if has_sizes { "Main thread" } else { "Not known" })
            .when(has_sizes, |labels| labels.children(numbers));
        beside_axis(labels, self.canvas(Part::Context, cx)).h(px(CONTEXT_HEIGHT))
    }

    fn lanes(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let height = self.lanes_height();
        let top = -self.scroll.offset().y.as_f32();
        let shown = self.lanes.within(top..top + height);
        let labels: Vec<_> = shown.iter().filter_map(|lane| self.lane_label(lane, top, cx)).collect();
        let is_scrolled = self.lanes.height() > height;
        let drawing = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(LABELS_WIDTH + GAP_AFTER_LABELS)
            .right_0()
            .child(self.canvas(Part::Lanes, cx));
        div()
            .relative()
            .flex_none()
            .child(
                div()
                    .id("timeline-lanes")
                    .test_support()
                    .role(Role::Group)
                    .aria_label(self.summary())
                    .key_context(LANES_CONTEXT)
                    .track_focus(&self.lanes_focus)
                    .on_action(
                        cx.listener(|timeline, _: &SelectBefore, _, cx| timeline.select_beside(InTime::Before, cx)),
                    )
                    .on_action(
                        cx.listener(|timeline, _: &SelectAfter, _, cx| timeline.select_beside(InTime::After, cx)),
                    )
                    .on_action(cx.listener(|timeline, _: &SelectAbove, _, cx| timeline.select_across(Across::Up, cx)))
                    .on_action(cx.listener(|timeline, _: &SelectBelow, _, cx| timeline.select_across(Across::Down, cx)))
                    .on_action(cx.listener(|timeline, _: &SelectFirst, _, cx| timeline.select_end(InTime::Before, cx)))
                    .on_action(cx.listener(|timeline, _: &SelectLast, _, cx| timeline.select_end(InTime::After, cx)))
                    .on_action(cx.listener(|timeline, _: &SelectThreadOrCall, window, cx| {
                        if timeline.lanes_focus.is_focused(window) {
                            timeline.select_thread_or_call(cx);
                        } else {
                            // The label of a group has the focus, which opens and closes it.
                            cx.propagate();
                        }
                    }))
                    .on_action(cx.listener(|timeline, _: &PanEarlier, _, cx| {
                        timeline.change_zoom(|zoom| zoom.pan(-PAN_STEP), cx)
                    }))
                    .on_action(
                        cx.listener(|timeline, _: &PanLater, _, cx| {
                            timeline.change_zoom(|zoom| zoom.pan(PAN_STEP), cx)
                        }),
                    )
                    .h(px(height))
                    .when(is_scrolled, |lanes| {
                        lanes
                            .overflow_hidden()
                            .track_scroll(&self.scroll)
                            .on_scroll(cx.listener(|timeline, event: &ScrollEvent, window, cx| {
                                let by = event.delta.pixel_delta(window.line_height());
                                timeline.scroll_lanes(by.y, cx);
                            }))
                    })
                    .child(
                        div()
                            .relative()
                            .h(px(self.lanes.height()))
                            .children(labels)
                            .child(drawing),
                    ),
            )
            .when(is_scrolled, |lanes| {
                let scrollbar = Scrollbar::vertical(&self.scroll).id("timeline-scrollbar");
                lanes.child(div().absolute().inset_0().child(scrollbar))
            })
            .children(focus_ring_around(&self.lanes_focus, window, cx))
    }

    fn span(&self, time: &Range<Timestamp>) -> String {
        let day = |at| clock(at, &self.zone, "%F");
        let is_one_day = day(time.start) == day(time.end);
        let pattern = if is_one_day { "%H:%M" } else { "%-d %b %H:%M" };
        let [start, end] = [time.start, time.end].map(|at| clock(at, &self.zone, pattern));
        format!("{start} to {end}")
    }

    fn summary(&self) -> String {
        let mut summary = format!("Timeline from {}", self.span(&self.shown_time()));
        if let Some(details) = self
            .selected
            .and_then(|item| Details::new(&self.layout, item, &self.zone))
        {
            summary = format!("{summary}. Selected: {}", details.sentence());
        }
        summary
    }

    fn lane_label(&self, lane: &Lane, visible_top: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        const GROUP_LABEL_HEIGHT: f32 = 52.0;
        const GROUP_LABEL_TOP: f32 = 4.0;
        let Some(group) = lane.group() else {
            let row = lane.rows().next()?;
            return Some(
                self.thread_label(*row.threads.first()?, lane, cx)?
                    .test_support()
                    .into_any_element(),
            );
        };
        let lowest = lane.top + lane.height.max(LEAST_GROUP_HEIGHT) - GROUP_LABEL_HEIGHT - GROUP_LABEL_TOP;
        let top = (lane.top + GROUP_LABEL_TOP).max(visible_top).min(lowest);
        let label = self.group_label(group, cx)?;
        Some(
            label
                .top(px(top))
                .h(px(GROUP_LABEL_HEIGHT))
                .test_support()
                .into_any_element(),
        )
    }

    fn thread_label(&self, thread: usize, lane: &Lane, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let detail = self.layout.detail(thread)?;
        let name = details::thread_name(detail).to_owned();
        let cost = details::cost(detail.usage.cost.nanodollars);
        let unlisted = (detail.unlisted_tool_calls > 0).then(|| not_listed(detail.unlisted_tool_calls));
        let is_selected = self.selected.is_some_and(|item| item.thread() == thread);
        let details = Details::new(&self.layout, Item::Thread(thread), &self.zone)?;
        let (left, right) = if self.lanes.is_grouped() {
            (px(16.), px(6.))
        } else {
            (px(8.), px(10.))
        };
        let colour = self.colour_of(detail.model.as_deref(), cx);
        let label = lane_label(("lane", thread), is_selected, cx)
            .top(px(lane.top))
            .h(px(lane.height))
            .justify_center()
            .aria_label(details.sentence())
            .pl(left)
            .pr(right)
            .on_click(cx.listener(move |timeline, _, window, cx| {
                timeline.lanes_focus.focus(window, cx);
                timeline.select(Item::Thread(thread), cx);
            }))
            .child(name_and_cost(colour, name, cost, cx))
            .children(unlisted.map(|text| quiet(cx).pl(px(15.)).axis().line_height(px(12.)).truncate().child(text)));
        Some(label.hover_details(details.title.clone().into(), shared(details.values())))
    }

    fn group_label(&self, place: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let group = self.layout.group(place)?;
        let details = Details::of_group(group);
        let cost = details::cost(group.nanodollars);
        let count = group.threads.len();
        let agents = if count == 1 { "agent" } else { "agents" };
        let time = format!("{} {agents}, {}", exact_count(count as u64), duration(group.active_ms));
        let failed = (group.listed_failures() > 0).then(|| {
            div()
                .id(("failed", place))
                .test_support()
                .flex_none()
                .pl(px(15.))
                .axis()
                .tabular_figures()
                .text_color(cx.colours().failure_text)
                .child(format!("{} failed", exact_count(group.listed_failures())))
        });
        let is_open = self.open_types.contains(&group.subagent_type);
        let is_selected = self
            .selected
            .is_some_and(|item| self.layout.group_of(item.thread()) == Some(place));
        let colour = group
            .common_model
            .as_deref()
            .map_or(cx.colours().slate, |model| self.colour_of(Some(model), cx));
        let chevron = if is_open { Icon::Expanded } else { Icon::Forward };
        let label = lane_label(("group", place), is_selected, cx)
            .aria_label(details.sentence())
            .aria_expanded(is_open)
            .focusable()
            .tab_stop(true)
            .focus_ring_inside(cx)
            .pt(px(3.) - size::FOCUS_RING_WIDTH)
            .pl(px(16.) - size::FOCUS_RING_WIDTH)
            .on_click(cx.listener(move |timeline, _, _, cx| timeline.toggle_group(place, cx)))
            .child(
                div()
                    .absolute()
                    .left(-size::FOCUS_RING_WIDTH)
                    .top(px(5.) - size::FOCUS_RING_WIDTH)
                    .child(chevron.with_size(px(14.)).text_color(cx.colours().quiet_text)),
            )
            .child(name_and_cost(colour, details.title.clone(), cost, cx).pr(px(6.) - size::FOCUS_RING_WIDTH))
            .child(
                // The last word wraps out of sight if it doesn't fit.
                quiet(cx)
                    .flex()
                    .flex_wrap()
                    .flex_none()
                    .h(px(14.))
                    .gap_x(px(3.))
                    .pl(px(15.))
                    .axis()
                    .tabular_figures()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(div().id(("agents", place)).test_support().child(time))
                    .child(div().id(("combined", place)).test_support().child("combined")),
            )
            .children(failed);
        Some(label.hover_details(details.title.clone().into(), shared(details.values())))
    }

    fn colour_of(&self, model: Option<&str>, cx: &App) -> Hsla {
        colour_of(model, &self.model_colours, cx.colours())
    }

    fn details(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colours = cx.colours();
        let details = self
            .selected
            .and_then(|item| Details::new(&self.layout, item, &self.zone));
        let status = details
            .as_ref()
            .map_or_else(|| "Nothing is selected".to_owned(), Details::sentence);
        let mut content = div()
            .id("selected")
            .test_support()
            .role(Role::Status)
            .aria_label(status)
            .flex()
            .flex_1()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .h_full()
            .gap_x(px(26.))
            .overflow_hidden();
        content = match &details {
            None => content
                .text_color(colours.quiet_text)
                .child("Select a call, a compaction or a subagent to see its numbers"),
            Some(details) => {
                let colour = if details.has_failed {
                    colours.failure_text
                } else {
                    colours.quiet_text
                };
                let outcome = details.outcome.map(|outcome| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.))
                        .text_color(colour)
                        .when(details.has_failed, |text| text.child(Icon::Failed.with_size(px(14.))))
                        .child(outcome)
                });
                let title = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h_full()
                    .max_w(px(320.))
                    .child(div().min_w_0().truncate().strong().child(details.title.clone()))
                    .children(outcome);
                let fields = details.fields.iter().map(|field| {
                    let value = div().max_w(px(260.)).truncate().child(field.value.clone());
                    div()
                        .flex()
                        .flex_col()
                        .h_full()
                        .justify_center()
                        .whitespace_nowrap()
                        .child(quiet(cx).label().child(field.label))
                        .child(if field.label == details::MODEL {
                            value.distinct_letters()
                        } else {
                            value.tabular_figures()
                        })
                });
                content.child(title).children(fields)
            }
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(DETAILS_HEIGHT)
            .pl(px(14.))
            .pr(px(6.))
            .gap(px(8.))
            .border_1()
            .border_color(colours.strong_line)
            .rounded(size::CONTROL_RADIUS)
            .child(content)
            .child(self.step_button(InTime::Before, cx))
            .child(self.step_button(InTime::After, cx))
    }

    fn step_button(&self, direction: InTime, cx: &mut Context<Self>) -> Button {
        let next = self
            .selected
            .and_then(|item| beside(&self.layout, &self.lanes, item, direction));
        let kind = match next.or(self.selected) {
            Some(Item::Thread(_)) => "subagent",
            Some(Item::Compaction { .. }) => "compaction",
            Some(Item::Call { .. } | Item::Moment { .. }) | None => "call",
        };
        let (id, icon, word) = match direction {
            InTime::Before => ("select-before", Icon::Back, "Previous"),
            InTime::After => ("select-after", Icon::Forward, "Next"),
        };
        let select = cx.listener(move |timeline: &mut Self, _, _, cx| timeline.select_beside(direction, cx));
        Button::with_icon_only(id, icon, format!("{word} {kind}"), select)
            .quiet()
            .disabled(next.is_none())
    }

    fn canvas(&self, part: Part, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let timeline = cx.entity();
        let for_painting = timeline.clone();
        canvas(
            move |bounds, window, cx| {
                let axis = axis_of(bounds, window.scale_factor());
                let seen = window.content_mask().bounds.intersect(&bounds);
                timeline.update(cx, |timeline, cx| match part {
                    Part::Strip => timeline.strip_bounds = axis,
                    Part::Lanes => {
                        timeline.hover.is_stale |= timeline.lanes_bounds != axis;
                        timeline.lanes_bounds = axis;
                        let is_in_sight = seen.contains(&timeline.hover.pointer);
                        timeline.look_again(is_in_sight, window.scale_factor(), cx);
                    }
                    Part::Axis | Part::Context => {}
                });
                if part == Part::Lanes {
                    request_hover_text(&timeline, window, cx);
                }
                (axis, window.insert_hitbox(bounds, HitboxBehavior::Normal))
            },
            move |bounds, (axis, hitbox), window, cx| {
                let seen = window.content_mask().bounds.intersect(&bounds);
                let heights = (seen.top() - axis.top()).as_f32()..(seen.bottom() - axis.top()).as_f32();
                let drawing = for_painting
                    .read(cx)
                    .draw(part, axis, &heights, window.scale_factor(), cx);
                paint_layers(drawing, axis, window, cx);
                handle_mouse(&for_painting, part, &hitbox, window, cx);
            },
        )
        .size_full()
    }

    fn draw(&self, part: Part, axis: Bounds<Pixels>, heights: &Range<f32>, scale_factor: f32, cx: &App) -> Drawing {
        let colours: &'static Colours = cx.colours();
        let ticks = self.ticks(axis);
        let artist = Artist {
            layout: &self.layout,
            lanes: &self.lanes,
            zoom: &self.zoom,
            scale: self.scale(axis, scale_factor),
            scale_factor,
            zone: &self.zone,
            ticks: &ticks,
            selected: self.selected,
            colours,
            model_colours: &self.model_colours,
        };
        match part {
            Part::Strip => artist.strip(),
            Part::Axis => artist.axis(),
            Part::Lanes => artist.lanes(heights),
            Part::Context => artist.context(),
        }
    }

    fn ticks(&self, axis: Bounds<Pixels>) -> Vec<Tick> {
        let most = (axis.size.width.as_f32() / LEAST_DISTANCE_OF_TICKS).max(1.0) as usize;
        ticks(self.zoom.shown(), &self.zone, most)
    }

    fn scale(&self, axis: Bounds<Pixels>, scale_factor: f32) -> Scale {
        let width = (axis.size.width.as_f32() * scale_factor).round() as i32;
        Scale::new(self.zoom.shown(), width)
    }

    fn hit(&self, pointer: Point<Pixels>, scale_factor: f32) -> Option<Hit> {
        let axis = self.lanes_bounds;
        let from_corner = pointer - axis.origin;
        let scale = self.scale(axis, scale_factor);
        let at = (from_corner.x.as_f32(), from_corner.y.as_f32());
        hit(&self.layout, &self.lanes, &scale, scale_factor, at)
    }

    fn point_at(&mut self, pointer: Point<Pixels>, scale_factor: f32, cx: &mut Context<Self>) {
        let hit = self.hit(pointer, scale_factor);
        self.hover.pointer = pointer;
        if hit != self.hover.hit {
            self.hover_over(hit, cx);
            return;
        }
        let depends_on_time = matches!(hit, Some(Hit::ClosedGroup(_)));
        if depends_on_time && self.hover.text.take().is_some() {
            cx.notify();
        }
    }

    fn hover_over(&mut self, hit: Option<Hit>, cx: &mut Context<Self>) {
        let is_open = self.hover.text.is_some();
        self.forget_hover(cx);
        let Some(hit) = hit else { return };
        self.hover.hit = Some(hit);
        self.hover.target = self.target(hit);
        cx.notify();
        let delay = if is_open { Duration::ZERO } else { HOVER_DELAY };
        self.hover.opening = Some(cx.spawn(async move |timeline, cx| {
            cx.background_executor().timer(delay).await;
            timeline
                .update(cx, |timeline, cx| {
                    timeline.hover.opening = None;
                    timeline.hover.is_due = true;
                    cx.notify();
                })
                .ok();
        }));
    }

    fn look_again(&mut self, is_in_sight: bool, scale_factor: f32, cx: &mut Context<Self>) {
        if self.drag.is_some() || !std::mem::take(&mut self.hover.is_stale) || self.hover.target.is_none() {
            return;
        }
        let hit = self.hit(self.hover.pointer, scale_factor).filter(|_| is_in_sight);
        if hit.and_then(|hit| self.target(hit)) == self.hover.target {
            self.hover.hit = hit;
            self.hover.text = None;
        } else {
            self.hover_over(hit, cx);
        }
    }

    pub(super) fn hover_text(&self) -> Option<(SharedString, Vec<(SharedString, SharedString)>)> {
        match self.hover.hit? {
            Hit::Item(item) => {
                let details = Details::new(&self.layout, item, &self.zone)?;
                Some((details.title.clone().into(), shared(details.values())))
            }
            Hit::ClosedGroup(place) => {
                let group = self.layout.group(place)?;
                let details = Details::of_group(group);
                let axis = self.lanes_bounds;
                let scale = self.scale(axis, 1.0);
                let at = scale.time(f64::from((self.hover.pointer.x - axis.left()).as_f32())) as Timestamp;
                let at_work = group.at_work.at(at).unwrap_or(0);
                let time = clock(at, &self.zone, "%H:%M:%S");
                let at_work = format!("{at_work} of {} at {time}", group.threads.len());
                let at_work = [("At work".into(), at_work.into())];
                let values = at_work.into_iter().chain(shared(details.values()));
                Some((details.title.clone().into(), values.collect()))
            }
        }
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, part: Part, line_height: Pixels, cx: &mut Context<Self>) {
        let by = event.delta.pixel_delta(line_height);
        if event.modifiers.secondary(cx) {
            let factor = (f64::from(by.y.as_f32()) * ZOOM_PER_PIXEL).exp();
            self.zoom_at(event.position, part, factor, cx);
            cx.stop_propagation();
            return;
        }
        let now = cx.background_executor().now();
        let along = if event.modifiers.shift {
            if by.x == px(0.) { by.y } else { by.x }
        } else if let Some(along) = self.swipe.sideways(by, event.touch_phase, now) {
            along
        } else {
            // GPUI scrolls a page up and down by movement to the side, too, if there is no other.
            if by.y == px(0.) {
                cx.stop_propagation();
            }
            return;
        };
        let width = self.lanes_bounds.size.width.max(px(1.));
        self.change_zoom(|zoom| zoom.pan(-f64::from(along / width)), cx);
        cx.stop_propagation();
    }

    fn zoom_at(&mut self, pointer: Point<Pixels>, part: Part, factor: f64, cx: &mut Context<Self>) {
        let anchor = if part == Part::Strip {
            let shares = self.zoom.shares();
            let anchor = (share_of(pointer, self.strip_bounds) - shares.start) / (shares.end - shares.start);
            if (0.0..=1.0).contains(&anchor) { anchor } else { 0.5 }
        } else {
            share_of(pointer, self.lanes_bounds)
        };
        self.change_zoom(|zoom| zoom.zoom(factor, anchor), cx);
    }

    fn scroll_lanes(&mut self, by: Pixels, cx: &mut Context<Self>) {
        let before = self.scroll.offset();
        self.scroll_to(-(before.y + by).as_f32());
        if self.scroll.offset() != before {
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn press(&mut self, pointer: Point<Pixels>, part: Part, cx: &mut Context<Self>) {
        self.close_hover_text();
        self.drag = Some(match part {
            Part::Strip => self.press_strip(pointer, cx),
            Part::Axis | Part::Lanes | Part::Context => Drag::Axis {
                is_in_lanes: part == Part::Lanes,
                from: pointer,
                held_moment: self.time_at(pointer),
                scroll: self.scroll.offset(),
                has_moved: false,
            },
        });
        cx.notify();
    }

    fn press_strip(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) -> Drag {
        let width = self.strip_bounds.size.width.as_f32().max(1.0);
        let x = (pointer.x - self.strip_bounds.left()).as_f32();
        let shares = self.zoom.shares();
        let (start, end) = (shares.start as f32 * width, shares.end as f32 * width);
        let share = share_of(pointer, self.strip_bounds);
        let grip = grip_at(x, start, end).unwrap_or_else(|| {
            self.change_zoom(|zoom| zoom.centre_on(share), cx);
            Grip::Middle
        });
        let shares = self.zoom.shares();
        let held = match grip {
            Grip::Start => shares.start,
            Grip::Middle => f64::midpoint(shares.start, shares.end),
            Grip::End => shares.end,
        };
        Drag::Strip {
            grip,
            from_pointer: held - share,
        }
    }

    fn time_at(&self, pointer: Point<Pixels>) -> f64 {
        let shown = self.zoom.shown();
        shown.start + share_of(pointer, self.lanes_bounds) * (shown.end - shown.start)
    }

    fn drag_to(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag.clone() {
            None => {}
            Some(Drag::Strip { grip, from_pointer }) => {
                let share = share_of(pointer, self.strip_bounds) + from_pointer;
                self.change_zoom(
                    |zoom| match grip {
                        Grip::Start => zoom.set_start(share),
                        Grip::Middle => zoom.centre_on(share),
                        Grip::End => zoom.set_end(share),
                    },
                    cx,
                );
            }
            Some(Drag::Axis {
                from,
                held_moment,
                scroll,
                has_moved,
                ..
            }) => {
                let moved = pointer - from;
                let distance = moved.x.as_f32().abs().max(moved.y.as_f32().abs());
                if !has_moved && distance < LEAST_DRAG {
                    return;
                }
                if let Some(Drag::Axis { has_moved, .. }) = &mut self.drag {
                    *has_moved = true;
                }
                self.forget_hover(cx);
                let share = share_of(pointer, self.lanes_bounds);
                self.change_zoom(|zoom| zoom.hold(held_moment, share), cx);
                self.scroll_to(-(scroll.y + moved.y).as_f32());
                cx.notify();
            }
        }
    }

    fn release(&mut self, pointer: Point<Pixels>, scale_factor: f32, cx: &mut Context<Self>) {
        let drag = self.drag.take();
        cx.notify();
        let Some(Drag::Axis {
            is_in_lanes: true,
            has_moved: false,
            ..
        }) = drag
        else {
            return;
        };
        match self.hit(pointer, scale_factor) {
            Some(Hit::Item(item)) => self.select_in_place(item, cx),
            Some(Hit::ClosedGroup(group)) => self.toggle_group(group, cx),
            None => self.let_go(cx),
        }
    }

    fn cursor(&self, part: Part, pointer: Point<Pixels>) -> CursorStyle {
        match (&self.drag, part) {
            (Some(Drag::Axis { has_moved: true, .. }), _) => CursorStyle::ClosedHand,
            (Some(Drag::Strip { grip, .. }), _) => match grip {
                Grip::Start | Grip::End => CursorStyle::ResizeLeftRight,
                Grip::Middle => CursorStyle::ClosedHand,
            },
            (_, Part::Strip) => {
                let width = self.strip_bounds.size.width.as_f32();
                let shares = self.zoom.shares();
                let x = (pointer.x - self.strip_bounds.left()).as_f32();
                match grip_at(x, shares.start as f32 * width, shares.end as f32 * width) {
                    Some(Grip::Start | Grip::End) => CursorStyle::ResizeLeftRight,
                    Some(Grip::Middle) | None => CursorStyle::OpenHand,
                }
            }
            (_, Part::Lanes) if self.hover.hit.is_some() => CursorStyle::PointingHand,
            (_, Part::Axis | Part::Lanes | Part::Context) => CursorStyle::Arrow,
        }
    }
}

fn grip_at(x: f32, start: f32, end: f32) -> Option<Grip> {
    if x < start - HANDLE_REACH || x > end + HANDLE_REACH {
        return None;
    }
    let from_middle = x - f32::midpoint(start, end);
    let reach_of_middle = ((end - start) / 2.0 - HANDLE_REACH).max(LEAST_REACH_OF_MIDDLE);
    Some(if from_middle.abs() <= reach_of_middle {
        Grip::Middle
    } else if from_middle < 0.0 {
        Grip::Start
    } else {
        Grip::End
    })
}

fn share_of(pointer: Point<Pixels>, axis: Bounds<Pixels>) -> f64 {
    f64::from((pointer.x - axis.left()) / axis.size.width.max(px(1.)))
}

fn axis_of(bounds: Bounds<Pixels>, scale_factor: f32) -> Bounds<Pixels> {
    let left = point(bounds.left() + OVERHANG, bounds.top());
    let width = (bounds.size.width - OVERHANG * 2.).max(px(1.));
    Bounds::new(
        whole_pixels(left, scale_factor),
        gpui_kit::size(width, bounds.size.height),
    )
}

fn request_hover_text(timeline: &Entity<Timeline>, window: &mut Window, cx: &mut App) {
    let hover = &timeline.read(cx).hover;
    let pointer = hover.pointer;
    if hover.is_due
        && hover.text.is_none()
        && let Some((title, values)) = timeline.read(cx).hover_text()
    {
        let text = hover_details(title, values, window, cx);
        timeline.update(cx, |timeline, _| timeline.hover.text = Some(text));
    }
    if let Some(view) = timeline.read(cx).hover.text.clone() {
        window.set_tooltip(AnyTooltip {
            view,
            mouse_position: pointer,
            check_visible_and_update: Rc::new(|_, _, _| true),
        });
    }
}

fn handle_mouse(timeline: &Entity<Timeline>, part: Part, hitbox: &Hitbox, window: &mut Window, cx: &mut App) {
    let pointer = window.mouse_position();
    let cursor = timeline.read(cx).cursor(part, pointer);
    if timeline.read(cx).drag.is_some() {
        window.set_window_cursor_style(cursor);
    } else {
        window.set_cursor_style(cursor, hitbox);
    }

    let handle = |timeline: &Entity<Timeline>, hitbox: &Hitbox| (timeline.clone(), hitbox.clone());
    let (of_press, area) = handle(timeline, hitbox);
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && area.is_hovered(window) {
            of_press.update(cx, |timeline, cx| timeline.press(event.position, part, cx));
        }
    });
    let (of_wheel, area) = handle(timeline, hitbox);
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.should_handle_scroll(window) {
            let line_height = window.line_height();
            of_wheel.update(cx, |timeline, cx| timeline.scroll_wheel(event, part, line_height, cx));
        }
    });
    let (of_pinch, area) = handle(timeline, hitbox);
    window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            of_pinch.update(cx, |timeline, cx| {
                let factor = f64::from(1.0 + event.delta).max(0.1);
                timeline.zoom_at(event.position, part, factor, cx);
            });
        }
    });
    if part != Part::Lanes && part != Part::Strip {
        return;
    }
    let (of_move, area) = handle(timeline, hitbox);
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let is_over = area.is_hovered(window);
        let scale_factor = window.scale_factor();
        of_move.update(cx, |timeline, cx| match part {
            Part::Strip if is_over && timeline.drag.is_none() => cx.notify(),
            Part::Lanes if timeline.drag.is_some() && event.pressed_button.is_none() => {
                timeline.drag = None;
                cx.notify();
            }
            Part::Lanes if timeline.drag.is_some() => timeline.drag_to(event.position, cx),
            Part::Lanes if is_over => timeline.point_at(event.position, scale_factor, cx),
            Part::Lanes => timeline.forget_hover(cx),
            Part::Strip | Part::Axis | Part::Context => {}
        });
    });
    if part == Part::Lanes {
        let of_exit = timeline.clone();
        window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| {
            of_exit.update(cx, |timeline, cx| timeline.forget_hover(cx));
        });
        let of_release = timeline.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                let scale_factor = window.scale_factor();
                of_release.update(cx, |timeline, cx| {
                    if timeline.drag.is_some() {
                        timeline.release(event.position, scale_factor, cx);
                    }
                });
            }
        });
    }
}

fn shared<'a>(values: impl Iterator<Item = (&'static str, &'a str)>) -> Vec<(SharedString, SharedString)> {
    values
        .map(|(label, value)| (label.into(), value.to_owned().into()))
        .collect()
}

fn beside_axis(labels: impl IntoElement, drawing: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(GAP_AFTER_LABELS)
        .child(div().flex_none().w(LABELS_WIDTH).child(labels))
        .child(div().flex_1().min_w_0().child(drawing))
}

fn quiet(cx: &App) -> Div {
    div().text_color(cx.colours().quiet_text)
}

fn paint_layers(drawing: Drawing, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    for layer in drawing.layers {
        window.paint_layer(|window| paint(layer, bounds, window, cx));
    }
}

fn lane_label(id: impl Into<ElementId>, is_selected: bool, cx: &App) -> Stateful<Div> {
    let colours = cx.colours();
    div()
        .id(id)
        .role(Role::Button)
        .aria_selected(is_selected)
        .absolute()
        .left_0()
        .w(LABELS_WIDTH)
        .flex()
        .flex_col()
        .rounded(size::CONTROL_RADIUS)
        .cursor_pointer()
        .map(|label| {
            if is_selected {
                label.bg(colours.accent_tint)
            } else {
                label.hover(|style| style.bg(colours.hover))
            }
        })
}

fn name_and_cost(colour: Hsla, name: String, cost: String, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(square(colour))
        .child(div().flex_1().min_w_0().truncate().child(name))
        .child(quiet(cx).flex_none().label().tabular_figures().child(cost))
}

fn not_listed(calls: u64) -> String {
    let word = if calls == 1 { "call" } else { "calls" };
    format!("{} {word} not listed", exact_count(calls))
}
