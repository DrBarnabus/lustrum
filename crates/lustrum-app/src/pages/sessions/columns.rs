use gpui_kit::{Pixels, SharedString, px};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use lustrum_format::{branch_name, count, duration, exact_count, exact_duration, money, one_line, percentage};
use lustrum_model::{Direction, SessionColumn, SessionRow};

use crate::wording::{self, NOT_KNOWN, UNTITLED};

/// Width in the window of 1360 pixels, and the least that the numbers fit in.
fn widths_of_number(column: SessionColumn) -> Option<(f32, f32)> {
    match column {
        SessionColumn::Title | SessionColumn::Project | SessionColumn::Branches => None,
        SessionColumn::StartedAt => Some((99., 98.)),
        SessionColumn::ActiveMs => Some((76., 76.)),
        SessionColumn::Cost => Some((80., 80.)),
        SessionColumn::Tokens => Some((64., 58.)),
        SessionColumn::CacheHitRate => Some((74., 74.)),
        SessionColumn::ToolCalls => Some((54., 54.)),
        SessionColumn::FailedToolCalls => Some((54., 54.)),
        SessionColumn::Subagents => Some((82., 82.)),
    }
}

pub fn is_number(column: SessionColumn) -> bool {
    widths_of_number(column).is_some()
}

const WIDTH_OF_MOCK_UP: f32 = 1168.;
const LEAST_TITLE: f32 = 170.;
const LEAST_PROJECT: f32 = 98.;
/// The end of the table is that far from what the last column says.
const END: f32 = 10.;
const GIVE_WAY: [SessionColumn; 4] = [
    SessionColumn::Branches,
    SessionColumn::CacheHitRate,
    SessionColumn::Subagents,
    SessionColumn::Tokens,
];

pub fn layout(table_width: Pixels, sorted_by: SessionColumn) -> Vec<(SessionColumn, Pixels)> {
    let width = f32::from(table_width);
    let number = |column| {
        let (usual, least) = widths_of_number(column)?;
        Some((usual / WIDTH_OF_MOCK_UP * width).clamp(least, usual * 1.3))
    };
    let mut shown = SessionColumn::ALL.to_vec();
    let mut give_way = GIVE_WAY.iter().filter(|column| **column != sorted_by);
    let (project, branches, title) = loop {
        let numbers: f32 = shown.iter().filter_map(|&column| number(column)).sum();
        // Subagents, the last column, has it in its width.
        let end = if shown.contains(&SessionColumn::Subagents) {
            0.
        } else {
            END
        };
        let room = width - numbers - end;
        let project = (room * 96. / 589.).clamp(LEAST_PROJECT, 220.);
        let has_branches = shown.contains(&SessionColumn::Branches);
        let branches = if has_branches { room * 198. / 589. } else { 0. };
        let title = room - project - branches;
        if title >= LEAST_TITLE {
            break (project, branches, title);
        }
        let Some(column) = give_way.next() else {
            break (project, branches, title.max(0.));
        };
        shown.retain(|shown| shown != column);
    };
    let last = shown.last().copied();
    let width_of = |column| {
        px(match column {
            SessionColumn::Title => title,
            SessionColumn::Project => project,
            SessionColumn::Branches => branches,
            _ => {
                let end = if last == Some(column) && column != SessionColumn::Subagents {
                    END
                } else {
                    0.
                };
                number(column).unwrap_or_default() + end
            }
        })
    };
    shown.into_iter().map(|column| (column, width_of(column))).collect()
}

pub fn head(column: SessionColumn) -> &'static str {
    match column {
        SessionColumn::Title => "Title",
        SessionColumn::Project => "Project",
        SessionColumn::Branches => "Branches",
        SessionColumn::StartedAt => "Started",
        SessionColumn::ActiveMs => "Active",
        SessionColumn::Cost => "Cost",
        SessionColumn::Tokens => "Tokens",
        SessionColumn::CacheHitRate => "Cache hit",
        SessionColumn::ToolCalls => "Calls",
        SessionColumn::FailedToolCalls => "Failed",
        SessionColumn::Subagents => "Subagents",
    }
}

pub fn spoken_head(column: SessionColumn) -> &'static str {
    match column {
        SessionColumn::ActiveMs => "Active time",
        SessionColumn::CacheHitRate => "Cache hit rate",
        SessionColumn::ToolCalls => "Tool calls",
        SessionColumn::FailedToolCalls => "Failed tool calls",
        other => head(other),
    }
}

pub fn spoken_order(column: SessionColumn, direction: Direction) -> &'static str {
    let is_ascending = direction == Direction::Ascending;
    match column {
        SessionColumn::Title | SessionColumn::Project | SessionColumn::Branches => {
            if is_ascending {
                "A to Z"
            } else {
                "Z to A"
            }
        }
        SessionColumn::StartedAt => {
            if is_ascending {
                "earliest first"
            } else {
                "latest first"
            }
        }
        SessionColumn::ActiveMs => {
            if is_ascending {
                "shortest first"
            } else {
                "longest first"
            }
        }
        _ => {
            if is_ascending {
                "lowest first"
            } else {
                "highest first"
            }
        }
    }
}

pub fn first_direction(column: SessionColumn) -> Direction {
    match column {
        SessionColumn::Title | SessionColumn::Project | SessionColumn::Branches => Direction::Ascending,
        _ => Direction::Descending,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Quiet,
    Failed,
}

pub struct Cell {
    pub text: SharedString,
    pub tone: Tone,
    pub whole: Option<SharedString>,
}

pub struct Calendar {
    pub zone: TimeZone,
    pub today: Date,
}

impl Calendar {
    fn written(&self, at: lustrum_model::Timestamp, pattern: impl Fn(bool) -> &'static str) -> Option<String> {
        let at = Timestamp::from_millisecond(at)
            .ok()?
            .to_zoned_datetime(self.zone.clone());
        Some(at.strftime(pattern(at.year() == self.today.year())).to_string())
    }
}

fn cell(text: impl Into<SharedString>, tone: Tone, whole: Option<String>) -> Cell {
    Cell {
        text: text.into(),
        tone,
        whole: whole.map(SharedString::from),
    }
}

fn named(text: Option<&str>, otherwise: &'static str) -> Cell {
    match text {
        Some(text) => {
            let text = one_line(text).into_owned();
            cell(text.clone(), Tone::Plain, Some(text))
        }
        None => cell(otherwise, Tone::Quiet, None),
    }
}

fn counted(number: u64, tone: Tone) -> Cell {
    let tone = if number == 0 { Tone::Quiet } else { tone };
    cell(exact_count(number), tone, None)
}

pub fn value(column: SessionColumn, row: &SessionRow, calendar: &Calendar) -> Cell {
    let usage = &row.usage;
    match column {
        SessionColumn::Title => named(row.title.as_deref(), UNTITLED),
        SessionColumn::Project => {
            let name = row.project.as_ref().map(|project| project.display_name.as_str());
            let mut value = named(name, NOT_KNOWN);
            if let Some(project) = &row.project
                && let Some(host) = &project.host
            {
                let whole = format!("{} on {host}", project.display_name);
                value.whole = Some(one_line(&whole).into_owned().into());
            }
            value
        }
        SessionColumn::Branches => {
            let branches = (!row.branches.is_empty()).then(|| {
                let names: Vec<_> = row.branches.iter().map(|branch| branch_name(branch)).collect();
                names.join(", ")
            });
            named(branches.as_deref(), NOT_KNOWN)
        }
        SessionColumn::StartedAt => {
            let short = row.started_at.and_then(|at| {
                calendar.written(
                    at,
                    |is_this_year| if is_this_year { "%-d %b, %H:%M" } else { "%-d %b %Y" },
                )
            });
            let whole = row
                .started_at
                .and_then(|at| calendar.written(at, |_| "%a %-d %b %Y, %H:%M"));
            match short {
                Some(short) => cell(short, Tone::Plain, whole),
                None => cell(NOT_KNOWN, Tone::Quiet, None),
            }
        }
        SessionColumn::ActiveMs => cell(
            duration(row.active_ms),
            Tone::Plain,
            Some(exact_duration(row.active_ms)),
        ),
        SessionColumn::Cost => {
            let tone = if usage.cost.nanodollars.is_some() {
                Tone::Plain
            } else {
                Tone::Quiet
            };
            let whole = wording::exact_cost(usage.cost);
            cell(wording::cost(usage.cost, money), tone, Some(whole))
        }
        SessionColumn::Tokens => {
            let total = usage.tokens.total();
            cell(
                count(total),
                Tone::Plain,
                Some(format!("{} tokens", exact_count(total))),
            )
        }
        SessionColumn::CacheHitRate => match usage.tokens.cache_hit_rate() {
            Some(rate) => cell(percentage(Some(rate)), Tone::Plain, None),
            None => cell(
                "-",
                Tone::Quiet,
                Some("No input that could have been cached".to_owned()),
            ),
        },
        SessionColumn::ToolCalls => counted(row.tool_calls, Tone::Plain),
        SessionColumn::FailedToolCalls => counted(row.failed_tool_calls, Tone::Failed),
        SessionColumn::Subagents => counted(row.subagents, Tone::Plain),
    }
}

pub fn spoken(row: &SessionRow, calendar: &Calendar) -> String {
    let mut spoken = value(SessionColumn::Title, row, calendar).text.to_string();
    for &column in SessionColumn::ALL.iter().skip(1) {
        let text = value(column, row, calendar).text;
        let text = match (column, text.as_ref()) {
            (SessionColumn::CacheHitRate, "-") => NOT_KNOWN,
            (_, text) => text,
        };
        spoken.push_str(&format!(". {}: {text}", spoken_head(column)));
    }
    spoken
}

#[cfg(test)]
mod tests {
    use lustrum_model::{SessionKey, Usage};

    use super::*;

    fn shown(width: f32, sorted_by: SessionColumn) -> Vec<SessionColumn> {
        layout(px(width), sorted_by)
            .into_iter()
            .map(|(column, _)| column)
            .collect()
    }

    #[test]
    fn a_narrow_table_leaves_out_what_is_not_sorted_by() {
        assert_eq!(shown(1164., SessionColumn::Cost), SessionColumn::ALL);
        let narrow = shown(704., SessionColumn::Cost);
        assert!(!narrow.contains(&SessionColumn::Branches) && narrow.contains(&SessionColumn::Cost));
        assert!(shown(704., SessionColumn::Branches).contains(&SessionColumn::Branches));
    }

    #[test]
    fn the_columns_fill_the_table_exactly() {
        for width in [704., 900., 1164., 2364.] {
            let total: f32 = layout(px(width), SessionColumn::Cost)
                .iter()
                .map(|(_, width)| f32::from(*width))
                .sum();
            assert!((total - width).abs() < 0.1, "{width}: {total}");
        }
    }

    #[test]
    fn columns_give_way_in_one_order_as_the_table_narrows() {
        let gone = |width| {
            let shown = shown(width, SessionColumn::Cost);
            SessionColumn::ALL
                .iter()
                .filter(|column| !shown.contains(column))
                .copied()
                .collect::<Vec<_>>()
        };
        let mut order = Vec::new();
        for width in (300..=1_200_u16).rev() {
            for column in gone(f32::from(width)) {
                if !order.contains(&column) {
                    order.push(column);
                }
            }
        }
        assert_eq!(order, GIVE_WAY);
    }

    #[test]
    fn columns_grow_and_shrink_with_the_table_up_to_a_limit() {
        for (table, expected) in [
            (1168., &[290.3, 98., 196.7, 99., 76., 80., 64., 74., 54., 54., 82.][..]),
            (
                2364.,
                &[846.2, 220., 539.9, 128.7, 98.8, 104., 83.2, 96.2, 70.2, 70.2, 106.6],
            ),
            (900., &[226., 98., 98., 76., 80., 58., 74., 54., 54., 82.]),
        ] {
            let widths: Vec<_> = layout(px(table), SessionColumn::Cost)
                .iter()
                .map(|(_, width)| (f32::from(*width) * 10.).round() / 10.)
                .collect();
            assert_eq!(widths, expected, "{table}");
        }
    }

    #[test]
    fn what_is_not_known_says_so_and_a_date_of_another_year_has_it() {
        let calendar = Calendar {
            zone: TimeZone::UTC,
            today: jiff::civil::date(2027, 1, 2),
        };
        let mut row = SessionRow {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: "a".to_owned(),
            },
            title: None,
            project: None,
            started_at: None,
            branches: Vec::new(),
            active_ms: 0,
            usage: Usage::ZERO,
            tool_calls: 0,
            failed_tool_calls: 0,
            subagents: 0,
        };
        let text = |row: &SessionRow, column| value(column, row, &calendar).text;
        assert_eq!(text(&row, SessionColumn::Title), UNTITLED);
        assert_eq!(text(&row, SessionColumn::Project), NOT_KNOWN);
        assert_eq!(text(&row, SessionColumn::Branches), NOT_KNOWN);
        assert_eq!(text(&row, SessionColumn::StartedAt), NOT_KNOWN);
        assert_eq!(text(&row, SessionColumn::CacheHitRate), "-");

        row.started_at = Some(1_798_300_000_000);
        row.title = Some("Pears\nand\u{202e} plums".to_owned());
        assert_eq!(text(&row, SessionColumn::StartedAt), "26 Dec 2026");
        assert_eq!(text(&row, SessionColumn::Title), "Pears and plums");
        row.branches = vec!["HEAD".to_owned(), "main".to_owned()];
        assert_eq!(text(&row, SessionColumn::Branches), "detached, main");

        let tone = |row: &SessionRow, column| value(column, row, &calendar).tone;
        row.failed_tool_calls = 2;
        for (column, written, expected) in [
            (SessionColumn::ToolCalls, "0", Tone::Quiet),
            (SessionColumn::FailedToolCalls, "2", Tone::Failed),
            (SessionColumn::Subagents, "0", Tone::Quiet),
        ] {
            assert_eq!((text(&row, column).as_ref(), tone(&row, column)), (written, expected));
        }
        row.tool_calls = 3;
        assert_eq!(tone(&row, SessionColumn::ToolCalls), Tone::Plain);
    }
}
