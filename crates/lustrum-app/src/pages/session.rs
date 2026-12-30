mod subagents;
mod tables;
#[cfg(test)]
mod tests;
mod words;

use std::{collections::HashSet, path::Path, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    App, AppContext, Context, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    TestSupportExt, Window, canvas, div, point, prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use lustrum_model::{Cost, Group, LiveState, SessionDetail, SessionKey, SessionRequest, Timestamp};

use crate::{
    data::{Content, Data, FilterChanged, Panel, Place},
    data_colours::ColourPlaces,
    navigation::{GoBack, Navigation, Opening},
    panel_view::{panel_view, trouble_line},
    timeline::{MOST_WITH_OWN_LANE, ModelColours, Selection, SelectionChanged, Timeline, ViewMark, models_by_cost},
    ui::{ActiveColours, Button, HoverText, Icon, TextStyles, scroll_area, size, top_bar},
};
use words::{Fact, Headline};

/// Has to match the order of the children in `render`.
const TIMELINE_PLACE: usize = 1;
const LEAST_WIDTH_FOR_ONE_ROW: f32 = 1040.;
/// How often the present moves on for a session that runs.
const TICK: Duration = Duration::from_secs(5);

type Reveal = Rc<dyn Fn(&Path, &mut App)>;

pub struct SessionPage {
    session: SessionKey,
    data: Data,
    panel: Entity<Panel<SessionRequest>>,
    shown: Option<Shown>,
    wait: Option<Wait>,
    scroll: ScrollHandle,
    bar_focus: FocusHandle,
    had_bar_focus: bool,
    open_types: HashSet<Option<String>>,
    /// Whether the selected lane has yet to be scrolled into view, which needs it laid out.
    is_lane_wanted: bool,
    /// Wants its lane too if the keyboard chose it.
    is_selection_new: bool,
    is_out_of_reach: bool,
    /// Whether the headline numbers fit in one row, as last laid out.
    is_one_row: Option<bool>,
    /// Only while the session runs and can be seen.
    tick: Option<Task<()>>,
    reveal: Reveal,
    _subscriptions: [Subscription; 4],
}

/// For an answer that has what the session was opened at.
struct Wait {
    opening: Opening,
    /// Said while the session doesn't even have the thread.
    missing: Option<&'static str>,
    /// `None` until the page is laid out with what there is of it.
    view: Option<View>,
}

/// Where the page is scrolled to, and the timeline on it.
type View = (Point<Pixels>, ViewMark);

struct Shown {
    detail: Arc<SessionDetail>,
    is_running: bool,
    /// Only while it is at work, because a session that is left open draws nothing on.
    now: Option<Timestamp>,
    timeline: Entity<Timeline>,
    places: ColourPlaces,
    model_colours: ModelColours,
    zone: TimeZone,
    /// Never changes by itself, so that new subagents don't rearrange what somebody is looking at.
    is_grouped: bool,
    _subscription: Subscription,
}

impl SessionPage {
    pub fn new(session: SessionKey, data: Data, cx: &mut Context<Self>) -> Self {
        let request = SessionRequest {
            id: session.id.clone(),
            agent_type: Some(session.agent_type.clone()),
            sync: false,
        };
        let panel = data.panel(Place::Session, move |_| request.clone(), cx);
        let page = cx.entity();
        data.running
            .update(cx, |running, cx| running.follow_for(&page, Place::Session, cx));
        let subscriptions = [
            cx.observe(&panel, |page, _, cx| {
                page.follow_data(cx);
                cx.notify();
            }),
            cx.observe(&data.running, |page, _, cx| page.follow_data(cx)),
            cx.observe(&data.shown, |page, _, cx| page.keep_time(cx)),
            cx.subscribe(&data.filter, |page, _, _: &FilterChanged, cx| page.follow_data(cx)),
        ];
        Self {
            session,
            data,
            panel,
            shown: None,
            wait: None,
            scroll: ScrollHandle::new(),
            bar_focus: cx.focus_handle(),
            had_bar_focus: false,
            open_types: HashSet::new(),
            is_lane_wanted: false,
            is_selection_new: false,
            is_out_of_reach: false,
            is_one_row: None,
            tick: None,
            reveal: Rc::new(|path, cx| cx.reveal_path(path)),
            _subscriptions: subscriptions,
        }
    }

    pub fn session(&self) -> &SessionKey {
        &self.session
    }

    pub fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    pub fn timeline(&self) -> Option<&Entity<Timeline>> {
        self.shown.as_ref().map(|shown| &shown.timeline)
    }

    pub fn begin_with(&mut self, opening: Opening, cx: &mut Context<Self>) {
        self.wait = Some(Wait {
            opening,
            missing: None,
            view: None,
        });
        self.show_opening(cx);
    }

    /// If only the thread is there yet, the place in time is shown until an answer has the rest.
    fn show_opening(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let Some(wait) = self.wait.take() else { return };
        cx.notify();
        let timeline = shown.timeline.clone();
        let selection = match &wait.opening {
            Opening::At(selection) => Some(selection.clone()),
            Opening::Finding(finding) => tables::leads_to(finding, &shown.detail),
        };
        let Some(selection) = selection else { return };
        let (opening, missing) = if !self.show_in_timeline(selection.clone(), &timeline, cx) {
            (wait.opening, Some(words::missing(selection.thread())))
        } else if timeline.read(cx).lists(&selection) {
            return;
        } else {
            (Opening::At(selection), None)
        };
        self.wait = Some(Wait {
            opening,
            missing,
            view: None,
        });
    }

    fn go_on_waiting(&mut self, cx: &mut Context<Self>) {
        let (Some(shown), Some(wait)) = (&self.shown, &mut self.wait) else {
            return;
        };
        let timeline = shown.timeline.read(cx);
        let is_place_shown = matches!(
            &wait.opening,
            Opening::At(selection) if timeline.selection() == Some(selection) && !timeline.lists(selection)
        );
        if is_place_shown {
            wait.view = None;
        } else {
            self.show_opening(cx);
        }
    }

    /// Whoever has moved the view is looking at something else, which an answer must not take away.
    fn end_wait_if_view_moved(&mut self, cx: &App) {
        let seen = self.wait.as_ref().and_then(|wait| wait.view);
        if seen.is_some() && seen != self.view(cx) {
            self.wait = None;
        }
    }

    fn view(&self, cx: &App) -> Option<View> {
        let timeline = self.timeline()?.read(cx);
        Some((self.scroll.offset(), timeline.view_mark()))
    }

    fn remember_view(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let view = self.view(cx);
        if let Some(wait) = &mut self.wait {
            wait.view = wait.view.or(view);
        }
    }

    fn follow_selection(&mut self, change: &SelectionChanged) {
        self.is_selection_new = true;
        let goes_on = match change {
            SelectionChanged::Selected(selected) => {
                matches!(&self.wait, Some(Wait { opening: Opening::At(awaited), .. }) if awaited == selected)
            }
            SelectionChanged::LetGo => false,
            SelectionChanged::Lost => true,
        };
        if !goes_on {
            self.wait = None;
        }
    }

    /// Hands on what is new: the session itself, whether it runs, or the time zone.
    fn follow_data(&mut self, cx: &mut Context<Self>) {
        let Content::Value { value, .. } = self.panel.read(cx).content(cx) else {
            return;
        };
        let detail = Arc::clone(value);
        let Some(zone) = self.data.filter.read(cx).time_zone().cloned() else {
            return;
        };
        // Without a picture of what runs, what was last known stands.
        let known = self.data.running.read(cx).picture().map(|picture| {
            let session = picture.sessions.get(&self.session);
            let is_at_work = session.is_some_and(|session| is_at_work(session.summary.state));
            (session.is_some(), is_at_work)
        });
        let before = self.shown.as_ref().map(|shown| (shown.is_running, shown.now.is_some()));
        let (is_running, is_at_work) = known.or(before).unwrap_or_default();
        let is_new = !self.shown.as_ref().is_some_and(|shown| {
            Arc::ptr_eq(&shown.detail, &detail) && before == Some((is_running, is_at_work)) && shown.zone == zone
        });
        if is_new {
            let last = self.shown.as_ref().and_then(|shown| shown.now);
            let now = is_at_work.then(|| last.filter(|_| known.is_none()).unwrap_or_else(|| self.data.now()));
            self.end_wait_if_view_moved(cx);
            self.show(detail, is_running, now, zone, cx);
            self.go_on_waiting(cx);
        }
        self.keep_time(cx);
    }

    fn keep_time(&mut self, cx: &mut Context<Self>) {
        let is_at_work = self.shown.as_ref().is_some_and(|shown| shown.now.is_some());
        let is_known = self.data.running.read(cx).picture().is_some();
        if !is_at_work || !is_known || !self.data.shown.read(cx).shows(Place::Session, cx) {
            self.tick = None;
        } else if self.tick.is_none() {
            // What was last seen can be long ago.
            self.move_now(cx);
            self.tick = Some(cx.spawn(async move |page, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if page.update(cx, Self::move_now).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn move_now(&mut self, cx: &mut Context<Self>) {
        let now = self.data.now();
        let Some(shown) = self.shown.as_mut().filter(|shown| shown.now.is_some()) else {
            return;
        };
        shown.timeline.update(cx, |timeline, cx| timeline.set_now(now, cx));
        shown.now = Some(now);
    }

    /// Shows the session, or a newer state of it. `now` is given while it is at work, and times are written in `zone`.
    fn show(
        &mut self,
        detail: Arc<SessionDetail>,
        is_running: bool,
        now: Option<Timestamp>,
        zone: TimeZone,
        cx: &mut Context<Self>,
    ) {
        match &mut self.shown {
            Some(shown) => {
                let path =
                    |detail: &SessionDetail| detail.transcript.as_ref().map(|transcript| transcript.path.clone());
                if path(&shown.detail) != path(&detail) {
                    self.is_out_of_reach = false;
                }
                shown.places.renew(model_costs(&detail));
                let model_colours = shown.places.of_models();
                shown.timeline.update(cx, |timeline, cx| {
                    timeline.set_zone(zone.clone(), cx);
                    timeline.set_session(detail.clone(), now, cx);
                    timeline.set_model_colours(model_colours.clone(), cx);
                });
                shown.detail = detail;
                shown.is_running = is_running;
                shown.now = now;
                shown.model_colours = model_colours;
                shown.zone = zone;
            }
            None => {
                let mut places = ColourPlaces::default();
                places.renew(model_costs(&detail));
                let model_colours = places.of_models();
                let timeline = cx.new(|cx| Timeline::new(detail.clone(), now, model_colours.clone(), zone.clone(), cx));
                let subscription = cx.subscribe(&timeline, |page, _, change: &SelectionChanged, cx| {
                    page.follow_selection(change);
                    cx.notify();
                });
                self.shown = Some(Shown {
                    is_grouped: subagents::subagents(&detail).count() > MOST_WITH_OWN_LANE,
                    detail,
                    is_running,
                    now,
                    timeline,
                    places,
                    model_colours,
                    zone,
                    _subscription: subscription,
                });
            }
        }
        cx.notify();
    }

    /// The top of the page comes into view with the bar above it.
    fn follow_focus_to_bar(&mut self, window: &Window, cx: &App) {
        let has_focus = self.bar_focus.contains_focused(window, cx);
        if has_focus && !self.had_bar_focus && window.last_input_was_keyboard() {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        self.had_bar_focus = has_focus;
    }

    /// Returns whether the session has the thread of it.
    fn show_in_timeline(&mut self, selection: Selection, timeline: &Entity<Timeline>, cx: &mut Context<Self>) -> bool {
        let is_there = timeline.update(cx, |timeline, cx| timeline.show(selection, cx));
        if is_there {
            self.scroll.scroll_to_item(TIMELINE_PLACE);
            self.is_lane_wanted = true;
            cx.notify();
        }
        is_there
    }

    fn scroll_to_lane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_chosen_by_key = std::mem::take(&mut self.is_selection_new) && window.last_input_was_keyboard();
        if !(std::mem::take(&mut self.is_lane_wanted) || is_chosen_by_key) {
            return;
        }
        let Some(lane) = self.timeline().and_then(|timeline| timeline.read(cx).selected_lane()) else {
            return;
        };
        let seen = self.scroll.bounds();
        // Its top wins if it is taller than what is seen.
        let up = (lane.end - seen.bottom()).max(px(0.)).min(lane.start - seen.top());
        if up != px(0.) {
            self.scroll.set_offset(self.scroll.offset() - point(px(0.), up));
            window.on_next_frame(|window, _| window.refresh());
        }
    }

    /// Looks for the file first, because showing one that isn't there fails with a log message that names it.
    fn show_transcript(&mut self, path: String, cx: &mut Context<Self>) {
        let found = cx.background_spawn(async move {
            let exists = Path::new(&path).try_exists().unwrap_or(false);
            (path, exists)
        });
        cx.spawn(async move |page, cx| {
            let (path, exists) = found.await;
            page.update(cx, |page, cx| {
                page.is_out_of_reach = !exists;
                if exists {
                    (page.reveal)(Path::new(&path), cx);
                } else {
                    tracing::debug!(path, "the transcript file can't be reached");
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = self.data.navigation.read(cx).page().name();
        let navigation = self.data.navigation.clone();
        let back = Button::new("back", page.clone(), move |_, _, cx| {
            navigation.update(cx, Navigation::go_back);
        })
        .icon(Icon::Back)
        .name(format!("Back to {page}"))
        .shortcut_of(GoBack)
        .quiet();
        let title = self.shown.as_ref().map(|shown| {
            let title = words::title(&shown.detail);
            div()
                .id("title")
                .test_support()
                .role(Role::Heading)
                .aria_label(title.clone())
                .min_w_0()
                .truncate()
                .strong()
                .hover_text(title.clone())
                .child(title)
        });
        top_bar(cx)
            .pl(px(16.))
            .gap(px(6.))
            .child(back)
            .children(title)
            .child(div().flex_1())
            .children(self.transcript(cx))
    }

    fn transcript(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let shown = self.shown.as_ref()?;
        let quiet = cx.colours().quiet_text;
        let words = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .test_support()
                .role(Role::Status)
                .aria_label(text)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_color(quiet)
                .child(text)
        };
        Some(match &shown.detail.transcript {
            None => words("no-transcript", "No transcript file is known").into_any_element(),
            Some(transcript) if transcript.expired => words("expired", "Transcript has expired")
                .child(Icon::Folder.with_size(px(14.)))
                .flex_row_reverse()
                .hover_text("It has gone from its folder. What was read from it is kept.")
                .into_any_element(),
            Some(transcript) => {
                let path = transcript.path.clone();
                let show = cx.listener(move |page, _, _, cx| page.show_transcript(path.clone(), cx));
                let note = self
                    .is_out_of_reach
                    .then(|| words("out-of-reach", "The file can't be reached from here"));
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .children(note)
                    .child(Button::new("transcript", "Show transcript file", show).icon(Icon::Folder))
                    .into_any_element()
            }
        })
    }

    fn summary(&self, shown: &Shown, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let quiet = cx.colours().quiet_text;
        let facts = words::facts(&shown.detail, shown.is_running, &shown.zone);
        let facts = facts.into_iter().enumerate().map(|(place, fact)| {
            let (text, name, is_project, is_branch) = match fact {
                Fact::Project(text) => (text.clone(), format!("Project: {text}"), true, false),
                Fact::Branch(text) => (text.clone(), format!("Branch: {text}"), false, true),
                Fact::Other(text) => (text.clone(), text, false, false),
            };
            let name = if text.ends_with("not known") {
                text.clone()
            } else {
                name
            };
            let text = SharedString::from(text);
            div()
                .id(("fact", place))
                .test_support()
                .role(Role::Label)
                .aria_label(name)
                .max_w_full()
                .truncate()
                .when(!is_project, |fact| fact.text_color(quiet))
                .when(is_branch, TextStyles::distinct_letters)
                .hover_text(text.clone())
                .child(text)
        });
        // Until the first layout, the window is the best guess.
        let is_one_row = self
            .is_one_row
            .unwrap_or_else(|| is_wide_enough(window.viewport_size().width - size::NAVIGATION_WIDTH));
        let columns = if is_one_row { 7 } else { 4 };
        let page = cx.entity();
        let measure = canvas(
            move |bounds, window, cx| {
                // The width that the page really gets, which on Linux isn't that of the window.
                let is_one_row = is_wide_enough(bounds.size.width + size::PAGE_PADDING * 2.);
                page.update(cx, |page, _| {
                    if page.is_one_row.replace(is_one_row) != Some(is_one_row) {
                        window.on_next_frame(|window, _| window.refresh());
                    }
                });
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        let headlines = words::headlines(&shown.detail);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(12.))
            .child(measure)
            .child(div().flex().flex_wrap().gap_x(px(20.)).children(facts))
            .child(
                div()
                    .grid()
                    .grid_cols(columns)
                    .gap_x(px(16.))
                    .gap_y(px(12.))
                    .children(headlines.into_iter().map(|headline| number(headline, cx))),
            )
    }
}

fn is_wide_enough(page: Pixels) -> bool {
    page >= px(LEAST_WIDTH_FOR_ONE_ROW)
}

/// Whether something of it may still be going on. One that waits for a person has a call that is open.
fn is_at_work(state: Option<LiveState>) -> bool {
    !matches!(state, None | Some(LiveState::Idle))
}

fn model_costs(session: &SessionDetail) -> impl Iterator<Item = (Group, Cost)> {
    models_by_cost(&session.threads)
        .into_iter()
        .map(|(model, nanodollars)| {
            let cost = Cost {
                nanodollars,
                unpriced_tokens: 0,
            };
            (Group::Model(Some(model.to_owned())), cost)
        })
}

fn said<T: Into<SharedString>>(text: T) -> impl IntoElement + Styled + use<T> {
    let text = text.into();
    div()
        .id(ElementId::Name(text.clone()))
        .role(Role::Label)
        .aria_label(text.clone())
        .child(text)
        .test_support()
}

/// Calls `then` once what comes before it has been laid out.
fn after_layout(
    page: Entity<SessionPage>,
    then: fn(&mut SessionPage, &mut Window, &mut Context<SessionPage>),
) -> impl IntoElement {
    let prepaint = move |_, window: &mut Window, cx: &mut App| page.update(cx, |page, cx| then(page, window, cx));
    canvas(prepaint, |_, (), _, _| {}).absolute()
}

fn number(headline: Headline, cx: &App) -> impl IntoElement + use<> {
    let quiet = cx.colours().quiet_text;
    let mut name = format!("{}: {}", headline.label, headline.value);
    if !headline.second.is_empty() {
        name = format!("{name}. {}", headline.second);
    }
    if !headline.exact.is_empty() {
        name = format!("{name}. Exactly {}", headline.exact);
    }
    div()
        .id(headline.label)
        .test_support()
        .role(Role::Group)
        .aria_label(name)
        .min_w_0()
        .when(!headline.exact.is_empty(), |number| number.hover_text(headline.exact))
        .child(div().label().text_color(quiet).child(headline.label))
        .child(div().session_headline().tabular_figures().child(headline.value))
        .child(div().label().text_color(quiet).child(headline.second))
}

impl Render for SessionPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_focus_to_bar(window, cx);
        let bar = div().flex_none().track_focus(&self.bar_focus).child(self.bar(cx));
        let trouble = match self.panel.read(cx).content(cx) {
            Content::Value { trouble, .. } => trouble.cloned(),
            Content::Nothing { .. } | Content::Failed(_) => None,
        };
        let trouble = trouble.map(|trouble| {
            div()
                .id(("panel", self.panel.entity_id()))
                .flex_none()
                .px(size::PAGE_PADDING)
                .child(trouble_line(&trouble, &self.panel, cx))
        });
        let missing = self.wait.as_ref().and_then(|wait| wait.missing).map(|missing| {
            div()
                .id("missing")
                .test_support()
                .role(Role::Status)
                .aria_label(missing)
                .flex_none()
                .px(size::PAGE_PADDING)
                .py(px(8.))
                .text_color(cx.colours().quiet_text)
                .child(missing)
        });
        let content = self.shown.as_ref().map(|shown| {
            let summary = self.summary(shown, window, cx);
            // Without any time, the timeline would have to make some up.
            let timeline = if shown.detail.summary.started_at.is_none() {
                div()
                    .flex_none()
                    .child(said("No times are known").text_color(cx.colours().quiet_text))
            } else {
                div()
                    .relative()
                    .flex_none()
                    .child(shown.timeline.clone())
                    .child(after_layout(cx.entity(), Self::scroll_to_lane))
            };
            let below = div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_start()
                .gap(size::COLUMN_GAP)
                .child(tables::tools(shown, self, cx))
                .child(tables::subagent_table(shown, self, cx))
                .child(tables::finding_list(shown, self, cx));
            let scrolled = div()
                .id("session-scroll")
                .flex()
                .flex_col()
                .gap(px(20.))
                .px(size::PAGE_PADDING)
                .py(px(20.))
                .child(summary)
                .child(timeline)
                .child(below);
            div().flex_1().min_h_0().child(scroll_area(&self.scroll, scrolled))
        });
        let content = match content {
            Some(content) => content.into_any_element(),
            None => {
                let (panel, data) = (self.panel.clone(), self.data.clone());
                let view = panel_view(&panel, &data, window, cx, |_, _, _, _| div());
                div().flex_1().min_h_0().child(view).into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .children(trouble)
            .children(missing)
            .child(content)
            .child(after_layout(cx.entity(), Self::remember_view))
    }
}
