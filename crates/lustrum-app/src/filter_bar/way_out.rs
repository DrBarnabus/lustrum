use gpui_kit::{AnyElement, App, IntoElement, ParentElement};
use jiff::ToSpan;
use lustrum_model::Filter;

use super::{
    conditions::{Condition, Names},
    import_words, range_words, source_names, values_in_words,
};
use crate::{
    data::{Chosen, Content, Data, Dates},
    ui::{Button, Icon, Message},
};

pub const STILL_IMPORTED: &str = "Your history is still being imported.";

/// What an empty answer rules out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lacking {
    /// One can still have gone on working without starting a message.
    Sessions,
    SessionsAndWork,
    ToolCalls,
    /// Those of one tool or command, by its name.
    CallsOf(String),
}

impl Lacking {
    fn icon(&self) -> Icon {
        match self {
            Self::Sessions | Self::SessionsAndWork => Icon::Sessions,
            Self::ToolCalls | Self::CallsOf(_) => Icon::Tools,
        }
    }

    fn passes_no_filter(&self) -> String {
        match self {
            Self::Sessions | Self::SessionsAndWork => "No session passes the filters".to_owned(),
            Self::ToolCalls => "No tool call passes the filters".to_owned(),
            Self::CallsOf(name) => format!("No call of {name} passes the filters"),
        }
    }

    fn in_these_dates(&self) -> String {
        match self {
            Self::Sessions | Self::SessionsAndWork => "No session in these dates".to_owned(),
            Self::ToolCalls => "No tool was called in these dates".to_owned(),
            Self::CallsOf(name) => format!("{name} wasn't called in these dates"),
        }
    }

    /// `when` starts with "on" or "from".
    fn what_would_count(&self, when: &str) -> String {
        match self {
            Self::Sessions | Self::SessionsAndWork => format!("No session sent a message {when}."),
            Self::ToolCalls => format!("No call started {when}."),
            Self::CallsOf(_) => format!("No such call started {when}."),
        }
    }

    /// Although something has been recorded.
    fn at_no_time(&self) -> [String; 2] {
        match self {
            Self::Sessions | Self::SessionsAndWork => nothing_recorded(),
            Self::ToolCalls => ["No tool was called", "No tool call has been recorded."].map(str::to_owned),
            Self::CallsOf(name) => [
                format!("{name} wasn't called"),
                "No such call has been recorded.".to_owned(),
            ],
        }
    }
}

fn nothing_recorded() -> [String; 2] {
    [
        "No session has been recorded",
        "The status at the foot of the navigation says what Lustrum reads.",
    ]
    .map(str::to_owned)
}

/// Whether there can still be more than any answer has.
pub fn is_history_importing(data: &Data, cx: &App) -> bool {
    match data.status.read(cx).content(cx) {
        Content::Value { value, .. } => import_words(value).is_some(),
        Content::Nothing { .. } | Content::Failed(_) => false,
    }
}

/// Takes the place of what a page shows if the filter lets nothing through. It says what holds, and offers to drop it.
///
/// `asked` is the filter that the empty answer was given to, which the one that holds by now need not be.
/// `has_history` is whether that answer had a period, without which nothing has been recorded at all.
pub fn nothing_passes(data: &Data, asked: &Filter, lacking: Lacking, has_history: bool, cx: &App) -> AnyElement {
    let chosen = conditions_of(asked);
    let sources = source_names(data, cx);
    let names = Names {
        projects: data.project_names.read(cx),
        sources: &sources,
        options: None,
    };
    let conditions: Vec<String> = Condition::ALL
        .into_iter()
        .filter_map(|condition| {
            let values: Vec<String> = condition
                .named(&chosen, &names)
                .into_iter()
                .map(|named| named.label)
                .collect();
            (!values.is_empty()).then(|| format!("{}: {}", condition.label(), values_in_words(&values)))
        })
        .collect();
    let is_importing = is_history_importing(data, cx);
    let range = range_words(asked.dates);
    let is_one_day = asked.dates.first.is_some() && asked.dates.first == asked.dates.last;
    let is_narrowed = !conditions.is_empty();
    let [title, text] = if is_importing && (!is_narrowed || !has_history) {
        ["Nothing has arrived yet", STILL_IMPORTED].map(str::to_owned)
    } else if !has_history {
        nothing_recorded()
    } else if is_narrowed {
        let unlisted = if lacking == Lacking::Sessions && !asked.hours.is_empty() {
            " A session that only went on working then, for example on a long command, isn't listed."
        } else {
            ""
        };
        [
            lacking.passes_no_filter(),
            format!("{range}. {}.{unlisted}", conditions.join(". ")),
        ]
    } else if asked.dates.first.is_none() {
        lacking.at_no_time()
    } else {
        let when = if is_one_day { "on" } else { "from" };
        [
            lacking.in_these_dates(),
            lacking.what_would_count(&format!("{when} {range}")),
        ]
    };
    let today = data.filter.read(cx).today();
    let usual = Dates::default();
    let covers_the_usual = today.is_some_and(|today| {
        let Dates::LastDays(days) = usual else {
            return false;
        };
        let start = today.saturating_sub(i64::from(days.saturating_sub(1)).days());
        asked.dates.first.is_none_or(|first| first <= start) && asked.dates.last.is_none_or(|last| last >= today)
    });
    // The smaller step is the quicker one to answer.
    let wider = if !covers_the_usual {
        Some(("last-30-days", "Show the last 30 days", usual))
    } else {
        asked.dates.first.map(|_| ("all-time", "Show all time", Dates::AllTime))
    };
    let widen = wider.filter(|_| has_history).map(|(id, label, dates)| {
        let filter = data.filter.clone();
        Button::new(id, label, move |_, _, cx| {
            filter.update(cx, |filter, cx| {
                filter.change(|chosen| chosen.dates = dates, cx);
            });
        })
    });
    let clear = (has_history && is_narrowed).then(|| {
        let filter = data.filter.clone();
        Button::new("clear-filters", "Clear filters", move |_, _, cx| {
            filter.update(cx, |filter, cx| {
                filter.change(Condition::clear_all, cx);
            });
        })
    });
    Message::new(lacking.icon(), title, text)
        .children(widen)
        .children(clear)
        .into_any_element()
}

/// Without the dates, which a filter has as days and not as they were chosen.
fn conditions_of(filter: &Filter) -> Chosen {
    Chosen {
        dates: Dates::default(),
        projects: filter.projects.clone(),
        models: filter.models.clone(),
        sources: filter.sources.clone(),
        branches: filter.branches.clone(),
        worktrees: filter.worktrees.clone(),
        weekdays: filter.weekdays.clone(),
        hours: filter.hours.clone(),
        threads: filter.threads.clone(),
    }
}
