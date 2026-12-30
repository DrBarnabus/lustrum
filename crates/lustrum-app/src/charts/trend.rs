//! What the charts of something over time have in common, whether they draw lines, bars or dots.

#[cfg(test)]
mod tests;

use std::ops::Range;

use lustrum_model::{BucketSize, Filter, Period, Timestamp};

use super::{
    UnknownTimeZone,
    bands::Bands,
    calendar::{Calendar, LocalHour, Phase, Span, ticks},
    details::Details,
    picture::Canvas,
    zone_of,
};
use crate::{data::Slice, ui::drawing::Shape};

pub const HEIGHT: f32 = 150.0;
pub const LEAST_WIDTH: f32 = 180.0;
pub const DATES_ABOVE_END: f32 = 14.0;
/// From middle to middle, the first of these that keeps them apart.
const DISTANCES_OF_DATES: [f32; 3] = [40.0, 52.0, 80.0];
const LEAST_GAP_OF_DATES: f32 = 6.0;

/// What was asked, and how the answer divides its time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeFrame {
    pub filter: Filter,
    pub period: Option<Period>,
    pub bucket_size: BucketSize,
    pub now: Timestamp,
}

impl TimeFrame {
    /// `starts` are those of all buckets of the answer.
    pub(super) fn calendar(&self, starts: &[Timestamp]) -> Result<Calendar, UnknownTimeZone> {
        let zone = zone_of(&self.filter)?;
        Ok(Calendar::new(self.bucket_size, starts, self.period, self.now, &zone))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Margins {
    pub left: f32,
    pub top: f32,
    pub below_foot: f32,
}

impl Margins {
    pub const OF_EFFICIENCY: Self = Self {
        left: 40.0,
        top: 8.0,
        below_foot: 20.0,
    };
    pub const OF_TOOLS: Self = Self {
        left: 34.0,
        top: 6.0,
        below_foot: 18.0,
    };

    pub fn foot(&self, canvas: &Canvas) -> f32 {
        canvas.height - self.below_foot
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeadsTo {
    Sessions,
    Tools,
    /// The same page, with a narrower filter.
    ItsTime,
}

impl LeadsTo {
    fn hint(self, calendar: &Calendar, span: &Span) -> String {
        match self {
            Self::Sessions => "Click for its sessions, the lowest rate first".to_owned(),
            Self::Tools => "Click for its tools, the highest failure rate first".to_owned(),
            // The filter can't tell the two apart.
            Self::ItsTime if span.hour.as_ref().is_some_and(LocalHour::is_repeated) => "Click for this hour".to_owned(),
            Self::ItsTime => format!("Click for this {} alone", calendar.step.unit()),
        }
    }

    pub fn click(self, slice: Slice, filter: &Filter) -> Option<Slice> {
        let narrowed = slice.within(filter)?;
        (self != Self::ItsTime || narrowed != *filter).then_some(slice)
    }
}

/// `words` say what is known of the time of a bar.
pub fn name(calendar: &Calendar, bar: usize, words: &str) -> String {
    let Some(span) = calendar.spans.get(bar) else {
        return String::new();
    };
    let date = calendar.words(span);
    match span.phase {
        Phase::Over => format!("{date}, {words}"),
        Phase::Running => format!("{date} so far, {words}"),
        Phase::ToCome => format!("{date}, still to come"),
    }
}

pub fn details(calendar: &Calendar, bar: usize, lines: Vec<String>, leads_to: Option<LeadsTo>) -> Details {
    let Some(span) = calendar.spans.get(bar) else {
        return Details::default();
    };
    let title = span.title();
    let is_to_come = span.phase == Phase::ToCome;
    Details {
        title: if span.phase == Phase::Running {
            format!("{title}, so far")
        } else {
            title
        },
        is_title_strong: true,
        lines: if is_to_come { Vec::new() } else { lines },
        note: if is_to_come {
            Some("Still to come".to_owned())
        } else {
            leads_to.map(|leads_to| leads_to.hint(calendar, span))
        },
        ..Details::default()
    }
}

/// The bar that has the focus after `bar` of an earlier calendar had it.
pub fn stop_after(
    calendar: &Calendar,
    earlier: &Calendar,
    bar: usize,
    has_value: impl Fn(usize) -> bool,
) -> Option<usize> {
    let before = earlier.spans.get(bar)?;
    let nearest = calendar.nearest(before.starts_at)?;
    let covers_it = |span: &Span| span.starts_at <= before.starts_at && span.ends_at >= before.ends_at;
    if calendar.step == earlier.step || calendar.spans.get(nearest).is_some_and(covers_it) {
        return Some(nearest);
    }
    let latest_with_value = (0..calendar.spans.len()).rev().find(|bar| has_value(*bar));
    latest_with_value.or_else(|| calendar.latest())
}

pub fn dates(calendar: &Calendar, bands: &Bands, canvas: &Canvas) -> impl Iterator<Item = Shape> {
    let distance = bands.distance() / canvas.scale_factor;
    // From where to where each is written, too, because the outer ones are moved inwards.
    let placed = |least_distance| {
        let ticks = ticks(calendar, distance, least_distance).into_iter();
        let placed = ticks.map(|tick| {
            let width = (canvas.measure)(&tick.label);
            let start = canvas.beside_middle(bands.middle(tick.bar) / canvas.scale_factor, width);
            (tick.label, start..start + width)
        });
        placed.collect::<Vec<_>>()
    };
    let are_apart = |dates: &Vec<(String, Range<f32>)>| {
        dates.windows(2).all(|pair| match pair {
            [(_, one), (_, next)] => next.start - one.end >= LEAST_GAP_OF_DATES,
            _ => true,
        })
    };
    let dates = DISTANCES_OF_DATES.into_iter().map(placed).find(are_apart);
    let top = canvas.height - DATES_ABOVE_END;
    let dates = dates.unwrap_or_default().into_iter();
    dates.map(move |(date, x)| canvas.text(date, x.start, top, canvas.colours.quiet_text))
}
