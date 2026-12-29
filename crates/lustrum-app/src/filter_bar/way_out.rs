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

/// What an empty answer rules out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacking {
    /// One can still have gone on working without starting a message.
    Sessions,
    SessionsAndWork,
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
    let is_importing = match data.status.read(cx).content(cx) {
        Content::Value { value, .. } => import_words(value).is_some(),
        Content::Nothing { .. } | Content::Failed(_) => false,
    };
    let range = range_words(asked.dates);
    let is_one_day = asked.dates.first.is_some() && asked.dates.first == asked.dates.last;
    let is_narrowed = !conditions.is_empty();
    let (title, text) = if is_importing && (!is_narrowed || !has_history) {
        (
            "Nothing has arrived yet",
            "Your history is still being imported.".to_owned(),
        )
    } else if !has_history || (!is_narrowed && asked.dates.first.is_none()) {
        (
            "No session has been recorded",
            "The status at the foot of the navigation says what Lustrum reads.".to_owned(),
        )
    } else if is_narrowed {
        let unlisted = if lacking == Lacking::Sessions && !asked.hours.is_empty() {
            " A session that only went on working then, for example on a long command, isn't listed."
        } else {
            ""
        };
        (
            "No session passes the filters",
            format!("{range}. {}.{unlisted}", conditions.join(". ")),
        )
    } else if is_one_day {
        (
            "No session in these dates",
            format!("No session sent a message on {range}."),
        )
    } else {
        (
            "No session in these dates",
            format!("No session sent a message from {range}."),
        )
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
    Message::new(Icon::Sessions, title, text)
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
