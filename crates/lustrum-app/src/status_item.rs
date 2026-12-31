//! What the service is doing, at the foot of the navigation, with everything about it in a pop-up.

#[cfg(test)]
mod tests;
mod update;

use std::{path::Path, time::Duration};

use gpui_kit::{
    AnyElement, App, Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, TestSupportExt, Window, div,
    prelude::FluentBuilder, px,
};
use jiff::{Timestamp, tz::TimeZone};
use lustrum_format::{Problem, ProblemKind, UPGRADE_COMMAND, counted, problems, size};
use lustrum_model::{Remaining, ServiceStatus, SourceState, SourceStatus};

use crate::{
    data::{Connection, ConnectionState, Content, Data, Outgoing, SendOut, Trouble},
    panel_view::open_log_folder,
    problem_report,
    ui::{ActiveColours, Button, Icon, PopUp, TextStyles, announcement},
};
use update::{Announcer, Focus, Notice, newer_release};

const MOST_NAMED: usize = 3;
const SAYS_COPIED_FOR: Duration = Duration::from_secs(2);

pub struct StatusItem {
    data: Data,
    /// What was said last, which stays until there is something else to say, so that the pop-up doesn't close.
    summary: Option<Summary>,
    is_open: bool,
    /// Of the button that opens the pop-up.
    focus: FocusHandle,
    announcer: Announcer,
    focus_of_update: Focus,
    focus_of_content: FocusHandle,
    is_copied: bool,
    _copied: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// The state in a word, and what matters most about it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Summary {
    icon: Icon,
    what: SharedString,
    detail: Option<SharedString>,
}

impl Summary {
    fn new(icon: Icon, what: impl Into<SharedString>, detail: Option<SharedString>) -> Self {
        let what = what.into();
        Self { icon, what, detail }
    }

    fn name(&self) -> SharedString {
        match &self.detail {
            Some(detail) => format!("Status: {}, {detail}", self.what).into(),
            None => format!("Status: {}", self.what).into(),
        }
    }
}

impl StatusItem {
    pub fn new(data: Data, cx: &mut Context<Self>) -> Self {
        Self {
            _subscriptions: [
                cx.observe(&data.connection, |_, _, cx| cx.notify()),
                cx.observe(&data.status, |_, _, cx| cx.notify()),
            ],
            summary: None,
            is_open: false,
            focus: cx.focus_handle().tab_stop(true),
            announcer: Announcer::default(),
            focus_of_update: Focus::new(cx),
            focus_of_content: cx.focus_handle(),
            is_copied: false,
            _copied: Task::ready(()),
            data,
        }
    }

    /// For something that opens on top of everything. The button then has the focus, as it had before it opened the
    /// pop-up.
    pub fn close_pop_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_open) {
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// `None` for the moments between connecting and the first status.
    fn summary(&self, newer: Option<&str>, cx: &App) -> Option<Summary> {
        let status = status(&self.data, cx);
        match self.data.connection.read(cx).state() {
            ConnectionState::OtherVersion(_) => Some(Summary::new(
                Icon::Unreachable,
                "No service",
                Some("Another version".into()),
            )),
            ConnectionState::Missing(trouble) => {
                let was_there = status.is_some() || trouble.is_some();
                let detail = if was_there { "Starting it again" } else { "Starting it" };
                Some(Summary::new(Icon::Unreachable, "No service", Some(detail.into())))
            }
            ConnectionState::Connecting | ConnectionState::Connected => {
                let status = status?;
                Some(summary_of(status, &worth_saying(status, &self.data, cx), newer))
            }
        }
    }

    /// Nothing while the service is missing, because the last that it said may not be true any more.
    fn newer_release(&self, cx: &App) -> Option<String> {
        let state = self.data.connection.read(cx).state();
        let is_there = matches!(state, ConnectionState::Connecting | ConnectionState::Connected);
        let status = status(&self.data, cx).filter(|_| is_there)?;
        newer_release(status, self.data.version)
    }

    fn copy_command(&mut self, cx: &mut Context<Self>) {
        (self.data.send_out)(Outgoing::Copied(UPGRADE_COMMAND), cx);
        self.is_copied = true;
        let moment = cx.background_executor().timer(SAYS_COPIED_FOR);
        self._copied = cx.spawn(async move |item, cx| {
            moment.await;
            let _ = item.update(cx, |item, cx| {
                item.is_copied = false;
                cx.notify();
            });
        });
        cx.notify();
    }
}

fn status<'a>(data: &Data, cx: &'a App) -> Option<&'a ServiceStatus> {
    match data.status.read(cx).content(cx) {
        Content::Value { value, .. } => Some(value),
        Content::Nothing { .. } | Content::Failed(_) => None,
    }
}

fn summary_of(status: &ServiceStatus, problems: &[Problem], newer: Option<&str>) -> Summary {
    if let Some(first) = problems.first() {
        let count = counted(problems.len() as u64, "problem");
        return Summary::new(Icon::Attention, count, Some(first.what.clone().into()));
    }
    let mut importing = status.sources.iter().filter(|source| is_importing(source)).peekable();
    if importing.peek().is_none() {
        return match newer {
            Some(version) => {
                let release = format!("Lustrum {version}");
                Summary::new(Icon::Update, "Update available", Some(release.into()))
            }
            None => Summary::new(Icon::Check, "Up to date", None),
        };
    }
    let files = importing
        .filter_map(|source| source.remaining)
        .map(|left| left.files)
        .sum();
    let detail = match files {
        0 => "Looking for files".into(),
        files => format!("{} to go", counted(files, "file")).into(),
    };
    Summary::new(Icon::Import, "Importing", Some(detail))
}

pub(crate) fn is_importing(source: &SourceStatus) -> bool {
    source.state != Some(SourceState::Offline) && source.up_to_date_since.is_none()
}

/// Only what a person can do something about or should know of. The rest passes by itself or was meant.
fn worth_saying(status: &ServiceStatus, data: &Data, cx: &App) -> Vec<Problem> {
    let filter = data.filter.read(cx);
    let zone = filter.time_zone().cloned().unwrap_or(TimeZone::UTC);
    let at = |at| {
        let Ok(at) = Timestamp::from_millisecond(at) else {
            return "an unknown time".to_owned();
        };
        let at = at.to_zoned_datetime(zone.clone());
        let is_today = filter.today() == Some(at.date());
        at.strftime(if is_today { "%H:%M" } else { "%H:%M on %-d %b" })
            .to_string()
    };
    let is_wanted = |kind| {
        !matches!(
            kind,
            ProblemKind::ConfigurationTakenUp | ProblemKind::PriceOverride | ProblemKind::PricesPaused
        )
    };
    let mut problems = problems(status, is_wanted, MOST_NAMED, at);
    for problem in &mut problems {
        // They mark commands and code in a terminal.
        problem.next_step.retain(|letter| letter != '`');
    }
    problems
}

impl Render for StatusItem {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let newer = self.newer_release(cx);
        self.summary = self.summary(newer.as_deref(), cx).or(self.summary.take());
        let Some(summary) = self.summary.clone() else {
            return div().into_any_element();
        };
        if newer.is_none() && self.focus_of_update.is_within(window) {
            self.focus_of_content.focus(window, cx);
        }
        let news = self.announcer.look(newer.as_deref());
        let data = self.data.clone();
        let name = summary.name();
        let label = label(summary, cx);
        let item = cx.entity();
        let follow = move |is_open, _: &mut Window, cx: &mut App| {
            item.update(cx, |item, cx| {
                item.is_open = is_open;
                cx.notify();
            });
        };
        let item = cx.entity();
        let notice = newer.map(|newer| Notice {
            newer,
            own: self.data.version,
            send_out: self.data.send_out,
            is_copied: self.is_copied,
            focus: self.focus_of_update.clone(),
            copy: Box::new(move |cx| item.update(cx, Self::copy_command)),
        });
        let pop_up = PopUp::new("status", name, "Status", label, px(405.), &self.focus, move |_, cx| {
            pop_up(&data, notice, cx)
        });
        div()
            .relative()
            .child(
                pop_up
                    .track_content_focus(&self.focus_of_content)
                    .open(self.is_open, follow),
            )
            .child(announcement("update-news", news))
            .child(announcement("copied", if self.is_copied { "Copied" } else { "" }))
            .into_any_element()
    }
}

fn label(summary: Summary, cx: &App) -> impl IntoElement + use<> {
    let detail = summary.detail.map(|detail| {
        let colour = cx.colours().quiet_text;
        div().truncate().text_color(colour).child(detail)
    });
    div()
        .flex()
        .w_full()
        .gap(px(8.))
        .child(coloured(summary.icon, cx))
        .child(div().flex_1().min_w_0().child(summary.what).children(detail))
}

fn coloured(icon: Icon, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let colour = match icon {
        Icon::Attention => colours.attention_icon,
        Icon::Unreachable => colours.failure_mark,
        Icon::Update => colours.text,
        _ => colours.quiet_text,
    };
    icon.with_size(px(16.)).flex_none().text_color(colour)
}

fn pop_up(data: &Data, notice: Option<Notice>, cx: &App) -> impl IntoElement + use<> {
    let content = div().flex().flex_col().px(px(14.)).pt(px(12.)).pb(px(9.));
    let connection = data.connection.read(cx);
    let content = match (connection.state(), status(data, cx)) {
        (ConnectionState::Missing(None), _) | (ConnectionState::Connecting | ConnectionState::Connected, None) => {
            content.child(entry(
                Icon::Unreachable,
                "Lustrum's service is being started",
                "That takes a few seconds.",
                None,
                cx,
            ))
        }
        (ConnectionState::Missing(Some(trouble)) | ConnectionState::OtherVersion(trouble), _) => {
            content.child(without_service(trouble, data, cx))
        }
        (_, Some(status)) => {
            let problems = worth_saying(status, data, cx);
            let sources = status.sources.iter().map(|source| source_row(source, cx));
            content
                .when_some(notice, |content, notice| {
                    content.child(notice.draw(cx)).child(hairline(cx).mb(px(10.)))
                })
                .child(heading("Sources", cx))
                .when(status.sources.is_empty(), |content| {
                    content.child(div().py(px(5.)).child("config.toml names no source."))
                })
                .children(sources)
                .when(!problems.is_empty(), |content| {
                    content
                        .child(hairline(cx).mb(px(10.)))
                        .child(heading(&counted(problems.len() as u64, "problem"), cx))
                        .children(problems.iter().enumerate().map(|(index, problem)| {
                            let button = open_configuration(problem, index, status, data.send_out);
                            entry(Icon::Attention, &problem.what, &problem.next_step, button, cx)
                        }))
                })
        }
    };
    content.child(hairline(cx).mb(px(6.))).child(about(data, cx))
}

fn hairline(cx: &App) -> Div {
    div().flex_none().h(px(1.)).mt(px(7.)).bg(cx.colours().hairline)
}

fn about(data: &Data, cx: &App) -> impl IntoElement + use<> {
    let (version, send_out) = (data.version, data.send_out);
    let report = Button::new("report-problem", "Report a problem", move |_, _, cx| {
        let address = problem_report::address(version, &problem_report::this_system());
        send_out(Outgoing::Address(&address), cx);
    });
    let version = format!("Lustrum {version}");
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.))
        // The label of the button ends where the lines above do.
        .mr(px(-8.))
        .child(
            div()
                .id("version")
                .test_support()
                .role(Role::Label)
                .aria_label(version.clone())
                .min_w_0()
                .label()
                .text_color(cx.colours().quiet_text)
                .child(version),
        )
        .child(report.quiet().small())
}

fn without_service(trouble: &Trouble, data: &Data, cx: &App) -> impl IntoElement + use<> {
    let connection = data.connection.clone();
    let try_again = Button::new("try-again", "Try again", move |_, _, cx| {
        connection.update(cx, Connection::try_again);
    });
    let buttons = div()
        .flex()
        .gap(px(8.))
        .child(try_again)
        .children(trouble.is_in_log.then(|| open_log_folder(data)));
    let buttons = Some(buttons.into_any_element());
    entry(Icon::Unreachable, &trouble.what, &trouble.next_step, buttons, cx)
}

/// `index` tells it from the button of another problem.
fn open_configuration(
    problem: &Problem,
    index: usize,
    status: &ServiceStatus,
    send_out: SendOut,
) -> Option<AnyElement> {
    let is_in_file = matches!(problem.kind, ProblemKind::Configuration | ProblemKind::UnknownKey);
    let file = Path::new(&status.folders.config).join("config.toml");
    is_in_file.then(|| {
        Button::new(("open-configuration", index), "Open config.toml", move |_, _, cx| {
            send_out(Outgoing::Opened(&file), cx);
        })
        .into_any_element()
    })
}

fn heading(text: &str, cx: &App) -> impl IntoElement + use<> {
    div().label().text_color(cx.colours().quiet_text).child(text.to_owned())
}

fn source_row(source: &SourceStatus, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let (icon, colour) = if source.state == Some(SourceState::Offline) {
        (Icon::Attention, colours.attention_text)
    } else if is_importing(source) {
        (Icon::Import, colours.quiet_text)
    } else {
        (Icon::Check, colours.quiet_text)
    };
    let state = state_of(source);
    let first_line = div()
        .flex()
        .gap(px(8.))
        .child(div().flex_1().min_w_0().truncate().child(source.name.clone()))
        .child(div().flex_none().text_color(colour).child(state.clone()));
    let path = div().label().text_color(colours.quiet_text).child(source.path.clone());
    let name = format!("{}: {state}, {}", source.name, source.path);
    row(icon, name, div().child(first_line).child(path), cx)
}

fn state_of(source: &SourceStatus) -> String {
    match (source.state, source.up_to_date_since, source.remaining) {
        (Some(SourceState::Offline), ..) => "Out of reach".to_owned(),
        (None, ..) => "Not reached yet".to_owned(),
        (Some(SourceState::Online), None, Some(Remaining { files, bytes })) if files > 0 => {
            format!("Importing, {} ({}) to go", counted(files, "file"), size(bytes))
        }
        (Some(SourceState::Online), None, _) => "Looking for files".to_owned(),
        (Some(SourceState::Online), Some(_), _) if source.reindexing_since.is_some() => "Reading it again".to_owned(),
        (Some(SourceState::Online), Some(_), _) => "Up to date".to_owned(),
    }
}

fn entry(icon: Icon, what: &str, next_step: &str, buttons: Option<AnyElement>, cx: &App) -> impl IntoElement + use<> {
    let lines = div()
        .child(div().strong().child(what.to_owned()))
        .child(next_step.to_owned())
        .children(buttons.map(|buttons| div().flex().mt(px(6.)).child(buttons)));
    row(icon, format!("{what}. {next_step}"), lines, cx)
}

fn row(icon: Icon, name: String, lines: Div, cx: &App) -> impl IntoElement + Styled + use<> {
    div()
        .id(SharedString::from(name.clone()))
        .test_support()
        .role(Role::Group)
        .aria_label(name)
        .flex()
        .gap(px(8.))
        .py(px(5.))
        .child(coloured(icon, cx))
        .child(lines.flex().flex_col().flex_1().min_w_0())
}
