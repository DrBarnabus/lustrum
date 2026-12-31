use std::{collections::HashMap, ops::Range};

use lustrum_model::{SessionKey, SessionPage, SessionRow};

pub const LIMIT: usize = 200;
/// The rows of a new window that lie behind the view.
const BEHIND: usize = 25;
/// The nearer the view comes to the end that it is heading for, the sooner the next rows are due.
const MARGIN: usize = 75;

/// The offset to ask with instead of `wanted`, if the rows in view call for another.
///
/// While the answer to `wanted` is under way, only a jump far from its rows leads to another, so that a steady scroll
/// can't keep every answer from arriving.
pub fn next_offset(
    wanted: usize,
    is_answered: bool,
    in_view: Range<usize>,
    total: usize,
    is_heading_up: bool,
) -> Option<usize> {
    if in_view.is_empty() {
        return None;
    }
    let end = wanted + LIMIT;
    let is_covered = in_view.start >= wanted && in_view.end <= end;
    let is_near_the_edge = if is_heading_up {
        wanted > 0 && in_view.start < wanted + MARGIN
    } else {
        end < total && in_view.end + MARGIN > end
    };
    let distance = in_view
        .start
        .saturating_sub(end)
        .max(wanted.saturating_sub(in_view.end));
    let is_due = if is_answered {
        !is_covered || is_near_the_edge
    } else {
        distance > LIMIT
    };
    if !is_due {
        return None;
    }
    let offset = if is_heading_up {
        (in_view.end + BEHIND).saturating_sub(LIMIT)
    } else {
        in_view.start.saturating_sub(BEHIND)
    };
    let offset = offset.min(total.saturating_sub(LIMIT));
    (offset != wanted).then_some(offset)
}

pub fn row_at(page: &SessionPage, offset: usize, at: usize) -> Option<&SessionRow> {
    page.rows.get(at.checked_sub(offset)?)
}

/// By what most of the rows in view have moved, so that one that was overtaken, or has overtaken others, doesn't take
/// the view with it.
pub fn shift(before: (&SessionPage, usize), after: (&SessionPage, usize), in_view: Range<usize>) -> isize {
    let places: HashMap<&SessionKey, usize> = after
        .0
        .rows
        .iter()
        .enumerate()
        .map(|(place, row)| (&row.session, after.1 + place))
        .collect();
    let mut moves: HashMap<isize, usize> = HashMap::new();
    for at in in_view {
        let Some(row) = row_at(before.0, before.1, at) else {
            continue;
        };
        if let Some(now) = places.get(&row.session) {
            *moves.entry(*now as isize - at as isize).or_default() += 1;
        }
    }
    moves
        .into_iter()
        .max_by_key(|&(by, rows)| (rows, std::cmp::Reverse(by.unsigned_abs()), by))
        .map_or(0, |(by, _)| by)
}

#[cfg(test)]
mod tests {
    use lustrum_model::{Cost, Tokens, Usage};

    use super::*;

    #[test]
    fn most_of_a_window_lies_ahead_of_the_view() {
        assert_eq!(next_offset(0, true, 0..30, 20_000, false), None);
        assert_eq!(next_offset(0, true, 130..160, 20_000, false), Some(105));
        assert_eq!(next_offset(105, true, 130..160, 20_000, false), None);
        assert_eq!(next_offset(105, true, 150..180, 20_000, true), Some(5));
        assert_eq!(next_offset(5, true, 150..180, 20_000, true), None);
        assert_eq!(next_offset(0, true, 10_000..10_030, 20_000, false), Some(9_975));
        assert_eq!(next_offset(0, true, 19_970..20_000, 20_000, false), Some(19_800));
        assert_eq!(next_offset(0, true, 100..130, 150, false), None);
    }

    #[test]
    fn rows_are_asked_for_once_the_view_leaves_them_or_nears_the_end_it_heads_for() {
        const DOWN: bool = false;
        const UP: bool = true;
        for (wanted, in_view, total, is_heading_up, expected) in [
            (1_000, 1_000..1_030, 20_000, DOWN, None),
            (1_000, 990..1_020, 20_000, DOWN, Some(965)),
            (1_000, 1_095..1_125, 20_000, DOWN, None),
            (1_000, 1_096..1_126, 20_000, DOWN, Some(1_071)),
            (1_000, 1_010..1_190, 1_200, DOWN, None),
            (1_000, 1_075..1_105, 20_000, UP, None),
            (1_000, 1_074..1_104, 20_000, UP, Some(929)),
            (0, 10..190, 20_000, UP, None),
        ] {
            let offset = next_offset(wanted, true, in_view.clone(), total, is_heading_up);
            assert_eq!(
                offset, expected,
                "{wanted}: {in_view:?} of {total}, up: {is_heading_up}"
            );
        }
    }

    #[test]
    fn a_jump_is_one_that_leaves_more_than_a_window_between() {
        for (in_view, expected) in [
            (1_400..1_430, None),
            (1_401..1_431, Some(1_376)),
            (770..800, None),
            (769..799, Some(744)),
        ] {
            assert_eq!(
                next_offset(1_000, false, in_view.clone(), 20_000, false),
                expected,
                "{in_view:?}"
            );
        }
    }

    #[test]
    fn only_a_jump_replaces_a_question_that_is_under_way() {
        assert_eq!(next_offset(105, false, 280..310, 20_000, false), None);
        assert_eq!(next_offset(105, false, 500..530, 20_000, false), None);
        assert_eq!(next_offset(105, false, 600..630, 20_000, false), Some(575));
        assert_eq!(next_offset(9_000, false, 100..130, 20_000, true), Some(0));
    }

    fn page(ids: &[u32]) -> SessionPage {
        let row = |id: &u32| SessionRow {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: id.to_string(),
            },
            title: None,
            project: None,
            started_at: None,
            branches: Vec::new(),
            active_ms: 0,
            usage: Usage {
                cost: Cost::ZERO,
                tokens: Tokens {
                    input: 0,
                    output: 0,
                    thinking: None,
                    cache_read: 0,
                    cache_write_5m: 0,
                    cache_write_1h: 0,
                },
            },
            tool_calls: 0,
            failed_tool_calls: 0,
            subagents: 0,
        };
        SessionPage {
            period: None,
            total: ids.len() as u64,
            totals: None,
            rows: ids.iter().map(row).collect(),
        }
    }

    #[test]
    fn a_row_that_overtakes_or_is_removed_does_not_take_the_view_with_it() {
        let before = page(&[1, 2, 3, 4, 5, 6]);
        let moved = |ids: &[u32], in_view| shift((&before, 0), (&page(ids), 0), in_view);
        assert_eq!(moved(&[5, 1, 2, 3, 4, 6], 0..6), 1);
        assert_eq!(moved(&[2, 3, 4, 5, 1, 6], 0..6), -1);
        assert_eq!(moved(&[2, 3, 4, 5, 6], 1..6), -1);
        assert_eq!(moved(&[1, 3, 4, 5, 6], 0..6), -1);
        assert_eq!(moved(&[7, 8], 0..6), 0);
    }
}
