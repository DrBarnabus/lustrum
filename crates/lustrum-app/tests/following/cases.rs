//! What is followed, and what has to be behind it.

use gpui_kit::{ElementId, test::ElementSnapshot};
use lustrum_app::data::{Chosen, Dates};
use lustrum_model::StackBy;

use crate::{
    app::name,
    history::{Said, project_key},
};

/// Those that are running go on until now, so that a call is only wide enough to click in a session of today.
pub const WAITING: &str = "small-9";
pub const BUSY: &str = "small-8";

pub const COST: &str = "cost-over-time";
const ACTIVITY: &str = "activity-by-hour";
const AT_ONCE: &str = "sessions-at-once";

pub struct Case {
    pub from: From,
    pub number: Number,
    /// What has been chosen before, instead of the last 30 days.
    pub chosen: fn(&mut Chosen),
    pub stack_by: StackBy,
    /// What the filter has to let through afterwards.
    pub belongs: fn(&Said) -> bool,
    /// What the number consists of, if the filter can't tell that from the rest.
    pub counts: fn(&Said) -> bool,
    pub ends_at: End,
}

/// Where a number is, and how its name begins.
#[derive(Clone, Copy)]
pub enum From {
    Headline(&'static str),
    Legend(&'static str),
    /// Of the table with this ID.
    Row(&'static str, &'static str),
    /// Of the chart with this ID. The keyboard goes to the last mark first, and then on with this key.
    Mark(&'static str, &'static str, &'static str),
    /// Of the last bar in the chart of costs.
    PartOfBar(&'static str),
    /// The name of a session at the foot of the page.
    Running(&'static str),
    /// The card of a session on the page that "Show all" leads to, and from there the button beside it.
    Card(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Number {
    Cost,
    Tokens,
    /// Added up by hand, in the words of the page.
    ActiveTime(&'static str),
    Sessions,
    CacheHitRate,
    /// Counted by hand.
    AtOnce(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    ToolCall,
    /// Nobody called a tool.
    Session,
    /// Somebody went on working, but no message started.
    EmptyList,
}

impl From {
    /// Whether the element is one of those that this stands for. Only the headline numbers are each of a kind of their own.
    pub fn stands_for(self, element: &ElementSnapshot) -> bool {
        let is_in = |id: &str| element.path().contains(&ElementId::from(id.to_owned()));
        match self {
            Self::Headline(start) => is_in("Headline numbers") && name(element).starts_with(start),
            Self::Legend(_) => is_in("cost-legend"),
            Self::Row(table, _) => is_in(table),
            Self::Mark(chart, ..) => is_in(chart),
            Self::PartOfBar(_) => is_in(COST),
            Self::Running(_) | Self::Card(_) => is_in("running"),
        }
    }
}

impl From {
    pub fn words(&self) -> String {
        match *self {
            Self::Headline(start) => format!("headline {start}"),
            Self::Legend(start) => format!("legend {start}"),
            Self::Row(table, start) => format!("{table} row {start}"),
            Self::Mark(chart, _, start) => format!("{chart} mark {start}"),
            Self::PartOfBar(start) => format!("part of bar {start}"),
            Self::Running(start) => format!("running {start}"),
            Self::Card(start) => format!("card {start}"),
        }
    }
}

impl Case {
    fn new(from: From, belongs: fn(&Said) -> bool) -> Self {
        Self {
            from,
            number: Number::Cost,
            chosen: |_| {},
            stack_by: StackBy::Model,
            belongs,
            counts: belongs,
            ends_at: End::ToolCall,
        }
    }

    fn of(self, number: Number) -> Self {
        Self { number, ..self }
    }

    fn under(self, chosen: fn(&mut Chosen)) -> Self {
        Self { chosen, ..self }
    }

    fn ending_at(self, ends_at: End) -> Self {
        Self { ends_at, ..self }
    }
}

fn in_period(said: &Said) -> bool {
    said.local().date() >= "2026-11-30".parse().unwrap()
}

fn is_of_model(said: &Said, models: &[&str]) -> bool {
    said.model.as_deref().is_some_and(|model| models.contains(&model))
}

fn is_in_project(said: &Said, project: &str) -> bool {
    said.project.as_deref() == Some(project)
}

fn is_of_type(said: &Said, types: &[&str]) -> bool {
    let subagent = said.subagent.as_ref().and_then(Option::as_deref);
    subagent.is_some_and(|kind| types.contains(&kind))
}

fn on(day: &str) -> Dates {
    let day = day.parse().unwrap();
    Dates::Between { first: day, last: day }
}

fn is_of_tidewater(said: &Said) -> bool {
    in_period(said) && is_in_project(said, "tidewater")
}

fn is_of_boxing_day(said: &Said) -> bool {
    said.is_on("2026-12-26")
}

fn in_tidewater(chosen: &mut Chosen) {
    chosen.projects = vec![Some(project_key("tidewater"))];
}

/// Not everything that happened then is known or has a price.
fn on_boxing_day(chosen: &mut Chosen) {
    chosen.dates = on("2026-12-26");
}

pub fn headline_numbers() -> Vec<Case> {
    let headline = |start| Case::new(From::Headline(start), in_period);
    vec![
        headline("Cost"),
        headline("Tokens").of(Number::Tokens),
        headline("Active time").of(Number::ActiveTime("3h 37m 30.000s")),
        headline("Sessions").of(Number::Sessions),
        headline("Cache hit rate").of(Number::CacheHitRate),
    ]
}

pub fn costs() -> Vec<Case> {
    vec![
        Case::new(From::Mark(COST, "left", "Monday 28 December, "), |said| {
            said.is_on("2026-12-28")
        }),
        Case::new(From::PartOfBar("Tuesday 29 December so far, model-2, "), |said| {
            said.is_on("2026-12-29") && is_of_model(said, &["model-2"])
        }),
        Case::new(From::PartOfBar("Tuesday 29 December so far, 2 others, "), |said| {
            said.is_on("2026-12-29") && is_of_model(said, &["model-8", "model-9"])
        }),
        Case::new(From::Legend("model-3, "), |said| {
            in_period(said) && is_of_model(said, &["model-3"])
        }),
        Case::new(From::Legend("2 others, "), |said| {
            in_period(said) && is_of_model(said, &["model-8", "model-9"])
        }),
        Case {
            stack_by: StackBy::Project,
            ..Case::new(From::Legend("lantern, "), |said| {
                in_period(said) && is_in_project(said, "lantern")
            })
        },
    ]
}

pub fn activity() -> Vec<Case> {
    vec![
        Case::new(From::Mark(ACTIVITY, "left", "Sundays, 23:00 to 00:00, "), |said| {
            said.is_on("2026-12-27") && said.local().hour() == 23
        })
        .of(Number::ActiveTime("1m 10s")),
        Case::new(From::Mark(AT_ONCE, "left", "Wednesday 23 December, "), |said| {
            said.is_on("2026-12-23")
        })
        .of(Number::AtOnce(2)),
        Case::new(From::Mark(AT_ONCE, "left", "Tuesday 29 December so far, "), |said| {
            said.is_on("2026-12-29")
        })
        .of(Number::AtOnce(1)),
    ]
}

pub fn breakdowns() -> Vec<Case> {
    vec![
        Case::new(From::Row("by-project", "lantern. "), |said| {
            in_period(said) && is_in_project(said, "lantern")
        }),
        Case::new(From::Row("by-model", "4 more models. "), |said| {
            in_period(said) && (!said.has_price() || is_of_model(said, &["model-8", "model-9"]))
        }),
        Case::new(From::Row("by-subagent", "Main thread. "), |said| {
            in_period(said) && said.subagent.is_none()
        }),
        Case::new(From::Row("by-subagent", "type-2. "), |said| {
            in_period(said) && is_of_type(said, &["type-2"])
        }),
        Case::new(From::Row("by-subagent", "4 more types. "), |said| {
            in_period(said) && (said.subagent == Some(None) || is_of_type(said, &["type-7", "type-8", "type-9"]))
        }),
        Case::new(From::Row("by-project", "branch-7. "), |said| {
            is_of_tidewater(said) && said.branch.as_deref() == Some("branch-7")
        })
        .under(in_tidewater),
        Case::new(From::Row("by-project", "3 more branches. "), |said| {
            is_of_tidewater(said) && matches!(said.branch.as_deref(), Some("branch-0" | "branch-1" | "branch-2"))
        })
        .under(in_tidewater),
    ]
}

pub fn not_known() -> Vec<Case> {
    vec![
        Case::new(From::Row("by-project", "Project not known. "), |said| {
            is_of_boxing_day(said) && said.project.is_none()
        })
        .under(on_boxing_day),
        Case::new(From::Row("by-model", "Model not known. "), |said| {
            is_of_boxing_day(said) && said.model.is_none()
        })
        .under(on_boxing_day),
        Case::new(From::Row("by-subagent", "Type not known. "), |said| {
            is_of_boxing_day(said) && said.subagent == Some(None)
        })
        .under(on_boxing_day),
        Case::new(From::Row("by-project", "Branch not known. "), |said| {
            is_of_tidewater(said) && said.branch.is_none()
        })
        .under(in_tidewater),
    ]
}

pub fn edges() -> Vec<Case> {
    vec![
        // The session began on the evening before the period.
        Case::new(From::Mark(COST, "home", "Monday 30 November, "), |said| {
            said.is_on("2026-11-30")
        }),
        // The session went on after midnight.
        Case::new(From::Mark(COST, "left", "Sunday 27 December, "), |said| {
            said.is_on("2026-12-27")
        }),
        // Only a part has a price.
        Case::new(From::Mark(COST, "left", "Saturday 26 December, "), |said| {
            said.is_on("2026-12-26")
        }),
        // Nothing has.
        Case::new(From::Mark(COST, "left", "Thursday 24 December, "), |said| {
            said.is_on("2026-12-24")
        }),
        // More days than there is room for have a bar for each week.
        Case::new(From::Mark(COST, "left", "14 to 20 December, "), |said| {
            ["2026-12-17", "2026-12-18", "2026-12-19", "2026-12-20"]
                .iter()
                .any(|day| said.is_on(day))
        })
        .under(|chosen| {
            chosen.dates = Dates::Between {
                first: "2026-09-01".parse().unwrap(),
                last: "2026-12-29".parse().unwrap(),
            };
        }),
        Case::new(From::Row("by-model", "model-4. "), |said| said.session == "only-talk")
            .under(on_boxing_day)
            .ending_at(End::Session),
        Case::new(
            From::Mark(COST, "left", "Saturday 26 December, 10:00 to 11:00, "),
            |said| is_of_boxing_day(said) && said.local().hour() == 10,
        )
        .under(on_boxing_day),
        // The clocks show this hour twice, and the filter lets both through.
        Case {
            counts: |said| said.session == "before-the-clocks-change",
            ..Case::new(
                From::Mark(COST, "left", "Sunday 25 October, 01:00 to 02:00 BST, "),
                |said| said.is_on("2026-10-25") && said.local().hour() == 1,
            )
            .under(|chosen| chosen.dates = on("2026-10-25"))
        },
        Case::new(
            From::Mark(AT_ONCE, "left", "Tuesday 22 December, 15:00 to 16:00, "),
            |_| false,
        )
        .of(Number::AtOnce(1))
        .under(|chosen| chosen.dates = on("2026-12-22"))
        .ending_at(End::EmptyList),
    ]
}

pub fn running() -> Vec<Case> {
    vec![
        Case::new(From::Running(WAITING), |said| said.session == WAITING),
        Case::new(From::Card(BUSY), |said| said.session == BUSY),
    ]
}
