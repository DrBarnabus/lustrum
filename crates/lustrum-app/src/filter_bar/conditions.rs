//! The conditions of the filter in words, and what can be chosen for each.

use std::collections::BTreeMap;

use lustrum_format::{branch_name, one_line};
use lustrum_model::{FilterOptions, Project, ProjectKey, ThreadKind, Weekday};

use crate::{data::Chosen, navigation::Page};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Condition {
    Project,
    Model,
    Branch,
    Worktree,
    Source,
    Weekday,
    Hour,
    SubagentType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Project(Option<ProjectKey>),
    Model(Option<String>),
    Branch(Option<String>),
    Worktree(Option<String>),
    Source(String),
    Weekday(Weekday),
    Hour(lustrum_model::Hour),
    Thread(ThreadKind),
}

impl Value {
    pub fn id(&self) -> String {
        format!("{self:?}")
    }

    /// Where it stands among others of its kind. Those of most kinds have no order of their own.
    pub fn order(&self) -> u8 {
        match self {
            Self::Weekday(weekday) => *weekday as u8,
            Self::Hour(hour) => u8::from(*hour),
            _ => 0,
        }
    }

    pub fn is_code(&self) -> bool {
        matches!(self, Self::Model(Some(_)) | Self::Branch(Some(_)))
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Names<'a> {
    pub projects: &'a [Project],
    pub options: Option<&'a FilterOptions>,
    pub sources: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub value: Value,
    pub label: String,
    pub detail: Option<String>,
}

impl Condition {
    pub const ALL: [Self; 8] = [
        Self::Project,
        Self::Model,
        Self::Branch,
        Self::Worktree,
        Self::Source,
        Self::Weekday,
        Self::Hour,
        Self::SubagentType,
    ];

    /// Those that a page has a use for. The others stay chosen for the other pages.
    pub fn of(page: Page) -> &'static [Self] {
        match page {
            Page::Live => &[Self::Project, Self::Source],
            Page::Overview | Page::Sessions | Page::Tools | Page::Efficiency => &Self::ALL,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::Model => "Model",
            Self::Branch => "Branch",
            Self::Worktree => "Worktree",
            Self::Source => "Source",
            Self::Weekday => "Weekday",
            Self::Hour => "Hour",
            Self::SubagentType => "Subagent type",
        }
    }

    pub fn find(self) -> &'static str {
        match self {
            Self::Project => "Find a project",
            Self::Model => "Find a model",
            Self::Branch => "Find a branch",
            Self::Worktree => "Find a worktree",
            Self::Source => "Find a source",
            Self::Weekday => "Find a weekday",
            Self::Hour => "Find an hour",
            Self::SubagentType => "Find a subagent type",
        }
    }

    pub fn chosen(self, chosen: &Chosen) -> Vec<Value> {
        fn each<T: Clone>(values: &[T], value: fn(T) -> Value) -> Vec<Value> {
            values.iter().cloned().map(value).collect()
        }
        match self {
            Self::Project => each(&chosen.projects, Value::Project),
            Self::Model => each(&chosen.models, Value::Model),
            Self::Branch => each(&chosen.branches, Value::Branch),
            Self::Worktree => each(&chosen.worktrees, Value::Worktree),
            Self::Source => each(&chosen.sources, Value::Source),
            Self::Weekday => each(&chosen.weekdays, Value::Weekday),
            Self::Hour => each(&chosen.hours, Value::Hour),
            Self::SubagentType => each(&chosen.threads, Value::Thread),
        }
    }

    pub fn clear(self, chosen: &mut Chosen) {
        match self {
            Self::Project => chosen.projects.clear(),
            Self::Model => chosen.models.clear(),
            Self::Branch => chosen.branches.clear(),
            Self::Worktree => chosen.worktrees.clear(),
            Self::Source => chosen.sources.clear(),
            Self::Weekday => chosen.weekdays.clear(),
            Self::Hour => chosen.hours.clear(),
            Self::SubagentType => chosen.threads.clear(),
        }
    }

    pub fn clear_all(chosen: &mut Chosen) {
        for condition in Self::ALL {
            condition.clear(chosen);
        }
    }

    /// Names for the values that are chosen, weekdays and hours in their own order.
    pub fn named(self, chosen: &Chosen, names: &Names) -> Vec<Named> {
        let mut values = self.chosen(chosen);
        values.sort_by_key(Value::order);
        // Only a project's name depends on the others.
        let known = match self {
            Self::Project => self.known(names),
            _ => Vec::new(),
        };
        values.iter().map(|value| name_of(value, &known)).collect()
    }

    pub fn known(self, names: &Names) -> Vec<Named> {
        let named = |value, label: &str, detail: Option<String>| Named {
            value,
            label: one_line(label).into_owned(),
            detail: detail.map(|detail| one_line(&detail).into_owned()),
        };
        let options = names.options;
        match self {
            Self::Project => projects(names.projects),
            Self::Model => options
                .iter()
                .flat_map(|options| &options.models)
                .map(|model| named(Value::Model(Some(model.clone())), model, None))
                .collect(),
            Self::Branch => options
                .iter()
                .flat_map(|options| &options.branches)
                .map(|branch| named(Value::Branch(Some(branch.clone())), branch_name(branch), None))
                .collect(),
            Self::Worktree => {
                let mut paths: Vec<&String> = options
                    .iter()
                    .flat_map(|options| &options.worktrees)
                    .map(|worktree| &worktree.path)
                    .collect();
                // A filter for a path matches it on every host.
                paths.dedup();
                let worktree = |path: &String| {
                    let value = Value::Worktree(Some(path.clone()));
                    named(value, last_part(path), Some(path.clone()))
                };
                paths.into_iter().map(worktree).collect()
            }
            Self::Source => names
                .sources
                .iter()
                .map(|source| named(Value::Source(source.clone()), source, None))
                .collect(),
            Self::Weekday | Self::Hour | Self::SubagentType => Vec::new(),
        }
    }
}

fn projects(projects: &[Project]) -> Vec<Named> {
    let mut of_name: BTreeMap<&str, usize> = BTreeMap::new();
    for project in projects {
        *of_name.entry(&project.display_name).or_default() += 1;
    }
    let mut named: Vec<Named> = projects
        .iter()
        .map(|project| {
            let detail = (of_name
                .get(project.display_name.as_str())
                .is_some_and(|count| *count > 1))
            .then(|| match &project.host {
                Some(host) => format!("{} on {host}", project.root_path),
                None => project.root_path.clone(),
            })
            .map(|detail| one_line(&detail).into_owned());
            let key = ProjectKey {
                root_path: project.root_path.clone(),
                host: project.host.clone(),
            };
            Named {
                value: Value::Project(Some(key)),
                label: one_line(&project.display_name).into_owned(),
                detail,
            }
        })
        .collect();
    named.sort_by_cached_key(|named| (named.label.to_lowercase(), named.detail.clone()));
    named
}

pub fn name_of(value: &Value, known: &[Named]) -> Named {
    if let Some(named) = known.iter().find(|named| named.value == *value) {
        return named.clone();
    }
    let (label, detail) = match value {
        Value::Project(Some(project)) => (last_part(&project.root_path).to_owned(), None),
        Value::Project(None) => ("Project not known".to_owned(), None),
        Value::Model(model) => (model.clone().unwrap_or_else(|| "Model not known".to_owned()), None),
        Value::Branch(Some(branch)) => (branch_name(branch).to_owned(), None),
        Value::Branch(None) => ("Branch not known".to_owned(), None),
        Value::Worktree(Some(path)) => (last_part(path).to_owned(), Some(path.clone())),
        Value::Worktree(None) => ("Worktree not known".to_owned(), None),
        Value::Source(source) => (source.clone(), None),
        Value::Weekday(weekday) => (weekday_name(*weekday).to_owned(), None),
        Value::Hour(hour) => {
            let from = u8::from(*hour);
            (format!("{from:02}:00 to {:02}:00", (from + 1) % 24), None)
        }
        Value::Thread(ThreadKind::MainThread) => ("Main thread".to_owned(), None),
        Value::Thread(ThreadKind::SubagentType(kind)) => {
            (kind.clone().unwrap_or_else(|| "Type not known".to_owned()), None)
        }
    };
    Named {
        value: value.clone(),
        label: one_line(&label).into_owned(),
        detail: detail.map(|detail| one_line(&detail).into_owned()),
    }
}

fn weekday_name(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

fn last_part(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    if name.is_empty() { path } else { name }
}
