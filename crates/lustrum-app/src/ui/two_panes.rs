use gpui_kit::{
    AnyElement, App, ContainerQuery, InteractiveElement, IntoElement, ParentElement, Pixels, ScrollHandle, Styled,
    Window, container_query, div, px,
};

use super::{ActiveColours, ScrollDown, ScrollUp, scroll_area, with_scroll_keys};

const LEAST_WIDTH_SIDE_BY_SIDE: Pixels = px(1100.);
const LINE: Pixels = px(1.);

// The same in both arrangements, or the focus would be lost when one gives way to the other.
const PANES: &str = "panes";
const FIRST: &str = "first-pane";
const SECOND: &str = "second-pane";

/// Two parts of a page side by side, each of which scrolls by itself. With less room, they are below each other and
/// scroll together.
///
/// The page keeps it, because it knows how far each part is scrolled.
#[derive(Clone)]
pub struct TwoPanes {
    first: ScrollHandle,
    second: ScrollHandle,
    wide: Fixed,
    /// Only if the second pane scrolls itself, for which it can't be below the first.
    narrow: Option<Fixed>,
}

/// The pane whose width is always the same. The other one takes the rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fixed {
    First(Pixels),
    #[cfg_attr(not(test), expect(dead_code, reason = "no page needs it yet"))]
    Second(Pixels),
}

pub struct Pane {
    /// What the content scrolls by, and has to follow the focus with. Both panes have the same one while they are below
    /// each other.
    pub scroll: ScrollHandle,
    #[cfg_attr(not(test), expect(dead_code, reason = "no page needs it yet"))]
    pub width: Pixels,
    pub is_beside: bool,
}

impl TwoPanes {
    /// `first` is what `Page Up` and `Page Down` scroll from outside the panes. From within one, they scroll that one.
    pub fn new(first: &ScrollHandle, wide: Fixed) -> Self {
        Self {
            first: first.clone(),
            second: ScrollHandle::new(),
            wide,
            narrow: None,
        }
    }

    /// For a second pane that brings a scroll area of its own, and acts on [`ScrollUp`] and [`ScrollDown`] if it is to
    /// have these keys. The panes then stay side by side, with these widths if there is less room.
    #[cfg_attr(not(test), expect(dead_code, reason = "no page needs it yet"))]
    pub fn second_scrolls_itself(mut self, narrow: Fixed) -> Self {
        self.narrow = Some(narrow);
        self
    }

    pub fn show<A: IntoElement, B: IntoElement>(
        &self,
        first: impl FnOnce(&Pane, &mut Window, &mut App) -> A + 'static,
        second: impl FnOnce(&Pane, &mut Window, &mut App) -> B + 'static,
    ) -> ContainerQuery {
        let panes = self.clone();
        // Only the layout knows the width that the panes get.
        container_query(move |room, window, cx| {
            let is_wide = room.width >= LEAST_WIDTH_SIDE_BY_SIDE;
            match if is_wide { Some(panes.wide) } else { panes.narrow } {
                Some(fixed) => panes.beside(fixed, room.width, first, second, window, cx),
                None => panes.stacked(room.width, first, second, window, cx),
            }
        })
    }

    fn beside<A: IntoElement, B: IntoElement>(
        &self,
        fixed: Fixed,
        width: Pixels,
        first: impl FnOnce(&Pane, &mut Window, &mut App) -> A,
        second: impl FnOnce(&Pane, &mut Window, &mut App) -> B,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let first_width = match fixed {
            Fixed::First(first) => first,
            Fixed::Second(second) => width - second - LINE,
        };
        let pane = |scroll: &ScrollHandle, width| Pane {
            scroll: scroll.clone(),
            width,
            is_beside: true,
        };
        let first = first(&pane(&self.first, first_width), window, cx);
        let second = second(&pane(&self.second, width - first_width - LINE), window, cx);
        let second = if self.narrow.is_some() {
            div()
                .id(SECOND)
                .size_full()
                // Or they would scroll the first pane.
                .on_action(|_: &ScrollUp, _, _| {})
                .on_action(|_: &ScrollDown, _, _| {})
                .child(second)
                .into_any_element()
        } else {
            scrolled(SECOND, &self.second, second).into_any_element()
        };
        div()
            .id(PANES)
            .flex()
            .size_full()
            .child(
                div()
                    .flex_none()
                    .w(first_width)
                    .h_full()
                    .child(scrolled(FIRST, &self.first, first)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .border_l_1()
                    .border_color(cx.colours().hairline)
                    .child(second),
            )
            .into_any_element()
    }

    fn stacked<A: IntoElement, B: IntoElement>(
        &self,
        width: Pixels,
        first: impl FnOnce(&Pane, &mut Window, &mut App) -> A,
        second: impl FnOnce(&Pane, &mut Window, &mut App) -> B,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let pane = Pane {
            scroll: self.first.clone(),
            width,
            is_beside: false,
        };
        let first = first(&pane, window, cx).into_any_element();
        let second = second(&pane, window, cx).into_any_element();
        let both = div()
            .flex()
            .flex_col()
            .child(div().id(FIRST).flex_none().child(first))
            .child(div().id(SECOND).flex_none().child(second));
        scrolled(PANES, &self.first, both).into_any_element()
    }
}

fn scrolled(id: &'static str, scroll: &ScrollHandle, content: impl IntoElement) -> impl IntoElement {
    let area = scroll_area(scroll, div().id(id).child(content));
    with_scroll_keys(scroll, div().size_full()).child(area)
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        Context, Render, Role, StatefulInteractiveElement, TestAppContext, TestSupportExt, size, test::TestQueryExt,
    };

    use super::*;
    use crate::{
        test_app::App as TestApp,
        ui::{
            Column, Row, Table, Tone,
            size::{NAVIGATION_WIDTH, TABLE_HEAD_HEIGHT},
        },
    };

    struct Harbours {
        panes: TwoPanes,
    }

    fn harbours(name: &'static str, pane: &Pane) -> impl IntoElement + use<> {
        let rows = (0..60).map(|number| {
            let name = format!("{name} {number}, {}", pane.width.as_f32());
            Row::new(("row", number as usize), [(name, Tone::Plain)]).on_click(|_, _, _| {})
        });
        let table = Table::new(name, name, [Column::text(name)], &pane.scroll).rows(rows);
        div()
            .id("harbours")
            .test_support()
            .role(Role::Group)
            .aria_label(format!("{name}, beside: {}", pane.is_beside))
            .px(px(10.))
            .child(table)
    }

    impl Render for Harbours {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let panes = self.panes.show(
                |pane, _, _| harbours("North", pane),
                |pane, _, _| harbours("South", pane),
            );
            div().size_full().child(panes)
        }
    }

    async fn open(panes: &TwoPanes, page_width: f32, cx: &mut TestAppContext) -> TestApp {
        let mut app = TestApp::open(cx).await;
        let panes = panes.clone();
        app.show_as_overview(|_| Harbours { panes });
        resize(&mut app, page_width);
        app
    }

    fn resize(app: &mut TestApp, page_width: f32) {
        app.cx
            .simulate_resize(size(px(page_width) + NAVIGATION_WIDTH, px(700.)));
        app.draw();
        app.draw();
    }

    /// The left edge of each within the page, and its width.
    fn lefts_and_widths(app: &mut TestApp, names: [&str; 2]) -> [(f32, f32); 2] {
        names.map(|name| {
            app.cx.update(|window, _| {
                let bounds = window.find_by_label(name).bounds();
                ((bounds.left() - NAVIGATION_WIDTH).as_f32(), bounds.size.width.as_f32())
            })
        })
    }

    const BESIDE: [&str; 2] = ["North, beside: true", "South, beside: true"];
    const STACKED: [&str; 2] = ["North, beside: false", "South, beside: false"];

    #[gpui_kit::test]
    async fn panes_are_below_each_other_if_the_page_is_narrow(cx: &mut TestAppContext) {
        let scroll = ScrollHandle::new();
        let panes = TwoPanes::new(&scroll, Fixed::First(px(596.)));
        let app = &mut open(&panes, 1100., cx).await;
        for scale in [1.25, 1.5, 2.] {
            app.cx.simulate_scale_factor_change(scale);
            resize(app, 1100.);
            let [(left, width), (second_left, second_width)] = lefts_and_widths(app, BESIDE);
            assert_eq!((left, width), (0., 596.));
            assert!((second_left - 597.).abs() < 1. && (second_width - 503.).abs() < 1.);

            resize(app, 1099.);
            for (left, width) in lefts_and_widths(app, STACKED) {
                assert!(left == 0. && (width - 1099.).abs() < 1., "{left} {width}");
            }
        }
    }

    #[gpui_kit::test]
    async fn panes_that_stay_beside_each_other_take_other_widths(cx: &mut TestAppContext) {
        let panes =
            TwoPanes::new(&ScrollHandle::new(), Fixed::Second(px(440.))).second_scrolls_itself(Fixed::First(px(300.)));
        let app = &mut open(&panes, 1192., cx).await;
        assert_eq!(lefts_and_widths(app, BESIDE), [(0., 751.), (752., 440.)]);

        resize(app, 732.);
        assert_eq!(lefts_and_widths(app, BESIDE), [(0., 300.), (301., 431.)]);
    }

    #[gpui_kit::test]
    async fn each_pane_scrolls_by_itself_and_follows_the_focus(cx: &mut TestAppContext) {
        let panes = TwoPanes::new(&ScrollHandle::new(), Fixed::First(px(596.)));
        let app = &mut open(&panes, 1200., cx).await;
        let scrolled = || [&panes.first, &panes.second].map(|scroll| scroll.offset().y);
        assert_eq!(scrolled(), [px(0.); 2]);

        app.tab_to("South 0, 603");
        app.press("end");
        let [first, second] = scrolled();
        assert!(first == px(0.) && second < px(0.), "{first:?} {second:?}");
        app.press("home");
        // The head of the table is above the row.
        assert_eq!(scrolled(), [px(0.), -TABLE_HEAD_HEIGHT]);

        app.press("pagedown");
        let [first, second] = scrolled();
        assert!(first == px(0.) && second < px(0.), "{first:?} {second:?}");
        app.tab_to("North 0, 596");
        app.press("pagedown");
        assert!(scrolled()[0] < px(0.));
        assert_eq!(scrolled()[1], second);
    }

    #[gpui_kit::test]
    async fn the_keys_of_a_pane_that_scrolls_itself_leave_the_other_alone(cx: &mut TestAppContext) {
        let scroll = ScrollHandle::new();
        let panes = TwoPanes::new(&scroll, Fixed::First(px(596.))).second_scrolls_itself(Fixed::First(px(300.)));
        let app = &mut TestApp::open(cx).await;
        app.show_as_overview(|_| Harbours { panes });
        // As the frame does it for a page.
        app.frame
            .update(&mut app.cx, |frame, cx| frame.scroll_overview_by(scroll.clone(), cx));
        resize(app, 1200.);

        app.tab_to("South 0, 603");
        app.press("pagedown");
        assert_eq!(scroll.offset().y, px(0.));

        app.tab_to("North 0, 596");
        app.press("pagedown");
        assert!(scroll.offset().y < px(0.));
    }

    #[gpui_kit::test]
    async fn the_focus_stays_when_the_panes_move_below_each_other(cx: &mut TestAppContext) {
        let panes = TwoPanes::new(&ScrollHandle::new(), Fixed::First(px(596.)));
        let app = &mut open(&panes, 1200., cx).await;
        app.tab_to("South 0, 603");
        app.press("down");

        resize(app, 800.);
        assert_eq!(app.focused().as_deref(), Some("South 1, 800"));

        app.press("end");
        assert!(panes.first.offset().y < px(0.));
    }
}
