//! Every expected number here is worked out by hand from the work described.

use lustrum_model::{
    Batch, ClientRequest, Cost, DateRange, Direction, Filter, ModelCall, Outcome, SessionColumn, SessionKey,
    SessionPage, SessionRow, SessionsRequest, ThreadKind, Tokens, ToolCall, Usage, Weekday,
};

use super::{
    facts::{AGENT, SOURCES, client_request, main_thread},
    overview::{in_hours, minutes, of_threads, of_type, project_key, sunday, weekend},
    work::*,
};
use crate::Replica;

fn requested(id: &str, session: &str, started_at: &str, call: ModelCall) -> ClientRequest {
    ClientRequest {
        thread: main_thread(session),
        started_at: at(started_at),
        ended_at: at(started_at) + MINUTE,
        model_calls: vec![call],
        ..client_request(id, 0)
    }
}

fn add_calls(batch: &mut Batch, message: &str, calls: Vec<ToolCall>) {
    let message = batch.messages.iter_mut().find(|other| other.id == message).unwrap();
    message.tool_calls.extend(calls);
}

/// The weekend with titles, more tool calls and client requests. None of these make anyone work for longer.
fn busier_weekend() -> [Batch; 2] {
    let [mut home, mut work] = weekend();
    home.sessions
        .extend([session("session-5", None), session("session-6", None)]);
    for (id, title, first_event_at) in [
        ("session-1", Some("beta"), "2026-10-24T22:50Z"),
        ("session-2", Some("Alpha"), "2026-10-24T23:05Z"),
        ("session-5", Some("alpha"), "2026-10-25T12:00Z"),
        ("session-6", None, "2026-10-25T08:00Z"),
    ] {
        let session = home.sessions.iter_mut().find(|session| session.id == id).unwrap();
        session.title = title.map(str::to_owned);
        session.first_event_at = Some(at(first_event_at));
    }
    let shell = |id, called_at| tool_call(id, "Shell", called_at);
    add_calls(
        &mut home,
        "two-models",
        ["failed", "denied", "unfinished"]
            .map(|id| shell(id, "2026-10-24T23:11Z"))
            .to_vec(),
    );
    home.tool_results.extend([
        result("failed", "2026-10-24T23:13Z", Outcome::Failed, None),
        result("denied", "2026-10-24T23:14Z", Outcome::Denied, None),
    ]);
    add_calls(
        &mut work,
        "second-half-past-one",
        ["lint-1", "lint-2"].map(|id| shell(id, "2026-10-25T01:32Z")).to_vec(),
    );
    work.tool_results = ["lint-1", "lint-2"]
        .map(|id| result(id, "2026-10-25T01:33Z", Outcome::Failed, None))
        .to_vec();

    let mut cached = call("model-a", 10, 0);
    cached.tokens.cache_read = 30;
    home.client_requests = vec![
        requested("beside-work", "session-2", "2026-10-25T10:00Z", call("model-b", 5, 0)),
        requested("cached", "session-5", "2026-10-25T12:00Z", cached),
        requested(
            "unpriced-request",
            "session-6",
            "2026-10-25T08:00Z",
            call("model-c", 4, 0),
        ),
    ];
    [home, work]
}

fn row(id: &str, project_name: Option<&str>) -> SessionRow {
    SessionRow {
        session: SessionKey {
            agent_type: AGENT.to_owned(),
            id: id.to_owned(),
        },
        title: None,
        project: project_name.map(project),
        started_at: None,
        branches: Vec::new(),
        active_ms: 0,
        usage: Usage::ZERO,
        tool_calls: 0,
        failed_tool_calls: 0,
        subagents: 0,
    }
}

fn used(cost: Cost, input: u64, output: u64) -> Usage {
    Usage {
        cost,
        tokens: Tokens {
            input,
            output,
            ..Tokens::default()
        },
    }
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn first_session() -> SessionRow {
    SessionRow {
        title: Some("beta".to_owned()),
        started_at: Some(at("2026-10-24T22:50Z")),
        ..row("session-1", Some("shop"))
    }
}

fn second_session() -> SessionRow {
    SessionRow {
        title: Some("Alpha".to_owned()),
        started_at: Some(at("2026-10-24T23:05Z")),
        ..row("session-2", Some("shop"))
    }
}

#[test]
fn a_session_has_the_numbers_of_its_part_in_the_period() {
    let (_fixture, replica) = copy_of(busier_weekend());
    let page = sessions(&replica, sunday());

    let fifth = SessionRow {
        title: Some("alpha".to_owned()),
        started_at: Some(at("2026-10-25T12:00Z")),
        usage: Usage {
            // 10 + 30 / 10
            cost: priced(13),
            tokens: Tokens {
                input: 10,
                cache_read: 30,
                ..Tokens::default()
            },
        },
        ..row("session-5", None)
    };
    let sixth = SessionRow {
        started_at: Some(at("2026-10-25T08:00Z")),
        usage: used(unpriced(4), 4, 0),
        ..row("session-6", None)
    };
    let second = SessionRow {
        branches: names(&["main"]),
        active_ms: minutes(10),
        // The message costs 1000 and the client request 10.
        usage: used(priced(1_010), 1_005, 0),
        ..second_session()
    };
    let first = SessionRow {
        branches: names(&["main", "till"]),
        // 23:00 to 23:25, 23:30 to 23:31, 00:30 to 00:36 and 00:45 to 00:46
        active_ms: minutes(25 + 1 + 6 + 1),
        usage: used(
            Cost {
                // 160 + 10 + 20 + 30 + 40 + 50 + 200
                nanodollars: Some(510),
                unpriced_tokens: 10,
            },
            // 10 + 30 + 150 + 7 + 200
            397,
            // 5 + 1 + 3
            9,
        ),
        tool_calls: 4,
        failed_tool_calls: 1,
        subagents: 2,
        ..first_session()
    };
    let third = SessionRow {
        active_ms: minutes(3),
        usage: used(priced(5), 5, 0),
        tool_calls: 2,
        failed_tool_calls: 2,
        ..row("session-3", Some("site"))
    };
    assert_eq!(page.total, 5);
    assert_eq!(page.rows, [fifth, sixth, second, first, third]);
}

#[test]
fn the_other_part_of_a_session_is_in_the_other_period() {
    let (_fixture, replica) = copy_of(busier_weekend());
    let page = sessions(&replica, Filter::new(LONDON, dates("2026-10-24", "2026-10-24")));
    let saturday = SessionRow {
        branches: names(&["main"]),
        active_ms: minutes(10),
        usage: Usage {
            cost: priced(460),
            tokens: Tokens {
                input: 100,
                output: 10,
                thinking: Some(4),
                cache_read: 1_000,
                cache_write_5m: 50,
                cache_write_1h: 20,
            },
        },
        ..first_session()
    };
    assert_eq!((page.total, page.rows), (1, vec![saturday]));
}

#[test]
fn numbers_cover_only_what_passes_the_filter() {
    let (_fixture, replica) = copy_of(busier_weekend());
    let filtered = |change: fn(&mut Filter)| {
        let mut filter = sunday();
        change(&mut filter);
        sessions(&replica, filter).rows
    };
    let ids = |rows: Vec<SessionRow>| rows.into_iter().map(|row| row.session.id).collect::<Vec<_>>();

    assert_eq!(
        ids(filtered(|filter| filter.projects = vec![project_key("shop")])),
        ["session-2", "session-1"]
    );
    assert_eq!(
        ids(filtered(|filter| filter.projects = vec![None])),
        ["session-5", "session-6"]
    );
    assert_eq!(
        ids(filtered(|filter| filter.sources = vec![SOURCES[1].to_owned()])),
        ["session-3"]
    );

    let of_model = filtered(|filter| filter.models = vec![Some("model-b".to_owned())]);
    let second = SessionRow {
        usage: used(priced(10), 5, 0),
        ..second_session()
    };
    let first = SessionRow {
        branches: names(&["till"]),
        // 23:10 to 23:20
        active_ms: minutes(10),
        usage: used(priced(120), 10, 5),
        tool_calls: 3,
        failed_tool_calls: 1,
        ..first_session()
    };
    assert_eq!(of_model, [second, first]);

    let of_branch = filtered(|filter| filter.branches = vec![Some("main".to_owned())]);
    let second = SessionRow {
        branches: names(&["main"]),
        active_ms: minutes(10),
        usage: used(priced(1_000), 1_000, 0),
        ..second_session()
    };
    let first = SessionRow {
        branches: names(&["main"]),
        // 23:00 to 23:10 and 00:45 to 00:46
        active_ms: minutes(11),
        usage: used(priced(200), 200, 0),
        ..first_session()
    };
    assert_eq!(of_branch, [second, first]);
}

#[test]
fn a_session_has_the_numbers_of_the_chosen_hours_and_threads() {
    let (_fixture, replica) = copy_of(busier_weekend());
    let second = SessionRow {
        branches: names(&["main"]),
        active_ms: minutes(10),
        usage: used(priced(1_000), 1_000, 0),
        ..second_session()
    };
    // Without the client request at ten
    let first = SessionRow {
        branches: names(&["till"]),
        active_ms: minutes(25 + 1),
        // 160 + 10 + 20 + 30 + 40 + 50
        usage: used(priced(310), 190, 6),
        tool_calls: 3,
        failed_tool_calls: 1,
        subagents: 2,
        ..first_session()
    };
    let at_midnight = sessions(&replica, in_hours(&[Weekday::Sunday], &[0], sunday()));
    assert_eq!((at_midnight.total, at_midnight.rows), (2, vec![second, first]));

    let of_request = sessions(&replica, in_hours(&[], &[10], sunday()));
    let request = SessionRow {
        usage: used(priced(10), 5, 0),
        ..second_session()
    };
    assert_eq!((of_request.total, of_request.rows), (1, vec![request]));

    let reviewer = SessionRow {
        branches: names(&["till"]),
        active_ms: minutes(7 + 1),
        usage: used(priced(60), 60, 0),
        subagents: 1,
        ..first_session()
    };
    let of_reviewer = sessions(&replica, of_threads(&[of_type("reviewer")], sunday()));
    assert_eq!((of_reviewer.total, of_reviewer.rows), (1, vec![reviewer]));

    let main_threads = sessions(&replica, of_threads(&[ThreadKind::MainThread], sunday()));
    assert_eq!(main_threads.total, 5);
    assert!(main_threads.rows.iter().all(|row| row.subagents == 0));
}

fn two_days() -> Filter {
    Filter::new(LONDON, dates("2026-10-25", "2026-10-26"))
}

/// The last character of each session's ID.
fn order(page: &SessionPage) -> String {
    let ids = page.rows.iter().map(|row| row.session.id.chars().last());
    ids.collect::<Option<_>>().unwrap()
}

#[test]
fn every_column_sorts_both_ways_with_unknown_values_last() {
    let (_fixture, replica) = copy_of(busier_weekend());
    // Session 4 has a message without any model call. Of sessions 3 and 4, it isn't known when they began.
    for (column, ascending, descending) in [
        (SessionColumn::Title, "521634", "152634"),
        (SessionColumn::Project, "213564", "321564"),
        (SessionColumn::Branches, "215634", "125634"),
        (SessionColumn::StartedAt, "126534", "562134"),
        (SessionColumn::ActiveMs, "564321", "123564"),
        (SessionColumn::Cost, "435126", "215346"),
        (SessionColumn::Tokens, "463512", "215364"),
        (SessionColumn::CacheHitRate, "621354", "562134"),
        (SessionColumn::ToolCalls, "562431", "135624"),
        (SessionColumn::FailedToolCalls, "562413", "315624"),
        (SessionColumn::Subagents, "562341", "156234"),
    ] {
        for (direction, expected) in [(Direction::Ascending, ascending), (Direction::Descending, descending)] {
            let page = session_page(&replica, two_days(), (column, direction), 0, 10);
            assert_eq!(order(&page), expected, "{column:?} {direction:?}");
        }
    }
}

pub fn every_order() -> impl Iterator<Item = (SessionColumn, Direction)> {
    let directions = |&column| [Direction::Ascending, Direction::Descending].map(|direction| (column, direction));
    SessionColumn::ALL.iter().flat_map(directions)
}

pub fn pages(replica: &Replica, filter: &Filter, order: (SessionColumn, Direction), limit: u32) -> SessionPage {
    let page = |offset| session_page(replica, filter.clone(), order, offset, limit);
    let mut all = page(0);
    loop {
        let next = page(all.rows.len() as u32);
        assert_eq!((next.period, next.total), (all.period, all.total));
        if next.rows.is_empty() {
            return all;
        }
        all.rows.extend(next.rows);
    }
}

#[test]
fn pages_hold_the_same_rows_as_the_whole_list() {
    let (_fixture, replica) = copy_of(busier_weekend());
    for order in every_order() {
        let whole = session_page(&replica, two_days(), order, 0, 10);
        assert_eq!((whole.total, whole.rows.len()), (6, 6));
        for limit in [1, 4] {
            assert_eq!(pages(&replica, &two_days(), order, limit), whole, "{order:?}");
        }
    }
}

#[test]
fn a_page_without_room_or_past_the_end_still_says_how_many_there_are() {
    let (_fixture, replica) = copy_of(busier_weekend());
    let by_cost = (SessionColumn::Cost, Direction::Descending);
    for (offset, limit) in [(0, 0), (6, 10), (u32::MAX, u32::MAX)] {
        let page = session_page(&replica, two_days(), by_cost, offset, limit);
        assert_eq!((page.total, page.rows.len()), (6, 0));
        let request = SessionsRequest {
            filter: two_days(),
            sort_by: SessionColumn::Cost,
            direction: Direction::Descending,
            offset,
            limit,
            with_totals: true,
        };
        let totals = replica.sessions(&request).unwrap().totals.unwrap();
        assert_eq!(totals, overview(&replica, two_days()).totals);
    }
}

#[test]
fn a_database_without_data_has_no_sessions() {
    let (_fixture, replica) = copy_of([]);
    for (filter, has_period) in [(Filter::new(LONDON, DateRange::default()), false), (sunday(), true)] {
        let page = sessions(&replica, filter);
        assert_eq!((page.period.is_some(), page.total, page.rows.len()), (has_period, 0, 0));
    }
}
