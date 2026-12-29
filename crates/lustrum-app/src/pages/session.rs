mod findings;
mod subagents;
mod tables;
#[cfg(test)]
mod tests;
mod words;

use std::{collections::HashSet, path::Path, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    App, AppContext, Context, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Pixels, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, TestSupportExt, Window, actions, canvas, div, point, prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use lustrum_model::{Cost, Group, SessionDetail, SessionKey, SessionRequest, Timestamp};

use crate::{
    data::{Content, Data, FilterChanged, Panel, Place},
    data_colours::ColourPlaces,
    navigation::{GoBack, Navigation},
    panel_view::{panel_view, trouble_line},
    timeline::{MOST_WITH_OWN_LANE, ModelColours, Selection, SelectionChanged, Timeline, models_by_cost},
    ui::{ActiveColours, Button, HoverText, Icon, TextStyles, scroll_area, size, top_bar},
};
use words::{Fact, Headline};

/// Has to match the order of the children in `render`.
const TIMELINE_PLACE: usize = 1;
/// From this width of the page on, the headline numbers are in one row.
const LEAST_WIDTH_FOR_ONE_ROW: f32 = 1040.;
/// How often the present moves on for a session that runs.
const TICK: Duration = Duration::from_secs(5);

actions!(lustrum, [ScrollUp, ScrollDown]);

/// What stays in view from before `Page Up` or `Page Down`.
const KEPT_IN_VIEW: Pixels = px(40.);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("pageup", ScrollUp, None),
        KeyBinding::new("pagedown", ScrollDown, None),
    ]);
}

/// Lets the keys that scroll the page reach it from everywhere in `element`, which has to contain whatever has the
/// focus there.
pub(crate) fn with_scroll_keys<E: InteractiveElement>(page: &Entity<SessionPage>, element: E) -> E {
    let (up, down) = (page.clone(), page.clone());
    element
        .on_action(move |_: &ScrollUp, _, cx| up.update(cx, |page, cx| page.scroll_by_page(1., cx)))
        .on_action(move |_: &ScrollDown, _, cx| down.update(cx, |page, cx| page.scroll_by_page(-1., cx)))
}

type Reveal = Rc<dyn Fn(&Path, &mut App)>;

pub struct SessionPage {
    session: SessionKey,
    data: Data,
    panel: Entity<Panel<SessionRequest>>,
    shown: Option<Shown>,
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

struct Shown {
    detail: Arc<SessionDetail>,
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

    pub fn timeline(&self) -> Option<&Entity<Timeline>> {
        self.shown.as_ref().map(|shown| &shown.timeline)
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
        let picture = self.data.running.read(cx).picture();
        let is_running = picture.is_some_and(|picture| picture.sessions.contains_key(&self.session));
        if let Some(shown) = &self.shown
            && Arc::ptr_eq(&shown.detail, &detail)
            && shown.now.is_some() == is_running
            && shown.zone == zone
        {
            return;
        }
        let now = is_running.then(|| self.data.now());
        self.show(detail, now, zone, cx);
        self.keep_time(cx);
    }

    fn keep_time(&mut self, cx: &mut Context<Self>) {
        let is_running = self.shown.as_ref().is_some_and(|shown| shown.now.is_some());
        if !is_running || !self.data.shown.read(cx).shows(Place::Session, cx) {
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
        if shown.timeline.update(cx, |timeline, cx| timeline.set_now(now, cx)) {
            shown.now = Some(now);
            cx.notify();
        }
    }

    /// Shows the session, or a newer state of it. `now` is given while it runs, and times are written in `zone`.
    fn show(&mut self, detail: Arc<SessionDetail>, now: Option<Timestamp>, zone: TimeZone, cx: &mut Context<Self>) {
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
                shown.now = now;
                shown.model_colours = model_colours;
                shown.zone = zone;
            }
            None => {
                let mut places = ColourPlaces::default();
                places.renew(model_costs(&detail));
                let model_colours = places.of_models();
                let timeline = cx.new(|cx| Timeline::new(detail.clone(), now, model_colours.clone(), zone.clone(), cx));
                let subscription = cx.subscribe(&timeline, |page, _, _: &SelectionChanged, cx| {
                    page.is_selection_new = true;
                    cx.notify();
                });
                self.shown = Some(Shown {
                    is_grouped: subagents::subagents(&detail).count() > MOST_WITH_OWN_LANE,
                    detail,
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

    fn scroll_by_page(&mut self, pages: f32, cx: &mut Context<Self>) {
        let step = (self.scroll.bounds().size.height - KEPT_IN_VIEW).max(KEPT_IN_VIEW);
        let lowest = -self.scroll.max_offset().y;
        let offset = self.scroll.offset();
        let y = (offset.y + step * pages).max(lowest).min(px(0.));
        self.scroll.set_offset(point(offset.x, y));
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

    fn show_in_timeline(&mut self, selection: Selection, timeline: &Entity<Timeline>, cx: &mut Context<Self>) {
        if timeline.update(cx, |timeline, cx| timeline.show(selection, cx)) {
            self.scroll.scroll_to_item(TIMELINE_PLACE);
            self.is_lane_wanted = true;
            cx.notify();
        }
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
        let facts = words::facts(&shown.detail, shown.now, &shown.zone);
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
            .child(content)
    }
}
