//! The app in a window that nobody sees, used as a person would, by mouse or by keyboard.

use gpui_kit::{
    ElementId, Modifiers, Pixels, Point, TestAppContext, VisualTestContext, point, px, size,
    test::{ElementSnapshot, TestQueryExt, TestWindowExt},
};
use lustrum_app::{
    data::{Chosen, Data},
    init, window,
};

use crate::analytics::Analytics;

/// Of the ring around a mark.
const BELOW_MARK: Pixels = px(4.);
/// In the timeline.
const GAP_AFTER_LABELS: Pixels = px(4.);
const MAIN_MODIFIER: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hand {
    Mouse,
    Keyboard,
}

pub struct App {
    data: Data,
    pub hand: Hand,
    /// The page, the number and the step that is under way, said if the test ends here.
    pub step: String,
    cx: VisualTestContext,
}

impl App {
    pub async fn open(analytics: &Analytics, hand: Hand, cx: &mut TestAppContext) -> Self {
        cx.update(init);
        let data = cx.update(|cx| Data::new(analytics.surroundings(), cx));
        let opening = cx.update(|cx| window::open(window::options(cx), data.clone(), || {}, cx));
        let (window, _) = opening.await.unwrap();
        let mut app = Self {
            data,
            hand,
            step: String::new(),
            cx: VisualTestContext::from_window(window, cx),
        };
        app.cx.update(|window, _| window.activate_window());
        app.cx.run_until_parked();
        app
    }

    /// So that nothing is out of sight, where the mouse couldn't reach it.
    pub fn make_room(&mut self) {
        self.cx.simulate_resize(size(px(1920.), px(2400.)));
        self.cx.run_until_parked();
    }

    /// Finds a page by its name with `Ctrl+K`, and opens it.
    #[track_caller]
    pub fn go_to(&mut self, page: &str) {
        self.step = format!("{page}, opening it with Ctrl+K");
        self.press_with_main_modifier("k");
        self.cx.simulate_input(&page.to_lowercase());
        self.cx.run_until_parked();
        match self.hand {
            Hand::Mouse => {
                let found = self.named("go-to", page);
                self.click_at(found.bounds().center());
            }
            Hand::Keyboard => self.enter(),
        }
        assert_eq!(self.page(), page);
    }

    pub fn change_filter(&mut self, change: impl FnOnce(&mut Chosen)) {
        let filter = self.data.filter.clone();
        filter.update(&mut self.cx, |filter, cx| filter.change(change, cx));
        self.cx.run_until_parked();
    }

    pub fn press(&mut self, key: &str) {
        self.cx.simulate_keystrokes(key);
        self.cx.run_until_parked();
    }

    /// Some controls only follow once the key is let go.
    pub fn enter(&mut self) {
        self.cx.update(|window, cx| window.press("enter", cx));
        self.cx.run_until_parked();
    }

    pub fn press_with_main_modifier(&mut self, key: &str) {
        self.press(&format!("{MAIN_MODIFIER}-{key}"));
    }

    pub fn click_at(&mut self, at: Point<Pixels>) {
        self.cx.simulate_mouse_move(at, None, Modifiers::default());
        self.cx.simulate_click(at, Modifiers::default());
        self.cx.run_until_parked();
    }

    fn elements(&mut self) -> Vec<ElementSnapshot> {
        self.cx.update(|window, _| window.elements())
    }

    /// Those in what has this ID.
    pub fn elements_in(&mut self, id: &str) -> Vec<ElementSnapshot> {
        let id = ElementId::from(id.to_owned());
        let is_in = |element: &ElementSnapshot| element.path().split_last().is_some_and(|(_, path)| path.contains(&id));
        self.elements().into_iter().filter(is_in).collect()
    }

    #[track_caller]
    pub fn find(&mut self, id: &str) -> ElementSnapshot {
        self.cx.update(|window, _| window.find(id.to_owned()))
    }

    /// The outermost in what has this ID whose name begins like this.
    #[track_caller]
    pub fn named(&mut self, id: &str, start: &str) -> ElementSnapshot {
        let elements = self.elements_in(id);
        let mut found: Vec<_> = elements
            .iter()
            .filter(|element| name(element).starts_with(start))
            .collect();
        found.sort_by_key(|element| element.path().len());
        let Some(first) = found.first() else {
            let names: Vec<_> = elements.iter().map(name).collect();
            panic!("nothing in {id} is called {start}: {names:#?}");
        };
        ElementSnapshot::clone(first)
    }

    /// Those in what has this ID that are wanted, from the top.
    pub fn names_in(&mut self, id: &str, is_wanted: impl Fn(&str) -> bool) -> Vec<String> {
        let mut found: Vec<_> = self.elements_in(id);
        found.retain(|element| is_wanted(&name(element)));
        found.sort_by(|one, other| one.bounds().top().as_f32().total_cmp(&other.bounds().top().as_f32()));
        found.iter().map(name).collect()
    }

    #[track_caller]
    pub fn says(&mut self, id: &str) -> String {
        name(&self.find(id))
    }

    pub fn focused_name(&mut self) -> String {
        self.focused().as_ref().map(name).unwrap_or_default()
    }

    /// The innermost, because a page counts as focused with everything in it.
    fn focused(&mut self) -> Option<ElementSnapshot> {
        self.elements()
            .into_iter()
            // The groups of the timeline have no focus of their own, which the test platform can't answer for.
            .filter(|element| element.try_focused().is_ok_and(|focused| focused == Some(true)))
            .max_by_key(|element| element.path().len())
    }

    /// Into what has this ID.
    #[track_caller]
    fn tab_into(&mut self, id: &str) {
        let wanted = ElementId::from(id.to_owned());
        let mut reached = Vec::new();
        for _ in 0..40 {
            let focused = self.focused();
            if focused.as_ref().is_some_and(|focused| focused.path().contains(&wanted)) {
                return;
            }
            reached.extend(focused.as_ref().map(name));
            self.press("tab");
        }
        panic!("the Tab key doesn't lead into {id}, only to {reached:#?}");
    }

    /// Presses the key until what `reads` says begins like this.
    #[track_caller]
    fn press_until(&mut self, key: &str, reads: impl Fn(&mut Self) -> String, start: &str) {
        self.press_until_that(key, reads, |name| name.starts_with(start), start);
    }

    #[track_caller]
    fn press_until_that(
        &mut self,
        key: &str,
        reads: impl Fn(&mut Self) -> String,
        is_wanted: impl Fn(&str) -> bool,
        wanted: &str,
    ) {
        let mut reached = Vec::new();
        for _ in 0..40 {
            let name = reads(self);
            if is_wanted(&name) {
                return;
            }
            reached.push(name);
            self.press(key);
        }
        panic!("{key} doesn't lead to {wanted}, only to {reached:#?}");
    }

    /// Of a chart, to which the names of its marks are only told while it has the focus.
    fn mark(&mut self, chart: &str) -> ElementSnapshot {
        self.elements_in(chart).remove(0)
    }

    /// Goes to a mark by keyboard, first to the last bar or cell and from there on with `key`.
    #[track_caller]
    pub fn go_to_mark(&mut self, chart: &str, key: &str, start: &str) -> ElementSnapshot {
        self.go_to_mark_that(chart, key, |name| name.starts_with(start), start)
    }

    #[track_caller]
    pub fn go_to_mark_that(
        &mut self,
        chart: &str,
        key: &str,
        is_wanted: impl Fn(&str) -> bool,
        wanted: &str,
    ) -> ElementSnapshot {
        self.tab_into(chart);
        // From a part of a bar, where the keyboard may have been before, to all of it, or to the last row of cells.
        let mut before = None;
        while before.as_ref() != Some(&name(&self.mark(chart))) {
            before = Some(name(&self.mark(chart)));
            self.press("down");
        }
        self.press("end");
        self.press_until_that(key, |app| name(&app.mark(chart)), is_wanted, wanted);
        self.mark(chart)
    }

    /// Selects a call in the lane of the main thread, or in the first of a subagent.
    #[track_caller]
    pub fn go_to_call(&mut self, is_of_subagent: bool, title: &str) {
        self.tab_into("timeline-lanes");
        self.press("home");
        if is_of_subagent {
            self.press("down");
        }
        self.press_until("right", |app| name(&app.find("selected")), title);
    }

    /// Follows a button, a link or a row, and returns its name. Each group has one stop of the `Tab` key.
    #[track_caller]
    pub fn follow(&mut self, group: &str, start: &str, next: &str) -> String {
        let element = self.named(group, start);
        match self.hand {
            Hand::Mouse => self.click_at(element.bounds().center()),
            Hand::Keyboard => {
                self.tab_into(group);
                self.press("home");
                self.press_until(next, |app| app.current_in(group), start);
                self.enter();
            }
        }
        name(&element)
    }

    /// Follows a row of a table or a link of a list, in which the focus moves from one to the other.
    #[track_caller]
    pub fn follow_row(&mut self, group: &str, start: &str) -> String {
        let element = self.named(group, start);
        match self.hand {
            Hand::Mouse => self.click_at(element.bounds().center()),
            Hand::Keyboard => {
                self.tab_to_row(group);
                self.press("home");
                self.press_until("down", Self::focused_name, start);
                self.enter();
            }
        }
        name(&element)
    }

    /// The heads of a table are in it too, and are a stop of the Tab key of their own.
    #[track_caller]
    fn tab_to_row(&mut self, group: &str) {
        let wanted = ElementId::from(group.to_owned());
        for _ in 0..80 {
            let is_row = |focused: &ElementSnapshot| focused.path().contains(&wanted) && name(focused).contains(". ");
            if self.focused().as_ref().is_some_and(is_row) {
                return;
            }
            self.press("tab");
        }
        panic!("the Tab key doesn't lead to a row of {group}");
    }

    /// Chooses one of the values of a switch.
    #[track_caller]
    pub fn switch_to(&mut self, switch: &str, value: &str) {
        let element = self.named(switch, value);
        match self.hand {
            Hand::Mouse => self.click_at(element.bounds().center()),
            Hand::Keyboard => {
                self.tab_into(switch);
                for _ in 0..4 {
                    self.press("left");
                }
                self.press_until("right", Self::focused_name, value);
                self.enter();
            }
        }
    }

    /// Activates the mark that the keyboard is on, by the key or by a click where it is drawn.
    pub fn activate_mark(&mut self, mark: &ElementSnapshot, is_bar: bool) {
        match self.hand {
            Hand::Keyboard => self.enter(),
            Hand::Mouse => {
                let ring = mark.bounds();
                let y = if is_bar {
                    ring.bottom() - BELOW_MARK - px(1.)
                } else {
                    ring.center().y
                };
                self.click_at(point(ring.center().x, y));
            }
        }
    }

    /// Follows what stands by itself.
    #[track_caller]
    pub fn activate(&mut self, id: &str) {
        match self.hand {
            Hand::Mouse => {
                let element = self.find(id);
                self.click_at(element.bounds().center());
            }
            Hand::Keyboard => {
                self.tab_into(id);
                self.enter();
            }
        }
    }

    /// From a session back to the page that it was opened from.
    pub fn leave_session(&mut self) {
        match self.hand {
            Hand::Mouse => {
                let back = self.find("back");
                self.click_at(back.bounds().center());
            }
            // The first lets go of what is selected.
            Hand::Keyboard => {
                self.press("escape");
                self.press("escape");
            }
        }
    }

    /// Selects a call of the session that is shown, which ran from `start` to `end`.
    #[track_caller]
    pub fn select_call(&mut self, call: &CallInTimeline<'_>) {
        match self.hand {
            Hand::Keyboard => self.go_to_call(call.is_of_subagent, call.title),
            Hand::Mouse => {
                let [start, end] = call.session;
                let middle = i64::midpoint(call.ran[0], call.ran[1]);
                let share = (middle - start) as f32 / (end - start) as f32;

                let label = self
                    .named("timeline-lanes", &format!("{}. Started", call.thread))
                    .bounds();
                let left = label.right() + GAP_AFTER_LABELS;
                let width = self.find("timeline-lanes").bounds().right() - left;
                self.click_at(point(left + width * share, label.center().y));
            }
        }
    }

    /// The name of what has the focus, or of the selected row where all rows have the focus together.
    pub fn current_in(&mut self, group: &str) -> String {
        let id = ElementId::from(group.to_owned());
        let focused = self.focused().filter(|focused| focused.path().last() != Some(&id));
        let rows = self.elements_in(group);
        let selected = || rows.into_iter().find(|row| row.selected() == Some(true));
        focused.or_else(selected).as_ref().map(name).unwrap_or_default()
    }

    pub fn page(&mut self) -> String {
        name(&self.find("page"))
    }
}

pub struct CallInTimeline<'a> {
    pub title: &'a str,
    pub thread: &'a str,
    pub is_of_subagent: bool,
    pub session: [i64; 2],
    pub ran: [i64; 2],
}

impl Drop for App {
    fn drop(&mut self) {
        if std::thread::panicking() && !self.step.is_empty() {
            #[allow(clippy::print_stderr, reason = "it says where the test ended")]
            {
                eprintln!("Failed at {}", self.step);
            }
        }
    }
}

pub fn name(element: &ElementSnapshot) -> String {
    element.label().unwrap_or_default().to_owned()
}
