//! What each project or branch, each model and each type of subagent has of the numbers.

use std::rc::Rc;

use gpui_kit::{App, Hsla, Pixels, ScrollHandle, SharedString, px};
use lustrum_format::{count, exact_count, money, percentage};
use lustrum_model::{BreakdownRow, Cost, Overview, StackBy};

use crate::{
    charts::{names_of, sum_of},
    data::{AskOverview, Slice},
    data_colours::ColourPlaces,
    ui::{ActiveColours, Column, Row, Table, Tone, drawing::data_colour},
    wording::{cost, exact_cost},
};

/// As many as there are colours. One more has a row of its own as well, instead of a row that would stand only for it.
const MOST_BEFORE_THE_REST: usize = 7;
const COST_WIDTH: Pixels = px(78.);
const TOKENS_WIDTH: Pixels = px(64.);
const EDGE: Pixels = px(6.);

pub type OnClick = Rc<dyn Fn(&Slice, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Project,
    Branch,
    Model,
    SubagentType,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::Branch => "Branch",
            Self::Model => "Model",
            Self::SubagentType => "Subagent type",
        }
    }

    fn several(self) -> &'static str {
        match self {
            Self::Project => "projects",
            Self::Branch => "branches",
            Self::Model => "models",
            Self::SubagentType => "types",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Breakdown {
    kind: Kind,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub name: SharedString,
    pub cost: SharedString,
    pub tokens: SharedString,
    pub colour: Colour,
    /// Of the longest bar, from 0 to 1. `None` without a known cost.
    pub length: Option<f32>,
    pub slice: Slice,
    /// What the row is, whatever its numbers are.
    id: SharedString,
    details: Vec<(SharedString, SharedString)>,
    has_price: bool,
    is_rest: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colour {
    /// Says how much, and not which.
    Slate,
    /// That of the same place among the colours of data, as in the chart, or that of all others.
    OfData(Option<usize>),
}

impl Colour {
    fn shown(self, cx: &App) -> Hsla {
        let colours = cx.colours();
        match self {
            Self::Slate => colours.slate,
            Self::OfData(place) => data_colour(place, colours),
        }
    }
}

impl Breakdown {
    pub fn all(question: &AskOverview, overview: &Overview, places: &ColourPlaces) -> [Self; 3] {
        // The service answers with branches for exactly one project.
        let of_projects = if question.filter.projects.len() == 1 {
            Kind::Branch
        } else {
            Kind::Project
        };
        let total = overview.totals.usage.cost;
        [
            (of_projects, &overview.by_project),
            (Kind::Model, &overview.by_model),
            (Kind::SubagentType, &overview.by_subagent),
        ]
        .map(|(kind, rows)| {
            let is_stacked = match kind {
                Kind::Project => question.stack_by == StackBy::Project,
                Kind::Model => question.stack_by == StackBy::Model,
                Kind::Branch | Kind::SubagentType => false,
            };
            Self::new(kind, rows, total, is_stacked.then_some(places))
        })
    }

    fn new(kind: Kind, rows: &[BreakdownRow], total: Cost, places: Option<&ColourPlaces>) -> Self {
        let names = names_of(rows.iter().map(|row| &row.group));
        let rows: Vec<_> = rows.iter().zip(names).collect();
        let has_colour = |row: &BreakdownRow| places.is_some_and(|places| places.of(&row.group).is_some());
        let mut free = if rows.len() <= MOST_BEFORE_THE_REST + 1 {
            rows.len()
        } else {
            let coloured = rows.iter().filter(|(row, _)| has_colour(row)).count();
            MOST_BEFORE_THE_REST.saturating_sub(coloured)
        };
        // Whoever has a colour in the chart has a row, even after somebody else has cost more.
        let (own, rest): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(row, _)| {
            has_colour(row) || {
                let is_free = free > 0;
                free = free.saturating_sub(1);
                is_free
            }
        });
        let mut lines: Vec<_> = own
            .into_iter()
            .map(|(row, name)| {
                let id = format!("{:?}", row.group);
                let place = places.map(|places| places.of(&row.group));
                let mut line = Line::new(id, name, row.usage.cost, row.usage.tokens.total(), total);
                line.colour = place.map_or(Colour::Slate, Colour::OfData);
                line.slice = Slice::of([&row.group]);
                line.details.push(("Sessions".into(), exact_count(row.sessions).into()));
                line
            })
            .collect();
        if !rest.is_empty() {
            let costs: Vec<_> = rest.iter().map(|(row, _)| row.usage.cost).collect();
            let tokens = rest
                .iter()
                .map(|(row, _)| row.usage.tokens.total())
                .fold(0, u64::saturating_add);
            let name = format!("{} more {}", exact_count(rest.len() as u64), kind.several());
            let mut line = Line::new("rest".to_owned(), name, sum_of(&costs), tokens, total);
            line.colour = places.map_or(Colour::Slate, |_| Colour::OfData(None));
            line.slice = Slice::of(rest.iter().map(|(row, _)| &row.group));
            line.is_rest = true;
            lines.push(line);
        }
        let known = |line: &Line| line.length.unwrap_or(0.);
        let longest = lines.iter().map(known).fold(0., f32::max);
        for line in &mut lines {
            line.length = line.length.filter(|_| longest > 0.).map(|length| length / longest);
        }
        Self { kind, lines }
    }

    pub fn table(&self, scroll: &ScrollHandle, on_click: &OnClick, cx: &App) -> Table {
        let columns = [
            Column::text(self.kind.title()),
            Column::bar(),
            Column::number("Cost", COST_WIDTH),
            Column::number("Tokens", TOKENS_WIDTH),
        ];
        let rows: Vec<_> = self
            .lines
            .iter()
            .map(|line| {
                let (on_click, slice) = (on_click.clone(), line.slice.clone());
                line.row(cx).on_click(move |_, _, cx| on_click(&slice, cx))
            })
            .collect();
        // Branches take the place of projects, so the focus stays within the table.
        let (id, name) = match self.kind {
            Kind::Project => ("by-project", "By project"),
            Kind::Branch => ("by-project", "By branch"),
            Kind::Model => ("by-model", "By model"),
            Kind::SubagentType => ("by-subagent", "By subagent type"),
        };
        Table::new(id, name, columns, scroll)
            .edge(EDGE)
            .code_names(matches!(self.kind, Kind::Branch | Kind::Model))
            .rows(rows)
    }
}

impl Line {
    fn new(id: String, name: String, spent: Cost, tokens: u64, total: Cost) -> Self {
        let share = spent.nanodollars.zip(total.nanodollars.filter(|total| *total > 0));
        let share = share.map(|(cost, total)| cost as f64 / total as f64);
        let mut details = vec![("Cost".into(), exact_cost(spent).into())];
        if share.is_some() {
            details.push(("Share of the cost".into(), percentage(share).into()));
        }
        details.push(("Tokens".into(), exact_count(tokens).into()));
        Self {
            id: id.into(),
            name: name.into(),
            cost: cost(spent, money).into(),
            tokens: count(tokens).into(),
            colour: Colour::Slate,
            length: share.filter(|share| *share > 0.).map(|share| share as f32),
            slice: Slice::default(),
            details,
            has_price: spent.nanodollars.is_some(),
            is_rest: false,
        }
    }

    fn row(&self, cx: &App) -> Row {
        let cells = [
            (self.name.clone(), if self.is_rest { Tone::Quiet } else { Tone::Plain }),
            (
                self.cost.clone(),
                if self.has_price { Tone::Plain } else { Tone::Quiet },
            ),
            (self.tokens.clone(), Tone::Quiet),
        ];
        let colour = self.colour.shown(cx);
        let mut row = Row::new(self.id.clone(), cells).details(self.details.clone());
        let has_square = match self.colour {
            Colour::Slate => false,
            Colour::OfData(Some(_)) => true,
            Colour::OfData(None) => self.is_rest,
        };
        if has_square && self.length.is_some() {
            row = row.square(colour);
        }
        if let Some(length) = self.length {
            row = row.bar(length, colour);
        }
        let shown_only_on_hover = self
            .details
            .iter()
            .filter(|(label, _)| label != "Cost" && label != "Tokens");
        shown_only_on_hover.fold(row, |row, (label, value)| row.spoken(format!("{label}: {value}")))
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{Group, Tokens, Usage};

    use super::*;

    const CENT: u64 = 10_000_000;

    fn row(group: Group, cents: Option<u64>, unpriced_tokens: u64) -> BreakdownRow {
        BreakdownRow {
            group,
            usage: Usage {
                cost: Cost {
                    nanodollars: cents.map(|cents| cents * CENT),
                    unpriced_tokens,
                },
                tokens: Tokens {
                    input: 1000,
                    ..Tokens::default()
                },
            },
            sessions: 1,
        }
    }

    fn model(name: &str) -> Group {
        Group::Model(Some(name.to_owned()))
    }

    fn of_models(rows: &[BreakdownRow], places: Option<&ColourPlaces>) -> Vec<Line> {
        let costs: Vec<_> = rows.iter().map(|row| row.usage.cost).collect();
        Breakdown::new(Kind::Model, rows, sum_of(&costs), places).lines
    }

    #[test]
    fn bars_are_measured_by_the_longest_and_shares_by_the_total() {
        let rows = [row(model("a"), Some(60), 0), row(model("b"), Some(30), 0)];
        let lines = of_models(&rows, None);
        let lengths: Vec<_> = lines.iter().map(|line| line.length).collect();
        assert_eq!(lengths, [Some(1.), Some(0.5)]);
        assert!(lines[0].details.contains(&("Share of the cost".into(), "66.7%".into())));
        assert!(lines.iter().all(|line| line.colour == Colour::Slate));
    }

    #[test]
    fn a_row_without_a_price_has_no_bar_and_one_with_a_part_says_at_least() {
        let rows = [row(model("a"), Some(60), 5), row(Group::Model(None), None, 1000)];
        let lines = of_models(&rows, None);
        assert_eq!((lines[0].cost.as_ref(), lines[0].length), ("≥ $0.60", Some(1.)));
        assert_eq!((lines[1].cost.as_ref(), lines[1].length), ("No price", None));
        assert_eq!(lines[1].slice, Slice::of([&Group::Model(None)]));
    }

    #[test]
    fn without_any_cost_there_are_no_bars() {
        let lines = of_models(&[row(model("a"), Some(0), 0), row(model("b"), None, 9)], None);
        assert!(lines.iter().all(|line| line.length.is_none()));
    }

    #[test]
    fn the_rest_can_have_the_longest_bar_and_the_colour_of_all_others() {
        let rows: Vec<_> = (0..12)
            .map(|number| row(model(&number.to_string()), Some(10), 0))
            .collect();
        let mut places = ColourPlaces::default();
        places.renew(rows.iter().map(|row| (row.group.clone(), row.usage.cost)));
        let lines = of_models(&rows, Some(&places));
        let rest = lines.last().unwrap();
        assert_eq!((lines.len(), rest.name.as_ref()), (8, "5 more models"));
        assert_eq!((rest.length, rest.colour), (Some(1.), Colour::OfData(None)));
        assert!((lines[0].length.unwrap() - 0.2).abs() < 0.001);
        assert_eq!(rest.slice, Slice::of(rows[7..].iter().map(|row| &row.group)));
    }

    #[test]
    fn whoever_has_a_colour_in_the_chart_keeps_a_row_of_its_own() {
        let of = |names: &[&str]| {
            let costs = (1..).map(|cost| 100 - cost);
            let rows = names
                .iter()
                .zip(costs)
                .map(|(name, cost)| row(model(name), Some(cost), 0));
            rows.collect::<Vec<_>>()
        };
        let renew = |places: &mut ColourPlaces, rows: &[BreakdownRow]| {
            places.renew(rows.iter().map(|row| (row.group.clone(), row.usage.cost)));
        };
        let names = |lines: &[Line]| lines.iter().map(|line| line.name.to_string()).collect::<Vec<_>>();
        let mut places = ColourPlaces::default();
        renew(&mut places, &of(&["a", "b", "c", "d", "e", "f", "g"]));

        let rows = of(&["new", "a", "b", "c", "d", "e", "f", "newer", "g"]);
        renew(&mut places, &rows);
        let lines = of_models(&rows, Some(&places));
        assert_eq!(names(&lines), ["a", "b", "c", "d", "e", "f", "g", "2 more models"]);
        assert_eq!(lines[7].slice, Slice::of([&model("new"), &model("newer")]));
        assert_eq!(
            names(&of_models(&rows, None)),
            ["new", "a", "b", "c", "d", "e", "f", "2 more models"]
        );
    }

    #[test]
    fn eight_rows_are_all_shown_also_without_a_colour_and_nine_are_not() {
        let priced = ["a", "b", "c", "d", "e", "f"].map(|name| row(model(name), Some(10), 0));
        let unpriced = ["x", "y", "z"].map(|name| row(model(name), None, 5000));
        let rows = [&priced[..], &unpriced[..]].concat();
        let mut places = ColourPlaces::default();
        places.renew(rows.iter().map(|row| (row.group.clone(), row.usage.cost)));
        let names = |rows: &[BreakdownRow]| {
            let lines = of_models(rows, Some(&places)).into_iter();
            lines.map(|line| line.name.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(names(&rows[..8]), ["a", "b", "c", "d", "e", "f", "x", "y"]);
        assert_eq!(names(&rows), ["a", "b", "c", "d", "e", "f", "x", "2 more models"]);

        let without_price = ["a", "b", "c", "d", "e", "f", "g", "h", "i"].map(|name| row(model(name), None, 5000));
        assert_eq!(
            names(&without_price),
            ["a", "b", "c", "d", "e", "f", "g", "2 more models"]
        );
    }

    #[test]
    fn branches_name_their_project_once() {
        let branch = |name: &str| Group::Branch {
            project: Some(lustrum_model::Project {
                root_path: "/home/sam/pears".to_owned(),
                host: None,
                display_name: "pears".to_owned(),
            }),
            branch: Some(name.to_owned()),
        };
        let slice = Slice::of([&branch("main"), &branch("fix")]);
        assert_eq!((slice.projects.len(), slice.branches.len()), (1, 2));
    }

    #[test]
    fn only_what_the_chart_is_stacked_by_is_coloured() {
        let overview = Overview {
            by_model: vec![row(model("a"), Some(10), 0)],
            by_project: vec![row(Group::Project(None), Some(10), 0)],
            ..crate::charts::testing::overview()
        };
        let mut places = ColourPlaces::default();
        let rows = overview.by_model.iter().chain(&overview.by_project);
        places.renew(rows.map(|row| (row.group.clone(), row.usage.cost)));
        let is_coloured = |stack_by| {
            let question = AskOverview {
                filter: lustrum_model::Filter::new("Europe/London", lustrum_model::DateRange::default()),
                stack_by,
            };
            let [projects, models, _] = Breakdown::all(&question, &overview, &places);
            [projects, models].map(|breakdown| breakdown.lines[0].colour != Colour::Slate)
        };
        assert_eq!(is_coloured(StackBy::Project), [true, false]);
        assert_eq!(is_coloured(StackBy::Model), [false, true]);
    }
}
