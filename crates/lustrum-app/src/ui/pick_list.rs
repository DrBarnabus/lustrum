use std::{
    collections::HashSet,
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Pixels, Render, Role, ScrollHandle, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, StyledText, Subscription, TestSupportExt, TextLayout, Toggled,
    UniformListScrollHandle, Window, actions,
    component::{
        input::{Input, InputEvent, InputState},
        live_region::LiveRegion,
    },
    div,
    prelude::FluentBuilder,
    px, uniform_list,
};

use super::{ActiveColours, HoverText, Icon, TextStyles};

actions!(
    lustrum,
    [
        PickPrevious,
        PickNext,
        PickPageUp,
        PickPageDown,
        PickFirst,
        PickLast,
        PickCurrent
    ]
);

const KEY_CONTEXT: &str = "PickList";
const MENU_CONTEXT: &str = "PickList PickMenu";
const ROW_HEIGHT: f32 = 30.;
const MOST_ROWS: usize = 10;
const PAGE: isize = MOST_ROWS as isize - 1;
/// For how long `Enter` picks nothing once another row has taken the place of the one under the cursor.
const ENTER_HELD_FOR: Duration = Duration::from_millis(300);

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", PickPrevious, Some(KEY_CONTEXT)),
        KeyBinding::new("down", PickNext, Some(KEY_CONTEXT)),
        KeyBinding::new("pageup", PickPageUp, Some(KEY_CONTEXT)),
        KeyBinding::new("pagedown", PickPageDown, Some(KEY_CONTEXT)),
        KeyBinding::new("home", PickFirst, Some("PickMenu")),
        KeyBinding::new("end", PickLast, Some("PickMenu")),
        KeyBinding::new("enter", PickCurrent, Some("PickMenu")),
        KeyBinding::new("space", PickCurrent, Some("PickMenu")),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Choices,
    Menu,
    Options,
}

#[derive(Debug, Clone, Default)]
pub struct ListItem {
    pub id: SharedString,
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub trailing: Option<SharedString>,
    pub icon: Option<Icon>,
    pub is_ticked: bool,
    pub is_code: bool,
    pub heading: Option<SharedString>,
    pub is_set_apart: bool,
    /// A row of a menu that does something or leads on, rather than one of several to choose between.
    pub is_action: bool,
    pub description: Option<SharedString>,
}

impl ListItem {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            ..Self::default()
        }
    }

    fn name(&self) -> SharedString {
        let parts = [
            Some(&self.label),
            self.detail.as_ref(),
            self.trailing.as_ref(),
            self.description.as_ref(),
        ];
        let parts: Vec<&str> = parts.into_iter().flatten().map(|part| &**part).collect();
        parts.join(", ").into()
    }

    fn contains(&self, query: &str) -> bool {
        let has = |text: &SharedString| !found_in(text, query).is_empty();
        query.is_empty() || has(&self.label) || self.detail.as_ref().is_some_and(has)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickEvent {
    Picked(SharedString),
    Typed(SharedString),
}

/// A list in which the arrows move and `Enter` picks, with an optional search field that keeps the focus. Only what can
/// be seen is drawn, unless rows have headings or lines.
pub struct PickList {
    name: SharedString,
    kind: ListKind,
    search: Option<Entity<InputState>>,
    focus: FocusHandle,
    items: Rc<Vec<ListItem>>,
    found: Rc<Vec<usize>>,
    cursor: usize,
    filters: bool,
    empty: SharedString,
    note: Option<SharedString>,
    query: SharedString,
    is_touched: bool,
    /// What was typed is to be answered by the next items, which are searched for elsewhere.
    is_awaiting_typed: bool,
    enter_held_until: Option<Instant>,
    is_revealing: bool,
    /// How many rows the uniform list had when it was last laid out.
    laid_out: usize,
    scroll: UniformListScrollHandle,
    column_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PickEvent> for PickList {}

impl Focusable for PickList {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.search {
            Some(search) => search.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl PickList {
    pub fn new(name: impl Into<SharedString>, kind: ListKind, cx: &mut Context<Self>) -> Self {
        Self {
            name: name.into(),
            kind,
            search: None,
            focus: cx.focus_handle().tab_stop(true),
            items: Rc::default(),
            found: Rc::default(),
            cursor: 0,
            filters: true,
            empty: "Nothing found".into(),
            note: None,
            query: SharedString::default(),
            is_touched: false,
            is_awaiting_typed: false,
            enter_held_until: None,
            is_revealing: false,
            laid_out: 0,
            scroll: UniformListScrollHandle::new(),
            column_scroll: ScrollHandle::new(),
            _subscriptions: Vec::new(),
        }
    }

    pub fn searchable(mut self, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe(&search, |list, search, event, cx| match event {
            InputEvent::Change => {
                let query = search.read(cx).value();
                list.type_query(query, cx);
            }
            InputEvent::PressEnter { .. } => list.enter(cx),
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
        });
        self.search = Some(search);
        self._subscriptions.push(subscription);
        self
    }

    #[expect(dead_code)]
    pub fn filtered_elsewhere(mut self) -> Self {
        self.filters = false;
        self
    }

    #[expect(dead_code)]
    pub fn query(&self) -> &SharedString {
        &self.query
    }

    /// Whether nobody has moved, typed or picked.
    pub fn is_untouched(&self) -> bool {
        !self.is_touched
    }

    /// The cursor stays on its row, if that is still there.
    pub fn set_items(&mut self, items: Vec<ListItem>, cx: &mut Context<Self>) {
        let was_at = self.cursor;
        let current = self.item(self.cursor).map(|item| item.id.clone());
        self.items = Rc::new(items);
        self.filter();
        let found = current.as_ref().and_then(|id| self.place_of(id));
        if std::mem::take(&mut self.is_awaiting_typed) {
            self.cursor = 0;
        } else if let Some(found) = found {
            self.cursor = found;
        } else if !self.filters && current.is_some() {
            self.cursor = 0;
            self.enter_held_until = Some(cx.background_executor().now() + ENTER_HELD_FOR);
        } else {
            self.cursor = self.cursor.min(self.found.len().saturating_sub(1));
        }
        if self.cursor != was_at {
            self.reveal();
        }
        cx.notify();
    }

    /// Said below the rows, if there are any.
    pub fn set_note(&mut self, note: Option<SharedString>, cx: &mut Context<Self>) {
        self.note = note;
        cx.notify();
    }

    pub fn move_to_top(&mut self, cx: &mut Context<Self>) {
        self.cursor = 0;
        self.reveal();
        cx.notify();
    }

    pub fn set_empty(&mut self, empty: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.empty = empty.into();
        cx.notify();
    }

    pub fn move_to(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(place) = self.place_of(id) {
            self.cursor = place;
            self.reveal();
            cx.notify();
        }
    }

    fn item(&self, place: usize) -> Option<&ListItem> {
        self.items.get(*self.found.get(place)?)
    }

    fn place_of(&self, id: &str) -> Option<usize> {
        (0..self.found.len()).find(|place| self.item(*place).is_some_and(|item| item.id == id))
    }

    fn type_query(&mut self, query: SharedString, cx: &mut Context<Self>) {
        if query == self.query {
            return;
        }
        self.query = query.clone();
        self.is_touched = true;
        self.is_awaiting_typed = !self.filters;
        self.enter_held_until = None;
        self.filter();
        self.cursor = 0;
        self.reveal();
        cx.emit(PickEvent::Typed(query));
        cx.notify();
    }

    fn filter(&mut self) {
        let query = if self.filters { self.query.trim() } else { "" };
        let found = self.items.iter().enumerate().filter(|(_, item)| item.contains(query));
        self.found = Rc::new(found.map(|(place, _)| place).collect());
    }

    fn has_parts(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.heading.is_some() || item.is_set_apart)
    }

    fn reveal(&mut self) {
        self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Nearest);
        // A column scrolls by its children, which are only known as it is drawn.
        self.is_revealing = true;
    }

    fn move_by(&mut self, steps: isize, cx: &mut Context<Self>) {
        let last = self.found.len().saturating_sub(1);
        let cursor = self.cursor.saturating_add_signed(steps).min(last);
        self.cursor = match steps {
            1 if self.cursor == last => 0,
            -1 if self.cursor == 0 => last,
            _ => cursor,
        };
        self.is_touched = true;
        self.enter_held_until = None;
        self.reveal();
        cx.notify();
    }

    fn enter(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if self.enter_held_until.is_none_or(|until| now >= until) {
            self.pick(self.cursor, cx);
        }
    }

    fn pick(&mut self, place: usize, cx: &mut Context<Self>) {
        let Some(item) = self.item(place) else {
            return;
        };
        cx.emit(PickEvent::Picked(item.id.clone()));
        self.cursor = place;
        self.is_touched = true;
        cx.notify();
    }

    fn row(&self, place: usize, has_focus: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let colours = cx.colours();
        let item = self.item(place)?;
        let is_cursor = place == self.cursor;
        let role = match self.kind {
            ListKind::Choices => Role::CheckBox,
            ListKind::Menu if item.is_action => Role::MenuItem,
            ListKind::Menu => Role::MenuItemRadio,
            ListKind::Options => Role::ListBoxOption,
        };
        let height = if self.kind == ListKind::Options {
            34.
        } else {
            ROW_HEIGHT
        };
        let (label, cut) = self.label_of(item);
        let row = div()
            .id(item.id.clone())
            .test_support()
            .role(role)
            .aria_label(item.name())
            .aria_selected(is_cursor)
            .when(self.kind != ListKind::Options && !item.is_action, |row| {
                row.aria_toggled(Toggled::from(item.is_ticked))
            })
            .aria_position_in_set(place + 1)
            .aria_size_of_set(self.found.len())
            .when(is_cursor && has_focus, |row| {
                row.aria_active_descendant().bg(colours.accent_tint)
            })
            .when(!is_cursor, |row| row.hover(|style| style.bg(colours.hover)))
            .on_click(cx.listener(move |list, _, _, cx| list.pick(place, cx)))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .w_full()
            .h(px(height))
            .px(px(8.))
            .rounded(px(5.))
            .when(self.kind == ListKind::Choices, |row| {
                row.child(tick_box(item.is_ticked, cx))
            })
            .when_some(item.icon, |row, icon| {
                row.child(icon.with_size(px(14.)).flex_none().text_color(colours.quiet_text))
            })
            .child(label)
            .hover_text_if_cut(cut)
            .when_some(item.trailing.clone(), |row, trailing| {
                row.child(div().flex_none().label().text_color(colours.quiet_text).child(trailing))
            })
            .when(self.kind == ListKind::Menu && item.is_ticked, |row| {
                row.child(Icon::Check.with_size(px(14.)).flex_none())
            });
        Some(row.into_any_element())
    }

    /// The label and what stands after it, each with its layout, which tells whether it was cut short.
    fn label_of(&self, item: &ListItem) -> (impl IntoElement + use<>, Vec<(TextLayout, SharedString)>) {
        let marked = (self.kind == ListKind::Options).then(|| found_in(&item.label, self.query.trim()));
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        let marked = marked.into_iter().flatten().map(|range| (range, bold));
        let label = StyledText::new(item.label.clone()).with_highlights(marked);
        let detail = item
            .detail
            .clone()
            .map(|detail| (StyledText::new(detail.clone()), detail));
        let mut layouts = vec![(label.layout().clone(), item.label.clone())];
        layouts.extend(
            detail
                .as_ref()
                .map(|(text, full)| (text.layout().clone(), full.clone())),
        );
        let label = div()
            .truncate()
            .when(item.is_code, TextStyles::distinct_letters)
            .child(label);
        let detail = detail.map(|(text, _)| div().truncate().label().opacity(0.7).child(text));
        let both = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(label)
            .children(detail);
        (both, layouts)
    }

    fn rows(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let has_focus = self.focus_handle(cx).is_focused(window);
        range.filter_map(|place| self.row(place, has_focus, cx)).collect()
    }

    /// What a screen reader is told while the focus stays in the search field.
    fn announced(&self) -> SharedString {
        let Some(item) = self.item(self.cursor) else {
            return self.empty.clone();
        };
        let tick = match self.kind {
            ListKind::Choices if item.is_ticked => ", ticked",
            ListKind::Choices => ", not ticked",
            ListKind::Menu | ListKind::Options => "",
        };
        format!("{}{tick}, {} of {}", item.name(), self.cursor + 1, self.found.len()).into()
    }

    /// GPUI rounds a row to whole pixels of the screen, so that only its own measure tells how tall one is.
    fn row_height(&self, window: &mut Window, cx: &mut Context<Self>) -> Pixels {
        let contents = self.scroll.0.borrow().last_item_size.map(|size| size.contents.height);
        match contents {
            Some(height) if self.laid_out > 0 => height / self.laid_out as f32,
            _ => {
                cx.on_next_frame(window, |_, _, cx| cx.notify());
                px(ROW_HEIGHT)
            }
        }
    }

    fn column(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colours = cx.colours();
        let has_focus = self.focus_handle(cx).is_focused(window);
        let mut children = Vec::new();
        let mut cursor_child = 0;
        let mut headings = HashSet::new();
        for place in 0..self.found.len() {
            let Some(item) = self.item(place) else {
                continue;
            };
            if item.is_set_apart {
                children.push(
                    div()
                        .flex_none()
                        .h(px(1.))
                        .my(px(5.))
                        .bg(colours.hairline)
                        .into_any_element(),
                );
            } else if let Some(heading) = item.heading.clone().filter(|heading| headings.insert(heading.clone())) {
                let heading = div()
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .label()
                    .text_color(colours.quiet_text)
                    .child(heading);
                children.push(heading.into_any_element());
            }
            // The first row brings what is above it into view.
            if place == self.cursor && place > 0 {
                cursor_child = children.len();
            }
            children.extend(self.row(place, has_focus, cx));
        }
        if std::mem::take(&mut self.is_revealing) {
            self.column_scroll.scroll_to_item(cursor_child);
        }
        div()
            .id("rows")
            .flex()
            .flex_col()
            .max_h(window.viewport_size().height - px(220.))
            .overflow_y_scroll()
            .track_scroll(&self.column_scroll)
            .children(children)
            .into_any_element()
    }
}

impl Render for PickList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colours = cx.colours();
        let ticked = self.items.iter().filter(|item| item.is_ticked).count();
        let name = match self.kind {
            ListKind::Choices => format!("{}, {ticked} chosen", self.name).into(),
            ListKind::Menu | ListKind::Options => self.name.clone(),
        };
        let search = self.search.as_ref().map(|search| {
            let prefix = Icon::Search.with_size(px(14.)).text_color(colours.quiet_text);
            let label = search.read(cx).presentation().placeholder().clone();
            let field = Input::new(search)
                .appearance(false)
                .aria_label(label)
                .prefix(prefix)
                .body();
            div()
                .flex_none()
                .pb(px(4.))
                .mb(px(4.))
                .border_b_1()
                .border_color(colours.hairline)
                .child(field)
        });
        let announced = self.search.is_some().then(|| {
            let text = self.announced();
            LiveRegion::new("announced", text).absolute().size_0().overflow_hidden()
        });
        let note = self.note.clone().filter(|_| !self.found.is_empty()).map(|note| {
            div()
                .id("note")
                .test_support()
                .role(Role::Status)
                .aria_label(note.clone())
                .flex_none()
                .px(px(8.))
                .py(px(6.))
                .label()
                .text_color(colours.quiet_text)
                .child(note)
        });
        let rows = if self.found.is_empty() {
            let empty = div()
                .id("empty")
                .test_support()
                .role(Role::Status)
                .aria_label(self.empty.clone())
                .px(px(8.))
                .py(px(6.))
                .text_color(colours.quiet_text)
                .child(self.empty.clone());
            empty.into_any_element()
        } else if self.has_parts() {
            self.column(window, cx)
        } else {
            let count = self.found.len();
            let rows = uniform_list("rows", count, cx.processor(Self::rows));
            let height = self.row_height(window, cx) * count.min(MOST_ROWS) as f32;
            self.laid_out = count;
            rows.track_scroll(&self.scroll).h(height).into_any_element()
        };
        let role = if self.kind == ListKind::Menu {
            Role::Menu
        } else {
            Role::ListBox
        };
        div()
            .id("pick-list")
            .test_support()
            .role(role)
            .aria_label(name)
            .key_context(if self.search.is_some() {
                KEY_CONTEXT
            } else {
                MENU_CONTEXT
            })
            .when(self.search.is_none(), |list| list.track_focus(&self.focus))
            .on_action(cx.listener(|list, _: &PickPrevious, _, cx| list.move_by(-1, cx)))
            .on_action(cx.listener(|list, _: &PickNext, _, cx| list.move_by(1, cx)))
            .on_action(cx.listener(|list, _: &PickPageUp, _, cx| list.move_by(-PAGE, cx)))
            .on_action(cx.listener(|list, _: &PickPageDown, _, cx| list.move_by(PAGE, cx)))
            .on_action(cx.listener(|list, _: &PickFirst, _, cx| list.move_by(isize::MIN, cx)))
            .on_action(cx.listener(|list, _: &PickLast, _, cx| list.move_by(isize::MAX, cx)))
            .on_action(cx.listener(|list, _: &PickCurrent, _, cx| list.enter(cx)))
            .flex()
            .flex_col()
            .w_full()
            .children(search)
            .child(rows)
            .children(note)
            .children(announced)
    }
}

fn tick_box(is_ticked: bool, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .rounded(px(3.))
        .border_1()
        .map(|tick_box| {
            if is_ticked {
                let check = Icon::Check.with_size(px(12.)).text_color(colours.on_colour);
                tick_box.bg(colours.accent).border_color(colours.accent).child(check)
            } else {
                tick_box.border_color(colours.strong_line)
            }
        })
}

fn found_in(text: &str, query: &str) -> Vec<Range<usize>> {
    let lower = |letter: char| letter.to_lowercase().next().unwrap_or(letter);
    let letters: Vec<(usize, char)> = text.char_indices().map(|(at, letter)| (at, lower(letter))).collect();
    let wanted: Vec<char> = query.chars().map(lower).collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let end_of = |place: usize| letters.get(place).map_or(text.len(), |(at, _)| *at);
    let is_at = |place: usize| {
        let there = letters.iter().skip(place).map(|(_, letter)| *letter);
        there.take(wanted.len()).eq(wanted.iter().copied())
    };
    let mut ranges = Vec::new();
    let mut place = 0;
    while place < letters.len() {
        if is_at(place) {
            ranges.push(end_of(place)..end_of(place + wanted.len()));
            place += wanted.len();
        } else {
            place += 1;
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_is_found_whatever_the_case_and_whole_letters_are_marked() {
        assert_eq!(found_in("Tidewater tide", "TIDE"), [0..4, 10..14]);
        assert_eq!(found_in("Über über", "üb"), [0..3, 6..9]);
        assert!(found_in("abc", "abcd").is_empty());
        assert!(found_in("abc", "").is_empty());
    }
}
