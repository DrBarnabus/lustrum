//! Back and Forward, in words and as buttons.

use gpui_kit::{App, ClickEvent, SharedString, Window};

use crate::{
    data::{Data, Dates},
    filter_bar::{Condition, Names, dates_words, values_in_words},
    navigation::{KEY_CONTEXT, Page, Step, StepBack, StepForward, Way},
    ui::{Button, Icon},
};

pub fn button(
    way: Way,
    data: &Data,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Button {
    let step = data.navigation.read(cx).next_step(way);
    let (id, icon, word) = match way {
        Way::Back => ("step-back", Icon::StepBack, "Back"),
        Way::Forward => ("step-forward", Icon::StepForward, "Forward"),
    };
    let name = match step {
        Some(step) => format!("{word} to {}", name_of(step, data, cx)),
        None => word.to_owned(),
    };
    let button = Button::with_icon_only(id, icon, name, on_click)
        .in_title_bar()
        .disabled(step.is_none())
        .shortcut_context(KEY_CONTEXT);
    match way {
        Way::Back => button.shortcut_of(StepBack),
        Way::Forward => button.shortcut_of(StepForward),
    }
}

fn name_of(step: &Step, data: &Data, cx: &App) -> SharedString {
    if let Some(session) = &step.session {
        return session.title.clone().unwrap_or_else(|| "a session".into());
    }
    let present = data.filter.read(cx).chosen();
    let chosen = step.filter.as_ref().unwrap_or(present);
    let names = Names {
        projects: data.project_names.read(cx),
        ..Names::default()
    };
    let projects = Condition::Project.named(chosen, &names);
    let projects: Vec<_> = projects.into_iter().map(|project| project.label).collect();
    // What runs now has no dates.
    let dates = (step.page != Page::Live).then(|| within_a_sentence(chosen.dates));
    let parts = [
        Some(step.page.name().to_string()),
        dates,
        Some(values_in_words(&projects)),
    ];
    let parts: Vec<_> = parts.into_iter().flatten().filter(|part| !part.is_empty()).collect();
    parts.join(", ").into()
}

fn within_a_sentence(dates: Dates) -> String {
    let words = dates_words(dates);
    match dates {
        Dates::Between { .. } => words.to_string(),
        Dates::LastDays(_) | Dates::AllTime => words.to_lowercase(),
    }
}
