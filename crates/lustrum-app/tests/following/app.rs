//! The app in a window that nobody sees, used as a person would, by mouse or by keyboard.

use gpui_kit::{
    ElementId, Modifiers, Pixels, Point, TestAppContext, VisualTestContext,
    test::{ElementSnapshot, TestQueryExt, TestWindowExt},
};
use lustrum_app::{
    data::{Chosen, Data},
    init, window,
};

use crate::analytics::Analytics;

const MAIN_MODIFIER: &str = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hand {
    Mouse,
    Keyboard,
}

pub struct App {
    data: Data,
    pub hand: Hand,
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
            cx: VisualTestContext::from_window(window, cx),
        };
        app.cx.update(|window, _| window.activate_window());
        app.cx.run_until_parked();
        app
    }

    pub fn change_filter(&mut self, change: impl FnOnce(&mut Chosen)) {
        let filter = self.data.filter.clone();
        filter.update(&mut self.cx, |filter, cx| filter.change(change, cx));
        self.cx.run_until_parked();
    }

    fn press(&mut self, key: &str) {
        self.cx.simulate_keystrokes(key);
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
        let mut reached = Vec::new();
        for _ in 0..40 {
            let name = reads(self);
            if name.starts_with(start) {
                return;
            }
            reached.push(name);
            self.press(key);
        }
        panic!("{key} doesn't lead to {start}, only to {reached:#?}");
    }

    /// Of a chart, to which the names of its marks are only told while it has the focus.
    fn mark(&mut self, chart: &str) -> ElementSnapshot {
        self.elements_in(chart).remove(0)
    }

    /// Goes to a mark by keyboard, first to the last bar or cell and from there on with `key`.
    #[track_caller]
    pub fn go_to_mark(&mut self, chart: &str, key: &str, start: &str) -> ElementSnapshot {
        self.tab_into(chart);
        // From a part of a bar, where the keyboard may have been before, to all of it, or to the last row of cells.
        let mut before = None;
        while before.as_ref() != Some(&name(&self.mark(chart))) {
            before = Some(name(&self.mark(chart)));
            self.press("down");
        }
        self.press("end");
        self.press_until(key, |app| name(&app.mark(chart)), start);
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

    /// The name of what has the focus, or of the selected row where all rows have the focus together.
    fn current_in(&mut self, group: &str) -> String {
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

pub fn name(element: &ElementSnapshot) -> String {
    element.label().unwrap_or_default().to_owned()
}
