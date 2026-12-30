//! Goes to a page, project or session by its name.

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, TestSupportExt, Window, actions, div, px,
};
use jiff::{Timestamp, tz::TimeZone};
use lustrum_format::one_line;
use lustrum_model::{FindSessionsRequest, FoundSession, ProjectKey, SessionKey};

use crate::{
    data::{Content, Data, Panel, Place},
    filter_bar::{Condition, Names, ProjectNames, Value},
    navigation::Page,
    ui::{Icon, ListItem, ListKind, PickEvent, PickList, floating},
    wording::UNTITLED,
};

actions!(lustrum, [CloseGoTo, StayInGoTo]);

const KEY_CONTEXT: &str = "GoTo";
const MOST_SESSIONS: u32 = 8;
const MOST_PROJECTS: usize = 5;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CloseGoTo, Some(KEY_CONTEXT)),
        // Nothing behind it may get the focus.
        KeyBinding::new("tab", StayInGoTo, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", StayInGoTo, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Page(Page),
    Project(ProjectKey),
    Session(SessionKey),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen(pub Option<Target>);

pub struct GoTo {
    data: Data,
    projects: ProjectNames,
    sessions: Entity<Panel<FindSessionsRequest>>,
    list: Entity<PickList>,
    targets: HashMap<SharedString, Target>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Chosen> for GoTo {}

impl Focusable for GoTo {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.list.focus_handle(cx)
    }
}

impl GoTo {
    pub fn new(data: Data, projects: ProjectNames, window: &mut Window, cx: &mut Context<Self>) -> Self {
        projects.update(cx, Panel::ask_again);
        let sessions = data.panel(Place::Everywhere, |_| find(SharedString::default()), cx);
        let list = cx.new(|cx| {
            PickList::new("Pages, projects and sessions", ListKind::Options, cx)
                .filtered_elsewhere()
                .searchable("Page, project or session", window, cx)
        });
        let view = cx.entity();
        data.running
            .update(cx, |running, cx| running.follow_for(&view, Place::Everywhere, cx));
        let subscriptions = vec![
            cx.observe(&projects, |go_to, _, cx| go_to.fill(cx)),
            cx.observe(&sessions, |go_to, _, cx| go_to.fill(cx)),
            cx.observe(&data.running, |go_to, _, cx| go_to.fill(cx)),
            cx.subscribe(&list, |go_to, _, event, cx| match event {
                PickEvent::Picked(id) => {
                    if let Some(target) = go_to.targets.get(id) {
                        cx.emit(Chosen(Some(target.clone())));
                    }
                }
                PickEvent::Typed(text) => {
                    let text = text.clone();
                    go_to.sessions.update(cx, |sessions, cx| {
                        sessions.change_question(move |_| find(text.clone()), cx);
                    });
                    go_to.fill(cx);
                }
            }),
        ];
        let mut go_to = Self {
            data,
            projects,
            sessions,
            list,
            targets: HashMap::new(),
            _subscriptions: subscriptions,
        };
        go_to.fill(cx);
        go_to
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        let text = self.list.read(cx).query().trim().to_lowercase();
        let mut targets = HashMap::new();
        let mut items = Vec::new();
        let mut add = |target: Target, item: ListItem| {
            targets.insert(item.id.clone(), target);
            items.push(item);
        };

        for page in Page::ALL {
            let name = page.name();
            if name.to_lowercase().contains(&text) {
                let item = ListItem {
                    icon: Some(page.icon(false)),
                    heading: Some("Pages".into()),
                    ..ListItem::new(format!("page {name}"), name)
                };
                add(Target::Page(page), item);
            }
        }

        if !text.is_empty()
            && let Content::Value { value, .. } = self.projects.read(cx).content(cx)
        {
            let names = Names {
                projects: value,
                ..Names::default()
            };
            let found = Condition::Project
                .known(&names)
                .into_iter()
                .filter(|named| named.label.to_lowercase().contains(&text))
                .take(MOST_PROJECTS);
            for named in found {
                let id = format!("project {}", named.value.id());
                let Value::Project(Some(key)) = named.value else {
                    continue;
                };
                let item = ListItem {
                    icon: Some(Icon::Folder),
                    heading: Some("Projects".into()),
                    detail: named.detail.map(SharedString::from),
                    ..ListItem::new(id, named.label)
                };
                add(Target::Project(key), item);
            }
        }

        let mut empty: SharedString = "Nothing found".into();
        let mut note = None;
        match self.sessions.read(cx).content(cx) {
            Content::Value {
                question,
                value,
                trouble,
                ..
            } => {
                let is_current = question.text.trim().to_lowercase() == text;
                let found = value.iter().filter(|found| {
                    // An older answer only stands in for what of it still matches.
                    is_current
                        || found
                            .title
                            .as_ref()
                            .is_some_and(|title| title.to_lowercase().contains(&text))
                });
                for found in found {
                    add(Target::Session(found.session.clone()), self.session_item(found, cx));
                }
                if !is_current {
                    note =
                        trouble.map(|trouble| SharedString::from(format!("{}. {}", trouble.what, trouble.next_step)));
                    empty = note.clone().unwrap_or_else(|| "Searching".into());
                }
            }
            Content::Nothing { .. } => empty = "Searching".into(),
            Content::Failed(trouble) => empty = format!("{}. {}", trouble.what, trouble.next_step).into(),
        }

        self.targets = targets;
        self.list.update(cx, |list, cx| {
            list.set_empty(empty, cx);
            list.set_note(note, cx);
            list.set_items(items, cx);
        });
    }

    fn session_item(&self, found: &FoundSession, cx: &App) -> ListItem {
        let filter = self.data.filter.read(cx);
        let zone = filter.time_zone().cloned().unwrap_or(TimeZone::UTC);
        let running = self.data.running.read(cx).recent_picture();
        let is_running = running.is_some_and(|picture| picture.sessions.contains_key(&found.session));
        let at = found.ended_at.or(found.started_at);
        let at = at.and_then(|at| Timestamp::from_millisecond(at).ok());
        let date = at.map(|at| {
            let date = at.to_zoned_datetime(zone).date();
            let is_this_year = filter.today().is_some_and(|today| today.year() == date.year());
            date.strftime(if is_this_year { "%-d %b" } else { "%-d %b %Y" })
                .to_string()
        });
        let trailing: Vec<String> = date
            .into_iter()
            .chain(is_running.then(|| "running".to_owned()))
            .collect();
        let title = one_line(found.title.as_deref().unwrap_or(UNTITLED)).into_owned();
        let id = format!("session {} {}", found.session.agent_type, found.session.id);
        ListItem {
            icon: Some(Icon::Sessions),
            heading: Some("Sessions".into()),
            trailing: (!trailing.is_empty()).then(|| trailing.join(", ").into()),
            description: found
                .project
                .as_ref()
                .map(|project| one_line(&project.display_name).into_owned().into()),
            ..ListItem::new(id, title)
        }
    }
}

fn find(text: SharedString) -> FindSessionsRequest {
    FindSessionsRequest {
        text: text.trim().to_owned(),
        limit: MOST_SESSIONS,
    }
}

impl Render for GoTo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let close = cx.listener(|_, _, _, cx| cx.emit(Chosen(None)));
        let panel = floating(cx)
            .id("go-to-panel")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Go to")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|_, _: &CloseGoTo, _, cx| cx.emit(Chosen(None))))
            .on_action(|_: &StayInGoTo, _, _| {})
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(405.))
            .max_w_full()
            .p(px(6.))
            .child(self.list.clone());
        div()
            .id("go-to")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(62.))
            .px(px(24.))
            .on_mouse_down(MouseButton::Left, close)
            .child(panel)
    }
}
