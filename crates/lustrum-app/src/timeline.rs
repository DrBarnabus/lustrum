//! A session over time: a lane for each thread with its tool calls and compactions, and the context size below.

mod details;
mod drawing;
mod lanes;
mod layout;
#[cfg(test)]
#[path = "../examples/made_up/mod.rs"]
pub(crate) mod made_up;
mod marks;
mod neighbours;
mod pointer;
mod steps;
#[cfg(test)]
mod tests;
mod ticks;
mod view;
mod zoom;

use std::{
    collections::HashSet,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    App, Bounds, Context, Entity, EventEmitter, FocusHandle, InteractiveElement, KeyBinding, Pixels, Point,
    ScrollHandle, TouchPhase, actions, point, px,
};
use jiff::tz::TimeZone;
use lustrum_model::{Involved, Rule, SessionDetail, ThreadId, Timestamp};

use crate::{navigation::main_modifier, ui::hover::Hover};
pub(crate) use details::{clock, short_name, thread_name, type_name};
pub use drawing::ModelColours;
pub(crate) use drawing::colour_of;
use lanes::Lanes;
pub(crate) use lanes::MOST_WITH_OWN_LANE;
pub(crate) use layout::models_by_cost;
use layout::{Item, Layout, Unlisted};
use neighbours::{Across, InTime};
use pointer::Hit;
use zoom::Zoom;

actions!(
    timeline,
    [
        FitTimeline,
        ZoomIn,
        ZoomOut,
        PanEarlier,
        PanLater,
        SelectBefore,
        SelectAfter,
        SelectAbove,
        SelectBelow,
        SelectFirst,
        SelectLast,
        /// Goes from a call to its thread, and from a thread to its first call.
        SelectThreadOrCall,
        LetGo
    ]
);

const CONTEXT: &str = "Timeline";
const LANES_CONTEXT: &str = "TimelineLanes";

const ZOOM_STEP: f64 = 1.5;
const PAN_STEP: f64 = 0.2;
const MOST_LANES_HEIGHT: f32 = 420.0;

/// Has to come after the keys of the navigation: of two for Escape without a context, the later one is asked first.
pub fn bind_keys(cx: &mut App) {
    let everywhere = Some(CONTEXT);
    let lanes = Some(LANES_CONTEXT);
    cx.bind_keys([
        KeyBinding::new(main_modifier!("0"), FitTimeline, None),
        KeyBinding::new("=", ZoomIn, everywhere),
        KeyBinding::new("+", ZoomIn, everywhere),
        KeyBinding::new("-", ZoomOut, everywhere),
        KeyBinding::new("escape", LetGo, None),
        KeyBinding::new("left", SelectBefore, lanes),
        KeyBinding::new("right", SelectAfter, lanes),
        KeyBinding::new("up", SelectAbove, lanes),
        KeyBinding::new("down", SelectBelow, lanes),
        KeyBinding::new("home", SelectFirst, lanes),
        KeyBinding::new("end", SelectLast, lanes),
        KeyBinding::new("enter", SelectThreadOrCall, lanes),
        KeyBinding::new("shift-left", PanEarlier, lanes),
        KeyBinding::new("shift-right", PanLater, lanes),
    ]);
}

/// Lets the keys that show the whole session and let go of what is selected reach a timeline from everywhere on its page.
/// `element` has to contain whatever has the focus there. Nothing else handles these two keys.
pub fn with_keys_of<E: InteractiveElement>(timeline: &Entity<Timeline>, element: E) -> E {
    let (of_fit, of_let_go) = (timeline.clone(), timeline.clone());
    element
        .on_action(move |_: &FitTimeline, _, cx| of_fit.update(cx, Timeline::fit))
        .on_action(move |_: &LetGo, _, cx| {
            if of_let_go.read(cx).selection.is_some() {
                of_let_go.update(cx, Timeline::let_go);
            } else {
                cx.propagate();
            }
        })
}

/// What is selected, or can be from outside. The IDs are the agent's own.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Selection {
    Thread(ThreadId),
    Call {
        thread: ThreadId,
        id: String,
        started_at: Timestamp,
    },
    Compaction {
        thread: ThreadId,
        id: String,
        occurred_at: Timestamp,
    },
    /// It isn't drawn by itself, so only a ring shows where it was.
    Message {
        thread: ThreadId,
        id: String,
        occurred_at: Timestamp,
    },
}

impl Selection {
    /// One of what is involved in a finding of a rule.
    pub fn involved(rule: Rule, involved: &Involved) -> Self {
        let Involved {
            thread,
            id,
            occurred_at,
        } = involved.clone();
        match rule {
            Rule::LowCacheHit => Self::Message {
                thread,
                id,
                occurred_at,
            },
            Rule::ContextPressure => Self::Compaction {
                thread,
                id,
                occurred_at,
            },
            Rule::RepeatedFailure | Rule::OversizedResult | Rule::RepeatedRead | Rule::SlowTool => Self::Call {
                thread,
                id,
                started_at: occurred_at,
            },
        }
    }

    pub fn thread(&self) -> &ThreadId {
        match self {
            Self::Thread(thread)
            | Self::Call { thread, .. }
            | Self::Compaction { thread, .. }
            | Self::Message { thread, .. } => thread,
        }
    }

    fn of(item: Item, layout: &Layout) -> Option<Self> {
        let detail = layout.detail(item.thread())?;
        let thread = detail.thread.clone();
        match item {
            Item::Thread(_) => Some(Self::Thread(thread)),
            Item::Call { call, .. } => detail.tool_calls.get(call).map(|call| Self::Call {
                thread,
                id: call.id.clone(),
                started_at: call.started_at,
            }),
            Item::Compaction { compaction, .. } => {
                detail.compactions.get(compaction).map(|compaction| Self::Compaction {
                    thread,
                    id: compaction.id.clone(),
                    occurred_at: compaction.occurred_at,
                })
            }
            Item::Moment { .. } => None,
        }
    }

    fn find(&self, layout: &Layout) -> Option<Item> {
        let thread = layout.find_thread(self.thread())?;
        let detail = layout.detail(thread)?;
        Some(match self {
            Self::Thread(_) => Item::Thread(thread),
            Self::Call { id, started_at, .. } => {
                let call = detail.tool_calls.iter().position(|call| call.id == *id);
                call.map_or(
                    Item::Moment {
                        thread,
                        at: *started_at,
                        what: Unlisted::ToolCall,
                    },
                    |call| Item::Call { thread, call },
                )
            }
            Self::Compaction { id, occurred_at, .. } => {
                let compaction = detail.compactions.iter().position(|compaction| compaction.id == *id);
                compaction.map_or(
                    Item::Moment {
                        thread,
                        at: *occurred_at,
                        what: Unlisted::Compaction,
                    },
                    |compaction| Item::Compaction { thread, compaction },
                )
            }
            Self::Message { occurred_at, .. } => Item::Moment {
                thread,
                at: *occurred_at,
                what: Unlisted::Message,
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionChanged {
    Selected(Selection),
    LetGo,
    /// The session doesn't have its thread any more.
    Lost,
}

/// Says whether somebody has moved the view, unlike what is shown, which can also move by itself as the session grows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ViewMark {
    moves_in_time: usize,
    scrolled: Point<Pixels>,
}

impl EventEmitter<SelectionChanged> for Timeline {}

pub struct Timeline {
    layout: Layout,
    lanes: Lanes,
    zoom: Zoom,
    moves_in_time: usize,
    model_colours: ModelColours,
    zone: TimeZone,
    /// Never changes by itself, so that new subagents don't rearrange what somebody is looking at.
    is_grouped: bool,
    open_types: HashSet<Option<String>>,
    selection: Option<Selection>,
    selected: Option<Item>,
    hover: Hover<Hit>,
    drag: Option<Drag>,
    swipe: Swipe,
    lanes_bounds: Bounds<Pixels>,
    strip_bounds: Bounds<Pixels>,
    scroll: ScrollHandle,
    lanes_focus: FocusHandle,
}

/// Still means the same when the session has changed, unlike the places in a [`Hit`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Item(Selection),
    Group(Option<String>),
}

/// It keeps the direction that it began with, because no swipe is quite straight.
#[derive(Default)]
struct Swipe {
    is_sideways: Option<bool>,
    undecided: Point<Pixels>,
    last_at: Option<Instant>,
}

impl Swipe {
    const PAUSE: Duration = Duration::from_millis(150);
    // Windows reports the two directions of one swipe as separate events.
    const DECIDING_DISTANCE: Pixels = px(8.);

    fn sideways(&mut self, by: Point<Pixels>, phase: TouchPhase, now: Instant) -> Option<Pixels> {
        let goes_on = self.last_at.is_some_and(|last| now.duration_since(last) < Self::PAUSE);
        if !goes_on || phase == TouchPhase::Started {
            *self = Self::default();
        }
        self.last_at = Some(now);
        if let Some(is_sideways) = self.is_sideways {
            return is_sideways.then_some(by.x);
        }
        self.undecided += by;
        let (along, across) = (self.undecided.x.abs(), self.undecided.y.abs());
        if along.max(across) < Self::DECIDING_DISTANCE {
            return None;
        }
        self.is_sideways = Some(along > across);
        (along > across).then_some(self.undecided.x)
    }
}

#[derive(Debug, Clone)]
enum Drag {
    /// Nothing moves until the pointer has gone far enough, so that a click stays a click.
    Axis {
        is_in_lanes: bool,
        from: Point<Pixels>,
        held_moment: f64,
        scroll: Point<Pixels>,
        has_moved: bool,
    },
    Strip {
        grip: Grip,
        from_pointer: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    Start,
    Middle,
    End,
}

impl Timeline {
    /// `now` is given while the session is running, and is where calls that haven't finished end. Times are shown in `zone`.
    pub fn new(
        session: Arc<SessionDetail>,
        now: Option<Timestamp>,
        model_colours: ModelColours,
        zone: TimeZone,
        cx: &mut Context<Self>,
    ) -> Self {
        let layout = Layout::new(session, now);
        let mut timeline = Self {
            is_grouped: has_groups(&layout),
            lanes: Lanes::default(),
            zoom: Zoom::new(layout.time()),
            moves_in_time: 0,
            layout,
            model_colours,
            zone,
            open_types: HashSet::new(),
            selection: None,
            selected: None,
            hover: Hover::new(),
            drag: None,
            swipe: Swipe::default(),
            lanes_bounds: Bounds::default(),
            strip_bounds: Bounds::default(),
            scroll: ScrollHandle::new(),
            lanes_focus: cx.focus_handle().tab_stop(true),
        };
        timeline.arrange_lanes();
        timeline
    }

    /// Replaces the session by a newer state of it. What is shown and selected stays.
    pub fn set_session(&mut self, session: Arc<SessionDetail>, now: Option<Timestamp>, cx: &mut Context<Self>) {
        let pointed_at = self.hover.target().and_then(|hit| self.target(hit));
        self.layout = Layout::new(session, now);
        // Not while somebody holds the view.
        let follows_the_end = now.is_some() && self.drag.is_none();
        self.zoom.set_session(self.layout.time(), follows_the_end);
        self.arrange_lanes();
        self.hover.renew(pointed_at.and_then(|target| self.find(&target)));
        self.selected = self
            .selection
            .as_ref()
            .and_then(|selection| selection.find(&self.layout));
        if self.selected.is_none() && self.selection.take().is_some() {
            cx.emit(SelectionChanged::Lost);
        }
        cx.notify();
    }

    /// Moves on to `now` what hasn't finished.
    pub(crate) fn set_now(&mut self, now: Timestamp, cx: &mut Context<Self>) {
        self.set_session(Arc::clone(self.layout.session()), Some(now), cx);
    }

    pub(crate) fn set_zone(&mut self, zone: TimeZone, cx: &mut Context<Self>) {
        self.zone = zone;
        cx.notify();
    }

    pub fn set_model_colours(&mut self, model_colours: ModelColours, cx: &mut Context<Self>) {
        self.model_colours = model_colours;
        cx.notify();
    }

    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    pub(crate) fn view_mark(&self) -> ViewMark {
        ViewMark {
            moves_in_time: self.moves_in_time,
            scrolled: self.scroll.offset(),
        }
    }

    /// Selects something and brings it into view, close enough to make it out. Returns whether the session has its thread,
    /// and does nothing if not.
    pub fn show(&mut self, selection: Selection, cx: &mut Context<Self>) -> bool {
        let Some(item) = selection.find(&self.layout) else {
            return false;
        };
        self.change_selection(Some(selection), Some(item), cx);
        if let Some(time) = self.layout.time_of(item) {
            self.zoom.focus_on(&time);
        }
        self.reveal_lane(item);
        true
    }

    /// Whether the session has the thing itself, and not only its thread. Messages are never listed.
    pub(crate) fn lists(&self, selection: &Selection) -> bool {
        let item = selection.find(&self.layout);
        item.is_some_and(|item| !matches!(item, Item::Moment { .. }))
    }

    /// Where the lane of what is selected was last laid out, in the window.
    pub(crate) fn selected_lane(&self) -> Option<Range<Pixels>> {
        let heights = self.lanes.heights_of(&self.layout, self.selected?.thread())?;
        let top = self.lanes_bounds.top();
        Some(top + px(heights.start)..top + px(heights.end))
    }

    pub fn let_go(&mut self, cx: &mut Context<Self>) {
        self.change_selection(None, None, cx);
    }

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.change_zoom(Zoom::fit, cx);
    }

    fn has_groups(&self) -> bool {
        has_groups(&self.layout)
    }

    fn arrange_lanes(&mut self) {
        let is_grouped = self.is_grouped && self.has_groups();
        self.lanes = Lanes::new(&self.layout, is_grouped, |group| {
            let group = self.layout.group(group);
            group.is_some_and(|group| self.open_types.contains(&group.subagent_type))
        });
        self.scroll_to(-self.scroll.offset().y.as_f32());
    }

    fn scroll_to(&self, top: f32) {
        let furthest = self.lanes.height() - self.lanes_height();
        self.scroll.set_offset(point(px(0.), px(-top.clamp(0.0, furthest))));
    }

    fn set_grouped(&mut self, is_grouped: bool, cx: &mut Context<Self>) {
        self.is_grouped = is_grouped;
        self.arrange_lanes();
        self.hover.close_text();
        self.scroll_to(0.0);
        if let Some(item) = self.selected {
            self.reveal_lane(item);
        }
        cx.notify();
    }

    fn toggle_group(&mut self, group: usize, cx: &mut Context<Self>) {
        let Some(group) = self.layout.group(group) else { return };
        if !self.open_types.remove(&group.subagent_type) {
            self.open_types.insert(group.subagent_type.clone());
        }
        self.arrange_lanes();
        self.hover.close_text();
        cx.notify();
    }

    fn change_selection(&mut self, selection: Option<Selection>, item: Option<Item>, cx: &mut Context<Self>) {
        self.selected = item;
        if self.selection != selection {
            cx.emit(
                selection
                    .clone()
                    .map_or(SelectionChanged::LetGo, SelectionChanged::Selected),
            );
            self.selection = selection;
        }
        cx.notify();
    }

    fn select_in_place(&mut self, item: Item, cx: &mut Context<Self>) {
        let selection = Selection::of(item, &self.layout);
        self.change_selection(selection, Some(item), cx);
    }

    fn select(&mut self, item: Item, cx: &mut Context<Self>) {
        self.select_in_place(item, cx);
        if let Some(time) = self.layout.time_of(item) {
            self.zoom.reveal(&time);
        }
        self.reveal_lane(item);
    }

    fn reveal_lane(&mut self, item: Item) {
        let thread = item.thread();
        let group = self.layout.group_of(thread).and_then(|group| self.layout.group(group));
        if let Some(group) = group.filter(|_| self.lanes.is_grouped()) {
            let has_time = self.layout.time_of(Item::Thread(thread)).is_some();
            if has_time && self.open_types.insert(group.subagent_type.clone()) {
                self.arrange_lanes();
            }
        }
        let Some(heights) = self.lanes.heights_of(&self.layout, thread) else {
            return;
        };
        let visible = self.lanes_height();
        let top = -self.scroll.offset().y.as_f32();
        self.scroll_to(top.min(heights.start).max(heights.end - visible));
    }

    fn lanes_height(&self) -> f32 {
        self.lanes.height().min(MOST_LANES_HEIGHT)
    }

    fn select_beside(&mut self, direction: InTime, cx: &mut Context<Self>) {
        let next = match self.selected {
            Some(item) => neighbours::beside(&self.layout, &self.lanes, item, direction),
            None => self.first_shown(),
        };
        if let Some(next) = next {
            self.select(next, cx);
        }
    }

    fn select_across(&mut self, direction: Across, cx: &mut Context<Self>) {
        let next = match self.selected {
            Some(item) => neighbours::across(&self.layout, &self.lanes, item, direction),
            None => self.first_shown(),
        };
        if let Some(next) = next {
            self.select(next, cx);
        }
    }

    fn select_end(&mut self, direction: InTime, cx: &mut Context<Self>) {
        let Some(item) = self.selected.or_else(|| self.first_shown()) else {
            return;
        };
        let moments = self.layout.thread(item.thread()).map(layout::Thread::moments);
        let moment = moments.and_then(|moments| match direction {
            InTime::Before => moments.first(),
            InTime::After => moments.last(),
        });
        if let Some((_, item)) = moment.copied() {
            self.select(item, cx);
        }
    }

    fn select_thread_or_call(&mut self, cx: &mut Context<Self>) {
        let next = match self.selected {
            None => self.first_shown(),
            Some(Item::Thread(thread)) => {
                let shown = self.zoom.shown();
                let moments = self.layout.thread(thread).map_or(&[][..], layout::Thread::moments);
                let first = moments.partition_point(|(at, _)| (*at as f64) < shown.start);
                moments.get(first).or(moments.last()).map(|(_, item)| *item)
            }
            Some(item) => Some(Item::Thread(item.thread())),
        };
        if let Some(next) = next {
            self.select(next, cx);
        }
    }

    fn first_shown(&self) -> Option<Item> {
        neighbours::first_shown(&self.layout, &self.lanes, self.zoom.shown())
    }

    fn change_zoom(&mut self, change: impl FnOnce(&mut Zoom), cx: &mut Context<Self>) {
        let before = self.zoom.clone();
        change(&mut self.zoom);
        if self.zoom != before {
            self.moves_in_time += 1;
            self.hover.forget(cx);
            cx.notify();
        }
    }

    fn zoom_by_step(&mut self, factor: f64, cx: &mut Context<Self>) {
        let shown = self.zoom.shown();
        let selected = self.selected.and_then(|item| self.layout.time_of(item));
        let anchor = selected
            .map(|time| f64::midpoint(time.start as f64, time.end as f64))
            .filter(|at| shown.contains(at))
            .map_or(0.5, |at| (at - shown.start) / (shown.end - shown.start));
        self.change_zoom(|zoom| zoom.zoom(factor, anchor), cx);
    }

    fn target(&self, hit: Hit) -> Option<Target> {
        match hit {
            Hit::Item(item) => Selection::of(item, &self.layout).map(Target::Item),
            Hit::ClosedGroup(group) => {
                let group = self.layout.group(group)?;
                Some(Target::Group(group.subagent_type.clone()))
            }
        }
    }

    fn find(&self, target: &Target) -> Option<Hit> {
        match target {
            Target::Item(selection) => selection.find(&self.layout).map(Hit::Item),
            Target::Group(subagent_type) => {
                let mut groups = self.layout.groups().iter();
                let group = groups.position(|group| group.subagent_type == *subagent_type);
                group.map(Hit::ClosedGroup)
            }
        }
    }

    fn shown_time(&self) -> Range<Timestamp> {
        self.zoom.shown().start as Timestamp..self.zoom.shown().end as Timestamp
    }
}

fn has_groups(layout: &Layout) -> bool {
    layout.subagents().count() > MOST_WITH_OWN_LANE
}
