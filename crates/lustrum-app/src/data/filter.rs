mod slice;
#[cfg(test)]
mod tests;

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui_kit::{App, Context, EventEmitter, Task};
use jiff::{ToSpan, ZonedDateTime, civil::Date, tz::TimeZone};
use lustrum_model::{DateRange, Filter, Hour, ProjectKey, ThreadKind, Weekday};
use serde::{Deserialize, Serialize};

use super::keeper::{Keeper, KeptFile};
pub use slice::Slice;

const FILE: KeptFile = KeptFile {
    name: "app-filter.json",
    version: 1,
    what: "the filter",
};

/// Tells the time in the time zone of the system. It can read files, so it isn't for the UI thread.
pub type Clock = Arc<dyn Fn() -> ZonedDateTime + Send + Sync>;
/// Finds the folder that the app keeps its files in, if it can have any. It can read files as well.
pub type StateFolder = Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>;

/// How late the app can be to notice that the computer has slept. Another time zone of the system can take 5 minutes
/// longer, because `jiff` keeps the last one for that long.
const LONGEST_WAIT: Duration = Duration::from_mins(1);

/// What a person has chosen to count. All of the conditions must hold, and an empty list is no condition. `None` in a
/// list stands for what isn't known or has none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chosen {
    pub dates: Dates,
    pub projects: Vec<Option<ProjectKey>>,
    pub models: Vec<Option<String>>,
    pub sources: Vec<String>,
    pub branches: Vec<Option<String>>,
    pub worktrees: Vec<Option<String>>,
    pub weekdays: Vec<Weekday>,
    pub hours: Vec<Hour>,
    pub threads: Vec<ThreadKind>,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    filter: Chosen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dates {
    /// This many days, the last of which is today, whenever that is.
    LastDays(u16),
    /// Both included.
    Between {
        first: Date,
        last: Date,
    },
    AllTime,
}

impl Default for Dates {
    fn default() -> Self {
        Self::LastDays(30)
    }
}

impl Chosen {
    fn is_possible(&self) -> bool {
        match self.dates {
            Dates::LastDays(days) => days > 0,
            Dates::Between { first, last } => first <= last,
            Dates::AllTime => true,
        }
    }

    /// Whether both let the same through. The order of a list doesn't matter.
    pub fn means_the_same_as(&self, other: &Self) -> bool {
        self.dates == other.dates
            && has_the_same(&self.projects, &other.projects)
            && has_the_same(&self.models, &other.models)
            && has_the_same(&self.sources, &other.sources)
            && has_the_same(&self.branches, &other.branches)
            && has_the_same(&self.worktrees, &other.worktrees)
            && has_the_same(&self.weekdays, &other.weekdays)
            && has_the_same(&self.hours, &other.hours)
            && has_the_same(&self.threads, &other.threads)
    }

    fn on(&self, today: &Today) -> Filter {
        let dates = match self.dates {
            Dates::LastDays(days) => DateRange {
                first: Some(today.date.saturating_sub(i64::from(days.saturating_sub(1)).days())),
                last: Some(today.date),
            },
            Dates::Between { first, last } => DateRange {
                first: Some(first),
                last: Some(last),
            },
            Dates::AllTime => DateRange {
                first: None,
                last: Some(today.date),
            },
        };
        Filter {
            projects: self.projects.clone(),
            models: self.models.clone(),
            sources: self.sources.clone(),
            branches: self.branches.clone(),
            worktrees: self.worktrees.clone(),
            weekdays: self.weekdays.clone(),
            hours: self.hours.clone(),
            threads: self.threads.clone(),
            ..Filter::new(today.time_zone.iana_name().unwrap_or("UTC"), dates)
        }
    }
}

fn has_the_same<T: PartialEq>(one: &[T], other: &[T]) -> bool {
    one.iter().all(|item| other.contains(item)) && other.iter().all(|item| one.contains(item))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Today {
    date: Date,
    /// One that has a name, by which the service knows it.
    time_zone: TimeZone,
}

impl Today {
    fn of(now: &ZonedDateTime) -> Self {
        let zone = now.time_zone();
        let has_name = zone.iana_name().is_some() && !zone.is_unknown();
        let time_zone = if has_name { zone.clone() } else { TimeZone::UTC };
        Self {
            date: now.with_time_zone(time_zone.clone()).date(),
            time_zone,
        }
    }
}

pub struct SharedFilter {
    chosen: Chosen,
    /// `None` until what was kept has been read, and the time zone.
    today: Option<Today>,
    filter: Option<Filter>,
    keeper: Arc<Keeper<Kept>>,
    _watch: Task<()>,
}

/// Something else counts now, because it was chosen or because a day has begun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilterChanged;

impl EventEmitter<FilterChanged> for SharedFilter {}

impl SharedFilter {
    pub(super) fn new(clock: Clock, state_folder: StateFolder, cx: &mut Context<Self>) -> Self {
        let keeper = Arc::new(Keeper::new(FILE, state_folder));
        Self {
            chosen: Chosen::default(),
            today: None,
            filter: None,
            _watch: Self::watch(clock, keeper.clone(), cx),
            keeper,
        }
    }

    pub fn chosen(&self) -> &Chosen {
        &self.chosen
    }

    /// What to ask the service for, or `None` for the moment that it takes to read what was kept.
    pub fn filter(&self) -> Option<&Filter> {
        self.filter.as_ref()
    }

    /// The local date, or `None` for as long as there is no filter.
    pub fn today(&self) -> Option<Date> {
        self.today.as_ref().map(|today| today.date)
    }

    /// The time zone that every date and time is local to, or `None` for as long as there is no filter.
    pub fn time_zone(&self) -> Option<&TimeZone> {
        self.today.as_ref().map(|today| &today.time_zone)
    }

    /// Tells everybody, unless the filter still means the same. Returns whether the choice was taken. Dates that can't be,
    /// such as ones out of order, change nothing.
    pub fn change(&mut self, change: impl FnOnce(&mut Chosen), cx: &mut Context<Self>) -> bool {
        let mut chosen = self.chosen.clone();
        change(&mut chosen);
        if !chosen.is_possible() {
            return false;
        }
        if !chosen.means_the_same_as(&self.chosen) {
            self.chosen = chosen;
            let filter = self.chosen.clone();
            self.keeper.keep(Kept { filter });
            self.finish_writing(cx).detach();
            self.apply(cx);
        }
        true
    }

    /// What would be chosen if only what is in the slice were left. It never lets more through than now, and is `None`
    /// if nothing would be left.
    pub fn narrowed(&self, slice: &Slice) -> Option<Chosen> {
        let filter = self.filter.as_ref()?;
        let narrowed = slice.within(filter)?;
        let dates = match narrowed.dates {
            DateRange {
                first: Some(first),
                last: Some(last),
            } if narrowed.dates != filter.dates => Dates::Between { first, last },
            _ => self.chosen.dates,
        };
        Some(Chosen {
            dates,
            projects: narrowed.projects,
            models: narrowed.models,
            sources: narrowed.sources,
            branches: narrowed.branches,
            worktrees: narrowed.worktrees,
            weekdays: narrowed.weekdays,
            hours: narrowed.hours,
            threads: narrowed.threads,
        })
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        self.filter = self.today.as_ref().map(|today| self.chosen.on(today));
        cx.emit(FilterChanged);
        cx.notify();
    }

    fn watch(clock: Clock, keeper: Arc<Keeper<Kept>>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |shared, cx| {
            let first_look = {
                let clock = clock.clone();
                async move { (keeper.read().map(|kept| kept.filter), clock()) }
            };
            let (kept, mut now) = cx.background_executor().spawn(first_look).await;
            let begun = shared.update(cx, |shared, cx| shared.begin(kept, &now, cx));
            if begun.is_err() {
                return;
            }
            loop {
                cx.background_executor().timer(until_the_next_look(&now)).await;
                let clock = clock.clone();
                now = cx.background_executor().spawn(async move { clock() }).await;
                if shared.update(cx, |shared, cx| shared.look(&now, cx)).is_err() {
                    return;
                }
            }
        })
    }

    fn begin(&mut self, kept: Option<Chosen>, now: &ZonedDateTime, cx: &mut Context<Self>) {
        self.today = Some(Today::of(now));
        // Whatever was chosen in the meantime counts more.
        if let Some(kept) = kept.filter(|kept| kept.is_possible() && self.chosen == Chosen::default()) {
            self.chosen = kept;
        }
        self.apply(cx);
    }

    fn look(&mut self, now: &ZonedDateTime, cx: &mut Context<Self>) {
        let today = Today::of(now);
        if self.today.as_ref() == Some(&today) {
            return;
        }
        let filter = self.chosen.on(&today);
        self.today = Some(today);
        if self.filter.as_ref() != Some(&filter) {
            self.apply(cx);
        }
    }

    pub(super) fn write_at_the_end(&self) -> impl Future<Output = ()> + use<> {
        self.keeper.write_at_the_end()
    }

    pub(crate) fn finish_writing(&self, cx: &App) -> Task<()> {
        let keeper = self.keeper.clone();
        cx.background_executor().spawn(async move { keeper.write() })
    }
}

fn until_the_next_look(now: &ZonedDateTime) -> Duration {
    let midnight = now.tomorrow().and_then(|tomorrow| tomorrow.start_of_day());
    let left = midnight.map(|midnight| midnight.timestamp().duration_since(now.timestamp()));
    let left = left.ok().and_then(|left| Duration::try_from(left).ok());
    left.map_or(LONGEST_WAIT, |left| left.min(LONGEST_WAIT))
}
