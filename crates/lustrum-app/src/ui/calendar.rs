use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding, ParentElement,
    Render, Role, StatefulInteractiveElement, Styled, TestSupportExt, Window, actions, div, prelude::FluentBuilder, px,
};
use jiff::{ToSpan, civil::Date};

use super::{ActiveColours, Button, Icon, TextStyles};

actions!(
    lustrum,
    [
        DayBefore,
        DayAfter,
        WeekBefore,
        WeekAfter,
        MonthBefore,
        MonthAfter,
        YearBefore,
        YearAfter,
        WeekStart,
        WeekEnd,
        PickDay,
        NextControl,
        PreviousControl
    ]
);

const KEY_CONTEXT: &str = "Calendar";
/// The whole of it, with the buttons above the days.
const AROUND_CONTEXT: &str = "CalendarPanel";
const DAY_WIDTH: f32 = 34.;

pub(super) fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("left", DayBefore, context),
        KeyBinding::new("right", DayAfter, context),
        KeyBinding::new("up", WeekBefore, context),
        KeyBinding::new("down", WeekAfter, context),
        KeyBinding::new("pageup", MonthBefore, context),
        KeyBinding::new("pagedown", MonthAfter, context),
        KeyBinding::new("shift-pageup", YearBefore, context),
        KeyBinding::new("shift-pagedown", YearAfter, context),
        KeyBinding::new("home", WeekStart, context),
        KeyBinding::new("end", WeekEnd, context),
        KeyBinding::new("enter", PickDay, context),
        KeyBinding::new("space", PickDay, context),
        KeyBinding::new("tab", NextControl, Some(AROUND_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousControl, Some(AROUND_CONTEXT)),
    ]);
}

/// Both days are included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DatesPicked {
    pub first: Date,
    pub last: Date,
}

/// A month of days, of which a first and a last one are picked, up to today. The same day twice is a single day, and a
/// day before the first one takes its place.
pub struct Calendar {
    today: Date,
    cursor: Date,
    first: Option<Date>,
    current: Option<(Date, Date)>,
    focus: FocusHandle,
    around: FocusHandle,
}

impl EventEmitter<DatesPicked> for Calendar {}

impl Focusable for Calendar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Calendar {
    pub fn new(today: Date, current: Option<(Date, Date)>, cx: &mut Context<Self>) -> Self {
        Self {
            today,
            cursor: current.map_or(today, |(_, last)| last.min(today)),
            first: None,
            current,
            focus: cx.focus_handle().tab_stop(true),
            around: cx.focus_handle(),
        }
    }

    fn move_to(&mut self, day: Result<Date, jiff::Error>, cx: &mut Context<Self>) {
        if let Ok(day) = day {
            self.cursor = day.min(self.today);
            cx.notify();
        }
    }

    fn pick(&mut self, day: Date, cx: &mut Context<Self>) {
        if day > self.today {
            return;
        }
        self.cursor = day;
        match self.first {
            Some(first) if day >= first => cx.emit(DatesPicked { first, last: day }),
            _ => self.first = Some(day),
        }
        cx.notify();
    }

    /// Keeps the keyboard among its own controls, from the last of which it goes to the first.
    fn stay(&self, step: fn(&mut Window, &mut App), window: &mut Window, cx: &mut App) {
        step(window, cx);
        for _ in 0..1000 {
            if self.around.contains_focused(window, cx) {
                return;
            }
            step(window, cx);
        }
    }

    fn days_from_monday(&self) -> i64 {
        i64::from(self.cursor.weekday().to_monday_zero_offset())
    }

    fn day(&self, day: Date, has_focus: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colours = cx.colours();
        let is_cursor = day == self.cursor;
        let range = match self.first {
            Some(first) => Some((first, self.cursor.max(first))),
            None => self.current,
        };
        let is_in_range = range.is_some_and(|(first, last)| day >= first && day <= last);
        let is_end = range.is_some_and(|(first, last)| day == first || day == last);
        let is_future = day > self.today;
        let mut name = day.strftime("%A %-d %B %Y").to_string();
        if self.first == Some(day) {
            name.push_str(", first day");
        }
        div()
            .id(("day", usize::from(day.day().unsigned_abs())))
            .test_support()
            .role(Role::GridCell)
            .aria_label(name)
            .aria_selected(is_in_range)
            .when(is_cursor && has_focus, |cell| cell.aria_active_descendant())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(DAY_WIDTH))
            .h(px(28.))
            .rounded(px(5.))
            .border_2()
            .border_color(if is_cursor && has_focus {
                colours.accent
            } else {
                gpui_kit::transparent_black()
            })
            .tabular_figures()
            .when(is_in_range, |cell| {
                let cell = cell.bg(colours.accent_tint);
                if is_end || is_cursor {
                    cell
                } else {
                    cell.rounded(px(0.))
                }
            })
            .when(is_end, TextStyles::strong)
            .when(is_future, |cell| cell.text_color(colours.quiet_text).opacity(0.4))
            .when(!is_future, |cell| {
                cell.hover(|style| style.bg(colours.hover))
                    .on_click(cx.listener(move |calendar, _, _, cx| calendar.pick(day, cx)))
            })
            .child(day.day().to_string())
    }
}

impl Render for Calendar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colours = cx.colours();
        let has_focus = self.focus.is_focused(window);
        let month = self.cursor.first_of_month();
        let title = month.strftime("%B %Y").to_string();
        let calendar = cx.entity();
        let turn = |id, icon, name, months: i32| {
            let calendar = calendar.clone();
            Button::with_icon_only(id, icon, name, move |_, _, cx| {
                calendar.update(cx, |calendar, cx| {
                    let day = calendar.cursor.checked_add(months.months());
                    calendar.move_to(day, cx);
                });
            })
            .quiet()
        };
        let header = div()
            .flex()
            .items_center()
            .child(turn("month-before", Icon::Back, "The month before", -1))
            .child(div().flex_1().text_center().strong().child(title.clone()))
            .child(
                turn("month-after", Icon::Forward, "The month after", 1).disabled(month >= self.today.first_of_month()),
            );
        let weekdays = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].map(|weekday| {
            let cell = div().flex_none().w(px(DAY_WIDTH)).text_center();
            cell.label().text_color(colours.quiet_text).child(weekday)
        });
        let blanks = usize::from(month.weekday().to_monday_zero_offset().unsigned_abs());
        let mut cells: Vec<_> = (0..blanks)
            .map(|_| div().flex_none().w(px(DAY_WIDTH)).h(px(28.)).into_any_element())
            .collect();
        for day in 1..=month.days_in_month() {
            if let Ok(day) = Date::new(month.year(), month.month(), day) {
                cells.push(self.day(day, has_focus, cx).into_any_element());
            }
        }
        let hint = match self.first {
            Some(first) => format!("Now the last day. The first is {}.", first.strftime("%-d %b %Y")),
            None => "Choose the first day, then the last.".to_owned(),
        };
        let grid = div()
            .id("days")
            .test_support()
            .role(Role::Grid)
            .aria_label(format!("{title}. {hint}"))
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|calendar, _: &DayBefore, _, cx| calendar.move_to(calendar.cursor.yesterday(), cx)))
            .on_action(cx.listener(|calendar, _: &DayAfter, _, cx| calendar.move_to(calendar.cursor.tomorrow(), cx)))
            .on_action(cx.listener(|calendar, _: &WeekBefore, _, cx| {
                calendar.move_to(calendar.cursor.checked_sub(1.week()), cx)
            }))
            .on_action(
                cx.listener(|calendar, _: &WeekAfter, _, cx| {
                    calendar.move_to(calendar.cursor.checked_add(1.week()), cx)
                }),
            )
            .on_action(cx.listener(|calendar, _: &MonthBefore, _, cx| {
                calendar.move_to(calendar.cursor.checked_sub(1.month()), cx)
            }))
            .on_action(cx.listener(|calendar, _: &MonthAfter, _, cx| {
                calendar.move_to(calendar.cursor.checked_add(1.month()), cx)
            }))
            .on_action(cx.listener(|calendar, _: &YearBefore, _, cx| {
                calendar.move_to(calendar.cursor.checked_sub(1.year()), cx)
            }))
            .on_action(
                cx.listener(|calendar, _: &YearAfter, _, cx| {
                    calendar.move_to(calendar.cursor.checked_add(1.year()), cx)
                }),
            )
            .on_action(cx.listener(|calendar, _: &WeekStart, _, cx| {
                let back = calendar.days_from_monday().days();
                calendar.move_to(calendar.cursor.checked_sub(back), cx)
            }))
            .on_action(cx.listener(|calendar, _: &WeekEnd, _, cx| {
                let on = (6 - calendar.days_from_monday()).days();
                calendar.move_to(calendar.cursor.checked_add(on), cx)
            }))
            .on_action(cx.listener(|calendar, _: &PickDay, _, cx| calendar.pick(calendar.cursor, cx)))
            .flex()
            .flex_wrap()
            .w(px(DAY_WIDTH * 7.))
            .children(cells);
        div()
            .track_focus(&self.around)
            .key_context(AROUND_CONTEXT)
            .on_action(
                cx.listener(|calendar, _: &NextControl, window, cx| calendar.stay(Window::focus_next, window, cx)),
            )
            .on_action(
                cx.listener(|calendar, _: &PreviousControl, window, cx| calendar.stay(Window::focus_prev, window, cx)),
            )
            .flex()
            .flex_col()
            .gap(px(6.))
            .items_center()
            .child(div().w_full().child(header))
            .child(div().flex().children(weekdays))
            .child(grid)
            .child(
                div()
                    .w(px(DAY_WIDTH * 7.))
                    .label()
                    .text_color(colours.quiet_text)
                    .child(hint),
            )
    }
}
