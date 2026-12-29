use gpui_kit::{AnyElement, App, IntoElement, ParentElement};

use super::{
    conditions::{Condition, Names},
    import_words, range_words, source_names, values_in_words,
};
use crate::{
    data::{Content, Data, Dates},
    ui::{Button, Icon, Message},
};

/// Takes the place of what a page shows if the filter lets nothing through. It says what holds, and offers to drop it.
#[cfg_attr(not(test), expect(dead_code))]
pub fn nothing_passes(data: &Data, cx: &App) -> AnyElement {
    let filter = data.filter.read(cx);
    let chosen = filter.chosen();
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
                .named(chosen, &names)
                .into_iter()
                .map(|named| named.label)
                .collect();
            (!values.is_empty()).then(|| format!("{}: {}", condition.label(), values_in_words(&values)))
        })
        .collect();
    let range = filter
        .filter()
        .map(|filter| range_words(filter.dates))
        .unwrap_or_default();
    let is_one_day = filter
        .filter()
        .is_some_and(|filter| filter.dates.first.is_some() && filter.dates.first == filter.dates.last);
    let is_importing = match data.status.read(cx).content(cx) {
        Content::Value { value, .. } => import_words(value).is_some(),
        Content::Nothing { .. } | Content::Failed(_) => false,
    };
    let (title, text) = match (conditions.is_empty(), chosen.dates) {
        (false, _) => (
            "Nothing passes the filter".to_owned(),
            format!("{range}. {}.", conditions.join(". ")),
        ),
        (true, _) if is_importing => (
            "Nothing has arrived yet".to_owned(),
            "Your history is still being imported.".to_owned(),
        ),
        (true, Dates::AllTime) => (
            "Nothing has been recorded".to_owned(),
            "No session has sent a message yet.".to_owned(),
        ),
        (true, _) if is_one_day => (
            format!("Nothing was recorded on {range}"),
            "No session sent a message on that day.".to_owned(),
        ),
        (true, _) => (
            "Nothing was recorded in these dates".to_owned(),
            format!("No session sent a message from {range}."),
        ),
    };
    let last_30_days = (chosen.dates != Dates::default()).then(|| {
        let filter = data.filter.clone();
        Button::new("last-30-days", "Show the last 30 days", move |_, _, cx| {
            filter.update(cx, |filter, cx| {
                filter.change(|chosen| chosen.dates = Dates::default(), cx);
            });
        })
    });
    let remove = (!conditions.is_empty()).then(|| {
        let filter = data.filter.clone();
        Button::new("remove-filters", "Remove the filters", move |_, _, cx| {
            filter.update(cx, |filter, cx| {
                filter.change(Condition::clear_all, cx);
            });
        })
    });
    Message::new(Icon::Calendar, title, text)
        .children(last_30_days)
        .children(remove)
        .into_any_element()
}
