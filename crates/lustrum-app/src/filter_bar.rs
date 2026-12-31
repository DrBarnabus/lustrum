//! The bar above a page with the one filter of the app: the dates, a chip for each condition, and the menus that
//! change them.

mod conditions;
#[cfg(test)]
mod tests;
mod way_out;

use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, TestSupportExt,
    Window, div, prelude::FluentBuilder, px,
};
use jiff::civil::Date;
use lustrum_format::{counted, size};
use lustrum_model::{
    DateRange, Dimension, Filter, FilterOptions, Group, Project, Report, ReportRequest, ServiceStatus, SourceState,
};

pub use conditions::{Condition, Named, Names, Value, name_of};
pub use way_out::{Lacking, STILL_IMPORTED, is_history_importing, nothing_passes};

use crate::{
    data::{AskFilterOptions, AskProjects, Chosen, Content, Data, Dates, KeptReport, Panel, Place, Question},
    navigation::{FocusFilter, KEY_CONTEXT, Page},
    panel_view::DIMMED,
    running,
    status_item::is_importing,
    ui::{
        ActiveColours, Button, Calendar, Chip, DatesPicked, Dismissal, DropDown, Icon, ListItem, ListKind, PickEvent,
        PickList, TextStyles, size as sizes,
    },
};

const PRESETS: [(&str, Dates); 5] = [
    ("Today", Dates::LastDays(1)),
    ("Last 7 days", Dates::LastDays(7)),
    ("Last 30 days", Dates::LastDays(30)),
    ("Last 90 days", Dates::LastDays(90)),
    ("All time", Dates::AllTime),
];
const CHOOSE_DATES: &str = "Choose dates";

pub type ProjectNames = Entity<Panel<AskProjects>>;

pub struct FilterBar {
    data: Data,
    options: Entity<Panel<AskFilterOptions>>,
    /// The branches of the chosen projects and dates by their cost.
    costs: Entity<KeptReport>,
    projects: ProjectNames,
    open: Option<Open>,
    /// Contains whatever has the focus in an open menu.
    scope: FocusHandle,
    dates_focus: FocusHandle,
    add_focus: FocusHandle,
    chip_focus: BTreeMap<Condition, FocusHandle>,
    /// How many sessions are running, on the page that is about them.
    running: Option<Count>,
    _subscriptions: Vec<Subscription>,
}

struct Open {
    menu: Menu,
    _subscription: Subscription,
}

enum Menu {
    Presets(Entity<PickList>),
    Calendar(Entity<Calendar>),
    Add(Entity<PickList>),
    Values(Values),
}

struct Values {
    condition: Condition,
    list: Entity<PickList>,
    /// Those stand first, so that no row moves while values are ticked.
    ticked_at_open: Vec<Value>,
    by_cost: Vec<Option<String>>,
    values: HashMap<SharedString, Value>,
}

impl FilterBar {
    pub fn new(data: Data, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let costs = data.kept_report("branch costs", cx);
        let projects = data.panel(Place::Everywhere, |_| AskProjects, cx);
        let options = data.panel(Place::Everywhere, |_| AskFilterOptions, cx);
        let scope = cx.focus_handle();
        let dates_focus = cx.focus_handle();
        let add_focus = cx.focus_handle();
        let chip_focus: BTreeMap<_, _> = Condition::ALL.map(|condition| (condition, cx.focus_handle())).into();
        let mut subscriptions = vec![
            cx.observe(&projects, |bar, projects, cx| {
                if let Some(names) = value_of(&projects, cx) {
                    bar.data.project_names.update(cx, |all, cx| {
                        all.clone_from(&names);
                        cx.notify();
                    });
                }
                bar.fill(cx);
            }),
            cx.observe(&costs, |bar, _, cx| bar.rank(cx)),
            cx.observe(&options, |bar, _, cx| bar.fill(cx)),
            cx.observe(&data.filter, |bar, _, cx| bar.fill(cx)),
            cx.observe(&data.status, |_, _, cx| cx.notify()),
            cx.observe(&data.running, |bar, _, cx| {
                if bar.running != bar.count_running(cx) {
                    cx.notify();
                }
            }),
            cx.on_focus_out(&scope, window, |bar, _, window, cx| bar.close_if_left(window, cx)),
        ];
        let controls = [&dates_focus, &add_focus].into_iter().chain(chip_focus.values());
        subscriptions.extend(controls.map(|control| cx.on_blur(control, window, Self::close_if_left)));
        Self {
            data,
            options,
            costs,
            projects,
            open: None,
            scope,
            dates_focus,
            add_focus,
            chip_focus,
            running: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn projects(&self) -> &ProjectNames {
        &self.projects
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(Dismissal::ClickOutside, window, cx);
        let first = if self.has_dates(cx) {
            &self.dates_focus
        } else {
            &self.add_focus
        };
        first.focus(window, cx);
    }

    fn page(&self, cx: &App) -> Page {
        self.data.navigation.read(cx).page()
    }

    fn conditions(&self, cx: &App) -> &'static [Condition] {
        Condition::of(self.page(cx))
    }

    /// What runs now has no dates.
    fn has_dates(&self, cx: &App) -> bool {
        self.page(cx) != Page::Live
    }

    pub fn close(&mut self, how: Dismissal, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.take() else {
            return;
        };
        cx.notify();
        if how == Dismissal::Escape {
            let focus = match &open.menu {
                Menu::Values(values) if !self.has_values(values.condition, cx) => &self.add_focus,
                menu => self.control_of(menu),
            };
            focus.focus(window, cx);
        }
    }

    fn control_of(&self, menu: &Menu) -> &FocusHandle {
        match menu {
            Menu::Presets(_) | Menu::Calendar(_) => &self.dates_focus,
            Menu::Add(_) => &self.add_focus,
            Menu::Values(values) => self.chip_focus(values.condition),
        }
    }

    /// A press on its own control takes the focus before the click that closes it, and so must leave it open. So must
    /// another window that comes to the front.
    fn close_if_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        if window.is_window_active()
            && !self.scope.contains_focused(window, cx)
            && !self.control_of(&open.menu).is_focused(window)
        {
            self.close(Dismissal::ClickOutside, window, cx);
        }
    }

    fn arrived(&self, cx: &App) -> Arrived {
        Arrived {
            projects: value_of(&self.projects, cx),
            options: value_of(&self.options, cx),
            sources: source_names(&self.data, cx),
        }
    }

    fn chip_focus(&self, condition: Condition) -> &FocusHandle {
        self.chip_focus.get(&condition).unwrap_or(&self.add_focus)
    }

    fn open_values_menu(&self) -> Option<&Values> {
        match &self.open {
            Some(Open {
                menu: Menu::Values(values),
                ..
            }) => Some(values),
            _ => None,
        }
    }

    fn open_values_menu_mut(&mut self) -> Option<&mut Values> {
        match &mut self.open {
            Some(Open {
                menu: Menu::Values(values),
                ..
            }) => Some(values),
            _ => None,
        }
    }

    fn has_values(&self, condition: Condition, cx: &App) -> bool {
        !condition.chosen(self.data.filter.read(cx).chosen()).is_empty()
    }

    fn show(&mut self, menu: Menu, subscription: Subscription, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match &menu {
            Menu::Presets(list) | Menu::Add(list) => list.focus_handle(cx),
            Menu::Values(values) => values.list.focus_handle(cx),
            Menu::Calendar(calendar) => calendar.focus_handle(cx),
        };
        self.open = Some(Open {
            menu,
            _subscription: subscription,
        });
        focus.focus(window, cx);
        cx.notify();
    }

    fn open_dates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dates = self.data.filter.read(cx).chosen().dates;
        let mut items: Vec<ListItem> = PRESETS
            .iter()
            .map(|(label, preset)| ListItem {
                is_ticked: *preset == dates,
                ..ListItem::new(*label, *label)
            })
            .collect();
        items.push(ListItem {
            is_ticked: matches!(dates, Dates::Between { .. }),
            is_set_apart: true,
            is_action: true,
            ..ListItem::new(CHOOSE_DATES, CHOOSE_DATES)
        });
        let current = items.iter().find(|item| item.is_ticked).map(|item| item.id.clone());
        let list = cx.new(|cx| {
            let mut list = PickList::new("Dates", ListKind::Menu, cx);
            list.set_items(items, cx);
            if let Some(current) = current {
                list.move_to(&current, cx);
            }
            list
        });
        let subscription = cx.subscribe_in(&list, window, |bar, _, event, window, cx| {
            let PickEvent::Picked(id) = event else {
                return;
            };
            match PRESETS.iter().find(|(label, _)| *label == id.as_ref()) {
                Some((_, dates)) => bar.set_dates(*dates, window, cx),
                None => bar.open_calendar(window, cx),
            }
        });
        self.show(Menu::Presets(list), subscription, window, cx);
    }

    fn set_dates(&mut self, dates: Dates, window: &mut Window, cx: &mut Context<Self>) {
        self.data.filter.update(cx, |filter, cx| {
            filter.change(|chosen| chosen.dates = dates, cx);
        });
        self.close(Dismissal::Escape, window, cx);
    }

    fn open_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = self.data.filter.read(cx);
        let Some(today) = filter.today() else {
            return;
        };
        let range = filter.filter().map(|filter| filter.dates);
        let current = range.and_then(|range| range.first.zip(range.last));
        let calendar = cx.new(|cx| Calendar::new(today, current, cx));
        let subscription = cx.subscribe_in(&calendar, window, |bar, _, picked: &DatesPicked, window, cx| {
            let DatesPicked { first, last } = *picked;
            bar.set_dates(Dates::Between { first, last }, window, cx);
        });
        self.show(Menu::Calendar(calendar), subscription, window, cx);
    }

    fn offered(&self, cx: &App) -> Vec<Condition> {
        let has_sources = source_names(&self.data, cx).len() > 1 || self.has_values(Condition::Source, cx);
        let offered = [
            Condition::Project,
            Condition::Model,
            Condition::Branch,
            Condition::Worktree,
            Condition::Source,
        ];
        let used = self.conditions(cx);
        let is_offered =
            |condition: &Condition| used.contains(condition) && (*condition != Condition::Source || has_sources);
        offered.into_iter().filter(is_offered).collect()
    }

    fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let offered = self.offered(cx);
        let items = offered.iter().map(|condition| ListItem {
            is_action: true,
            ..ListItem::new(condition.label(), condition.label())
        });
        let items: Vec<_> = items.collect();
        let list = cx.new(|cx| {
            let mut list = PickList::new("Add filter", ListKind::Menu, cx);
            list.set_items(items, cx);
            list
        });
        let subscription = cx.subscribe_in(&list, window, |bar, _, event, window, cx| {
            let PickEvent::Picked(id) = event else {
                return;
            };
            let condition = Condition::ALL
                .into_iter()
                .find(|condition| condition.label() == id.as_ref());
            if let Some(condition) = condition {
                bar.open_values(condition, window, cx);
            }
        });
        self.show(Menu::Add(list), subscription, window, cx);
    }

    fn open_values(&mut self, condition: Condition, window: &mut Window, cx: &mut Context<Self>) {
        match condition {
            Condition::Project => self.projects.update(cx, Panel::ask_again),
            Condition::Model | Condition::Branch | Condition::Worktree => self.options.update(cx, Panel::ask_again),
            Condition::Source | Condition::Weekday | Condition::Hour | Condition::SubagentType => {}
        }
        let list = cx
            .new(|cx| PickList::new(condition.label(), ListKind::Choices, cx).searchable(condition.find(), window, cx));
        let subscription = cx.subscribe(&list, |bar, _, event, cx| {
            if let PickEvent::Picked(id) = event {
                bar.toggle(id, cx);
            }
        });
        let mut by_cost = Vec::new();
        if condition == Condition::Branch
            && let Some(question) = self.cost_question(cx)
        {
            match self.costs.read(cx).answer_to(&question, cx) {
                Some(report) => by_cost = dearest_branches(&report),
                None => self.costs.update(cx, |costs, cx| costs.ask(question, cx)),
            }
        }
        let values = Values {
            condition,
            list,
            ticked_at_open: condition.chosen(self.data.filter.read(cx).chosen()),
            by_cost,
            values: HashMap::new(),
        };
        self.show(Menu::Values(values), subscription, window, cx);
        self.fill(cx);
    }

    fn cost_question(&self, cx: &App) -> Option<ReportRequest> {
        let filter = self.data.filter.read(cx).filter()?.clone();
        Some(ReportRequest {
            filter: Filter {
                branches: Vec::new(),
                ..filter
            },
            by: Dimension::Branch,
        })
    }

    /// Takes the order of the branches from the report, unless someone is among the rows already.
    fn rank(&mut self, cx: &mut Context<Self>) {
        let Some(question) = self.cost_question(cx) else {
            return;
        };
        let Some(report) = self.costs.read(cx).latest_to(&question) else {
            return;
        };
        let Some(values) = self.open_values_menu_mut() else {
            return;
        };
        if values.condition == Condition::Branch && values.list.read(cx).is_untouched() {
            values.by_cost = dearest_branches(&report);
            let list = values.list.clone();
            self.fill(cx);
            list.update(cx, PickList::move_to_top);
        }
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(values) = self.open_values_menu() else {
            return;
        };
        let Some(value) = values.values.get(id).cloned() else {
            return;
        };
        self.data.filter.update(cx, |filter, cx| {
            filter.change(|chosen| toggle_in(chosen, value), cx);
        });
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(menu) = self.open_values_menu() else {
            return;
        };
        let condition = menu.condition;
        let arrived = self.arrived(cx);
        let known = condition.known(&arrived.names());
        let chosen = condition.chosen(self.data.filter.read(cx).chosen());

        let known_places: HashMap<String, usize> = known.iter().map(|named| named.value.id()).zip(0..).collect();
        let named = |value: &Value| match known_places.get(&value.id()) {
            Some(place) => known.get(*place).cloned().unwrap_or_else(|| name_of(value, &[])),
            None => name_of(value, &[]),
        };
        let mut first: Vec<Named> = menu.ticked_at_open.iter().map(&named).collect();
        first.sort_by_cached_key(|named| (named.value.order(), named.label.to_lowercase()));
        let ranked = menu.by_cost.iter().map(|branch| named(&Value::Branch(branch.clone())));
        let others = chosen.iter().map(&named);
        let mut values = HashMap::new();
        let mut items = Vec::new();
        for named in first
            .into_iter()
            .chain(ranked)
            .chain(known.iter().cloned())
            .chain(others)
        {
            let id = SharedString::from(named.value.id());
            // Unknown values are chosen by clicking their row, not from a menu.
            let is_unknown = matches!(
                named.value,
                Value::Project(None) | Value::Model(None) | Value::Branch(None) | Value::Worktree(None)
            );
            let is_ticked = chosen.contains(&named.value);
            if is_unknown && !is_ticked && !menu.ticked_at_open.contains(&named.value) {
                continue;
            }
            if values.insert(id.clone(), named.value.clone()).is_some() {
                continue;
            }
            items.push(ListItem {
                is_ticked,
                is_code: named.value.is_code(),
                detail: named.detail.map(SharedString::from),
                ..ListItem::new(id, named.label)
            });
        }
        let missing = match condition {
            Condition::Project => missing_names(&self.projects, cx),
            Condition::Model | Condition::Branch | Condition::Worktree => missing_names(&self.options, cx),
            Condition::Source | Condition::Weekday | Condition::Hour | Condition::SubagentType => None,
        };
        let list = menu.list.clone();
        if let Some(menu) = self.open_values_menu_mut() {
            menu.values = values;
        }
        list.update(cx, |list, cx| {
            list.set_empty(missing.clone().unwrap_or_else(|| "Nothing found".into()), cx);
            list.set_note(missing, cx);
            list.set_items(items, cx);
        });
    }

    fn remove(&mut self, condition: Condition, window: &mut Window, cx: &mut Context<Self>) {
        self.close(Dismissal::ClickOutside, window, cx);
        let next = self
            .conditions(cx)
            .iter()
            .copied()
            .filter(|other| *other > condition)
            .find(|other| self.has_values(*other, cx));
        let focus = next.map_or(&self.add_focus, |next| self.chip_focus(next));
        focus.focus(window, cx);
        self.data.filter.update(cx, |filter, cx| {
            filter.change(|chosen| condition.clear(chosen), cx);
        });
    }

    /// Leaves the dates as they are, and whatever the page doesn't show.
    fn clear_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close(Dismissal::ClickOutside, window, cx);
        self.add_focus.focus(window, cx);
        let shown = self.conditions(cx);
        self.data.filter.update(cx, |filter, cx| {
            let clear = |chosen: &mut Chosen| shown.iter().for_each(|condition| condition.clear(chosen));
            filter.change(clear, cx);
        });
    }

    fn closing(&self, cx: &mut Context<Self>) -> impl Fn(Dismissal, &mut Window, &mut App) + 'static {
        let bar = cx.entity();
        move |how, window, cx| bar.update(cx, |bar, cx| bar.close(how, window, cx))
    }

    fn dates_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let dates = self.data.filter.read(cx).chosen().dates;
        let label = dates_words(dates);
        let mut spoken = format!("Dates: {label}");
        if let Some(range) = self.range_left_unsaid(cx) {
            spoken = format!("{spoken}, {range}");
        }
        let is_open = matches!(
            self.open,
            Some(Open {
                menu: Menu::Presets(_) | Menu::Calendar(_),
                ..
            })
        );
        let bar = cx.entity();
        let button = Button::new("dates", label.clone(), move |_, window, cx| {
            bar.update(cx, |bar, cx| match &bar.open {
                Some(Open {
                    menu: Menu::Presets(_) | Menu::Calendar(_),
                    ..
                }) => bar.close(Dismissal::Escape, window, cx),
                _ => bar.open_dates(window, cx),
            });
        })
        .prominent()
        .icon(Icon::Calendar)
        .trailing_icon(Icon::ChevronDown)
        .track_focus(&self.dates_focus)
        .read_as(spoken)
        .expanded(is_open);
        let button = if is_open {
            button
        } else {
            button.shortcut_of(FocusFilter).shortcut_context(KEY_CONTEXT)
        };
        let drop_down = DropDown::new("dates-menu", button, self.closing(cx));
        match &self.open {
            Some(Open {
                menu: Menu::Presets(list),
                ..
            }) => drop_down.open(&self.scope, px(156.), list.clone()),
            Some(Open {
                menu: Menu::Calendar(calendar),
                ..
            }) => {
                let content = div().flex().justify_center().py(px(4.)).child(calendar.clone());
                drop_down.open(&self.scope, px(264.), content)
            }
            _ => drop_down,
        }
    }

    fn chip(&self, condition: Condition, names: &Names, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.open_values_menu().filter(|values| values.condition == condition);
        let menu = menu.map(|values| values.list.clone());
        let chosen = condition.chosen(self.data.filter.read(cx).chosen());
        if chosen.is_empty() && menu.is_none() {
            return None;
        }
        let mut details = None;
        let named = condition.named(self.data.filter.read(cx).chosen(), names);
        let labels: Vec<String> = named.iter().map(|named| named.label.clone()).collect();
        let values = if labels.is_empty() {
            "choose".to_owned()
        } else {
            let full: Vec<&str> = named
                .iter()
                .take(10)
                .map(|named| named.detail.as_deref().unwrap_or(&named.label))
                .collect();
            let more = named.len().saturating_sub(full.len());
            let more = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            details = Some(format!("{}: {}{more}", condition.label(), full.join(", ")));
            values_in_words(&labels)
        };
        let bar = cx.entity();
        let open = move |_: &_, window: &mut Window, cx: &mut App| {
            bar.update(cx, |bar, cx| {
                if bar
                    .open_values_menu()
                    .is_some_and(|values| values.condition == condition)
                {
                    bar.close(Dismissal::Escape, window, cx);
                } else {
                    bar.open_values(condition, window, cx);
                }
            });
        };
        let bar = cx.entity();
        let remove = move |_: &_, window: &mut Window, cx: &mut App| {
            bar.update(cx, |bar, cx| bar.remove(condition, window, cx));
        };
        let focus = self.chip_focus(condition);
        let read_as = format!("{}: {values}, {} chosen", condition.label(), chosen.len());
        let chip = Chip::new(condition.label(), condition.label(), values, focus, open, remove)
            .read_as(read_as)
            .expanded(menu.is_some())
            .code(matches!(condition, Condition::Model | Condition::Branch));
        let chip = match details {
            Some(details) => chip.details(details),
            None => chip,
        };
        let drop_down = DropDown::new(("condition", condition as usize), chip, self.closing(cx));
        let drop_down = if chosen.is_empty() {
            drop_down.control_goes_with_it()
        } else {
            drop_down
        };
        let drop_down = match menu {
            Some(list) => drop_down.open(&self.scope, px(240.), list),
            None => drop_down,
        };
        Some(drop_down.into_any_element())
    }

    fn add_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_open = matches!(self.open, Some(Open { menu: Menu::Add(_), .. }));
        let bar = cx.entity();
        let button = Button::new("add-filter", "Add filter", move |_, window, cx| {
            bar.update(cx, |bar, cx| match &bar.open {
                Some(Open { menu: Menu::Add(_), .. }) => bar.close(Dismissal::Escape, window, cx),
                _ => bar.open_add(window, cx),
            });
        })
        .quiet()
        .faint()
        .icon(Icon::Plus)
        .track_focus(&self.add_focus)
        .expanded(is_open);
        let drop_down = DropDown::new("add-menu", button, self.closing(cx));
        match &self.open {
            Some(Open {
                menu: Menu::Add(list), ..
            }) => drop_down.open(&self.scope, px(170.), list.clone()),
            _ => drop_down,
        }
    }

    fn clear_all_button(&self, cx: &mut Context<Self>) -> Option<Button> {
        self.has_conditions(cx).then(|| {
            let clear = cx.listener(|bar, _, window, cx| bar.clear_all(window, cx));
            Button::new("clear-all", "Clear all", clear).quiet().faint()
        })
    }

    fn has_conditions(&self, cx: &App) -> bool {
        let mut shown = self.conditions(cx).iter();
        shown.any(|condition| self.has_values(*condition, cx))
    }

    fn count_running(&self, cx: &App) -> Option<Count> {
        if self.page(cx) != Page::Live {
            return None;
        }
        let running = self.data.running.read(cx);
        Some(Count {
            words: running::count(self.data.filter.read(cx).chosen(), running.picture()?),
            is_dimmed: running.is_dimmed(),
        })
    }

    fn importing_words(&self, cx: &App) -> Option<String> {
        match self.data.status.read(cx).content(cx) {
            Content::Value { value, .. } => import_words(value),
            Content::Nothing { .. } | Content::Failed(_) => None,
        }
    }

    /// The range of the dates, if neither the summary nor the dates button shows it.
    fn range_left_unsaid(&self, cx: &App) -> Option<String> {
        let filter = self.data.filter.read(cx);
        let is_in_button = matches!(filter.chosen().dates, Dates::Between { .. });
        let is_displaced = self.has_conditions(cx) || self.importing_words(cx).is_some();
        let range = range_words(filter.filter()?.dates);
        (!is_in_button && is_displaced).then_some(range)
    }

    /// How many sessions are running, or on other pages what is being imported, or else the range of the dates, unless
    /// something else stands in its place.
    fn summary(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let colours = cx.colours();
        let is_about_now = !self.has_dates(cx);
        let importing = self.importing_words(cx).filter(|_| !is_about_now);
        let is_importing = importing.is_some();
        let is_dimmed = is_about_now && self.running.as_ref().is_some_and(|running| running.is_dimmed);
        let text = match importing {
            Some(words) => words,
            None if is_about_now => self.running.as_ref()?.words.clone(),
            None if self.has_conditions(cx) => return None,
            None if matches!(self.data.filter.read(cx).chosen().dates, Dates::Between { .. }) => return None,
            None => range_words(self.data.filter.read(cx).filter()?.dates),
        };
        let icon = is_importing.then(|| Icon::Import.with_size(px(14.)).flex_none());
        Some(
            div()
                .id("filter-summary")
                .test_support()
                .role(Role::Label)
                .aria_label(text.clone())
                .flex()
                .items_center()
                .gap(px(6.))
                .ml_auto()
                .min_w_0()
                .h(sizes::CONTROL_HEIGHT)
                .text_color(colours.quiet_text)
                .when(!is_importing, TextStyles::label)
                .when(is_dimmed, |summary| summary.opacity(DIMMED))
                .children(icon)
                .child(div().truncate().child(text)),
        )
    }
}

impl Render for FilterBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let arrived = self.arrived(cx);
        let names = arrived.names();
        let chips: Vec<_> = self
            .conditions(cx)
            .iter()
            .filter_map(|condition| self.chip(*condition, &names, cx))
            .collect();
        self.running = self.count_running(cx);
        let clear_all = self.clear_all_button(cx);
        let summary = self.summary(cx);
        let clear_all = clear_all.map(|button| div().when(summary.is_none(), |end| end.ml_auto()).child(button));
        div()
            .id("filter-bar")
            .test_support()
            .role(Role::Toolbar)
            .aria_label("Filters")
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .min_h(sizes::TOP_BAR_HEIGHT)
            .py(px(7.))
            .px(sizes::PAGE_PADDING)
            .border_b_1()
            .border_color(cx.colours().hairline)
            .children(self.has_dates(cx).then(|| self.dates_button(cx)))
            .children(chips)
            .child(self.add_button(cx))
            .children(summary)
            .children(clear_all)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Count {
    words: String,
    /// It is from before the service was out of reach.
    is_dimmed: bool,
}

struct Arrived {
    projects: Option<Rc<Vec<Project>>>,
    options: Option<Rc<FilterOptions>>,
    sources: Vec<String>,
}

impl Arrived {
    fn names(&self) -> Names<'_> {
        Names {
            projects: self.projects.as_deref().map_or(&[], Vec::as_slice),
            options: self.options.as_deref(),
            sources: &self.sources,
        }
    }
}

fn value_of<Q: Question>(panel: &Entity<Panel<Q>>, cx: &App) -> Option<Rc<Q::Answer>> {
    match panel.read(cx).content(cx) {
        Content::Value { value, .. } => Some(value.clone()),
        Content::Nothing { .. } | Content::Failed(_) => None,
    }
}

/// Why the names of a panel aren't all there, if they aren't.
fn missing_names<Q: Question>(panel: &Entity<Panel<Q>>, cx: &App) -> Option<SharedString> {
    match panel.read(cx).content(cx) {
        Content::Nothing { .. } => Some("Loading".into()),
        Content::Failed(trouble) => Some(format!("{}. {}", trouble.what, trouble.next_step).into()),
        Content::Value { .. } => None,
    }
}

fn source_names(data: &Data, cx: &App) -> Vec<String> {
    match data.status.read(cx).content(cx) {
        Content::Value { value, .. } => value.sources.iter().map(|source| source.name.clone()).collect(),
        Content::Nothing { .. } | Content::Failed(_) => Vec::new(),
    }
}

fn dearest_branches(report: &Report) -> Vec<Option<String>> {
    let Report::Usage(report) = report else {
        return Vec::new();
    };
    // The same name can be in several projects.
    let mut costs: BTreeMap<&Option<String>, u64> = BTreeMap::new();
    for row in &report.rows {
        if let Group::Branch { branch, .. } = &row.group {
            let cost = row.totals.usage.cost.nanodollars.unwrap_or(0);
            let sum = costs.entry(branch).or_default();
            *sum = sum.saturating_add(cost);
        }
    }
    let mut branches: Vec<_> = costs.into_iter().collect();
    branches.sort_by_key(|(_, cost)| std::cmp::Reverse(*cost));
    branches.into_iter().map(|(branch, _)| branch.clone()).collect()
}

fn toggle_in(chosen: &mut Chosen, value: Value) {
    fn flip<T: PartialEq>(values: &mut Vec<T>, value: T) {
        match values.iter().position(|other| *other == value) {
            Some(place) => {
                values.remove(place);
            }
            None => values.push(value),
        }
    }
    match value {
        Value::Project(value) => flip(&mut chosen.projects, value),
        Value::Model(value) => flip(&mut chosen.models, value),
        Value::Branch(value) => flip(&mut chosen.branches, value),
        Value::Worktree(value) => flip(&mut chosen.worktrees, value),
        Value::Source(value) => flip(&mut chosen.sources, value),
        Value::Weekday(value) => flip(&mut chosen.weekdays, value),
        Value::Hour(value) => flip(&mut chosen.hours, value),
        Value::Thread(value) => flip(&mut chosen.threads, value),
    }
}

pub fn values_in_words(labels: &[String]) -> String {
    match labels {
        [] => String::new(),
        [only] => only.clone(),
        [first, more @ ..] => format!("{first} and {} more", more.len()),
    }
}

pub fn dates_words(dates: Dates) -> SharedString {
    let preset = PRESETS.iter().find(|(_, preset)| *preset == dates);
    match (preset, dates) {
        (Some((label, _)), _) => (*label).into(),
        (None, Dates::LastDays(days)) => format!("Last {days} days").into(),
        (None, Dates::Between { first, last }) => range_words(DateRange {
            first: Some(first),
            last: Some(last),
        })
        .into(),
        (None, Dates::AllTime) => "All time".into(),
    }
}

fn day_words(date: Date) -> String {
    date.strftime("%-d %b %Y").to_string()
}

pub fn range_words(dates: DateRange) -> String {
    match (dates.first, dates.last) {
        (Some(first), Some(last)) if first == last => day_words(first),
        (Some(first), Some(last)) if first.year() == last.year() => {
            format!("{} to {}", first.strftime("%-d %b"), day_words(last))
        }
        (Some(first), Some(last)) => format!("{} to {}", day_words(first), day_words(last)),
        (None, Some(last)) => format!("Up to {}", day_words(last)),
        (Some(first), None) => format!("From {}", day_words(first)),
        (None, None) => "All time".to_owned(),
    }
}

fn import_words(status: &ServiceStatus) -> Option<String> {
    let mut importing = status
        .sources
        .iter()
        .filter(|source| source.state != Some(SourceState::Offline) && is_importing(source))
        .peekable();
    importing.peek()?;
    let (files, bytes) = importing
        .filter_map(|source| source.remaining)
        .fold((0, 0), |(files, bytes), left| (files + left.files, bytes + left.bytes));
    let left = match files {
        0 => String::new(),
        files => format!(" {} ({}) to go, so", counted(files, "file"), size(bytes)),
    };
    let stop = if files == 0 { ", so" } else { "." };
    Some(format!("Importing{stop}{left} these numbers aren’t complete."))
}
