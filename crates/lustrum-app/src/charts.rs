//! The charts of all pages. Each says with [`Clicked`] what somebody wants to follow.

mod bands;
mod calendar;
mod calls;
mod compactions;
mod cost;
mod details;
mod groups;
mod heatmap;
mod legend;
mod line;
mod picture;
mod scale;
mod sessions;
mod stack;
#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
mod trend;
mod view;

use gpui_kit::{App, KeyBinding, actions};
use jiff::tz::TimeZone;
use lustrum_model::Filter;

use crate::data::Slice;

pub use calls::{Calls, CallsOverTime};
pub use compactions::{Compaction, CompactionsOverTime, InSession};
pub use cost::CostOverTime;
pub(crate) use cost::sum as sum_of;
pub(crate) use groups::names_of;
pub use heatmap::ActivityByHour;
pub use legend::{compactions_legend, cost_legend, failed_legend, heatmap_legend};
pub use line::{LineOverTime, Share, TimedCalls};
pub use sessions::SessionsAtOnce;
pub use trend::TimeFrame;
pub(crate) use view::Figure;
pub use view::{Chart, Clicked};

actions!(
    charts,
    [
        MarkBefore, MarkAfter, MarkAbove, MarkBelow, FirstMark, LastMark, ClickMark
    ]
);

const CONTEXT: &str = "Chart";
const LEGEND_CONTEXT: &str = "ChartLegend";

#[derive(Debug, thiserror::Error)]
#[error("the time zone of the filter isn't known on this system")]
pub struct UnknownTimeZone(#[source] jiff::Error);

fn zone_of(filter: &Filter) -> Result<TimeZone, UnknownTimeZone> {
    TimeZone::get(&filter.time_zone).map_err(UnknownTimeZone)
}

fn if_within(filter: &Filter, slice: Slice) -> Option<Slice> {
    slice.within(filter).is_some().then_some(slice)
}

pub(crate) fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    let legend = Some(LEGEND_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("left", MarkBefore, context),
        KeyBinding::new("right", MarkAfter, context),
        KeyBinding::new("up", MarkAbove, context),
        KeyBinding::new("down", MarkBelow, context),
        KeyBinding::new("home", FirstMark, context),
        KeyBinding::new("end", LastMark, context),
        KeyBinding::new("enter", ClickMark, context),
        KeyBinding::new("space", ClickMark, context),
        KeyBinding::new("left", MarkBefore, legend),
        KeyBinding::new("right", MarkAfter, legend),
        KeyBinding::new("home", FirstMark, legend),
        KeyBinding::new("end", LastMark, legend),
    ]);
}
