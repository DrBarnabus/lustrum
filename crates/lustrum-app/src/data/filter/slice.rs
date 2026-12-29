use jiff::{
    ToSpan,
    civil::{self, Date},
};
use lustrum_model::{DateRange, Filter, Group, Hour, Period, Project, ProjectKey, ThreadKind, Weekday};

/// What a row or a part of a chart stands for. An empty list is no condition, as in a [`Filter`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Slice {
    pub dates: Option<Period>,
    pub projects: Vec<Option<ProjectKey>>,
    pub models: Vec<Option<String>>,
    pub sources: Vec<String>,
    pub branches: Vec<Option<String>>,
    pub worktrees: Vec<Option<String>>,
    pub weekdays: Vec<Weekday>,
    pub hours: Vec<Hour>,
    pub threads: Vec<ThreadKind>,
}

impl Slice {
    /// Everything that belongs to one of the groups, which are all of one kind.
    pub fn of<'a>(groups: impl IntoIterator<Item = &'a Group>) -> Self {
        let mut slice = Self::default();
        for group in groups {
            match group {
                Group::Project(project) => slice.projects.push(project.as_ref().map(key_of)),
                Group::Branch { project, branch } => {
                    let project = project.as_ref().map(key_of);
                    if !slice.projects.contains(&project) {
                        slice.projects.push(project);
                    }
                    slice.branches.push(branch.clone());
                }
                Group::Model(model) => slice.models.push(model.clone()),
                Group::MainThread => slice.threads.push(ThreadKind::MainThread),
                Group::SubagentType(kind) => slice.threads.push(ThreadKind::SubagentType(kind.clone())),
                Group::Day(_) | Group::Skill(_) => {}
            }
        }
        slice
    }

    /// The filter narrowed to the slice, or `None` if nothing in the slice can pass it.
    pub fn within(&self, filter: &Filter) -> Option<Filter> {
        let mut dates = filter.dates;
        if let Some(Period { first, last }) = self.dates {
            dates.first = Some(dates.first.map_or(first, |earliest| earliest.max(first)));
            dates.last = Some(dates.last.map_or(last, |latest| latest.min(last)));
        }
        let weekdays = common(&filter.weekdays, &self.weekdays)?;
        has_any(dates, &weekdays).then_some(())?;
        Some(Filter {
            time_zone: filter.time_zone.clone(),
            dates,
            projects: common(&filter.projects, &self.projects)?,
            models: common(&filter.models, &self.models)?,
            sources: common(&filter.sources, &self.sources)?,
            branches: common(&filter.branches, &self.branches)?,
            worktrees: common(&filter.worktrees, &self.worktrees)?,
            weekdays,
            hours: common(&filter.hours, &self.hours)?,
            threads: common(&filter.threads, &self.threads)?,
        })
    }
}

fn key_of(project: &Project) -> ProjectKey {
    ProjectKey {
        root_path: project.root_path.clone(),
        host: project.host.clone(),
    }
}

fn has_any(dates: DateRange, weekdays: &[Weekday]) -> bool {
    let DateRange {
        first: Some(first),
        last: Some(last),
    } = dates
    else {
        return true;
    };
    // Every weekday is among the first seven dates.
    let first_dates = (0..7).filter_map(|days| first.checked_add(days.days()).ok());
    first_dates
        .take_while(|date| *date <= last)
        .any(|date| weekdays.is_empty() || weekdays.contains(&weekday_of(date)))
}

fn weekday_of(date: Date) -> Weekday {
    match date.weekday() {
        civil::Weekday::Monday => Weekday::Monday,
        civil::Weekday::Tuesday => Weekday::Tuesday,
        civil::Weekday::Wednesday => Weekday::Wednesday,
        civil::Weekday::Thursday => Weekday::Thursday,
        civil::Weekday::Friday => Weekday::Friday,
        civil::Weekday::Saturday => Weekday::Saturday,
        civil::Weekday::Sunday => Weekday::Sunday,
    }
}

/// `None` if both lists are conditions that nothing can meet together.
fn common<T: Clone + PartialEq>(values: &[T], others: &[T]) -> Option<Vec<T>> {
    if values.is_empty() || others.is_empty() {
        return Some([values, others].concat());
    }
    let common: Vec<_> = values.iter().filter(|value| others.contains(value)).cloned().collect();
    (!common.is_empty()).then_some(common)
}
