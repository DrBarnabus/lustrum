//! Client requests are stored beside messages, but may change nothing except usage in any answer.

use lustrum_model::{
    Batch, BreakdownRow, ClientRequest, Cost, CostBucket, DateRange, Dimension, Efficiency, Filter, Group, ModelCall,
    Overview, Report, ReportRequest, RequestPurpose, SessionPage, Tokens, Totals, Usage,
};
use proptest::{collection::vec, prelude::*};

use super::{
    Fixture,
    facts::{batch, client_request, main_thread},
    sums::{DIMENSIONS, choice, work},
    work::*,
};
use crate::Replica;

const TEN_DAYS_MS: i64 = 10 * 24 * 60 * MINUTE;
const TOKENS: u64 = 10;

/// One for each message that called a model: on the same thread, at the same moment, in the same place and with the same
/// model, so that no session, group or day has usage only because of a request. It ends long after everything else, in
/// a turn that doesn't exist.
fn requests_beside_messages(batch: &Batch) -> Vec<ClientRequest> {
    let with_model = batch
        .messages
        .iter()
        .filter_map(|said| Some((said, &said.model_calls.first()?.model)));
    let requests = with_model.enumerate().map(|(number, (said, model))| ClientRequest {
        id: format!("request-{}", said.id),
        thread: said.thread.clone(),
        purpose: RequestPurpose::ALL[number % RequestPurpose::ALL.len()],
        position: 0,
        started_at: said.occurred_at,
        ended_at: said.occurred_at + TEN_DAYS_MS,
        turn: Some("turn-without-a-reply".to_owned()),
        location: said.location.clone(),
        effort: None,
        model_calls: vec![ModelCall {
            model: model.clone(),
            ..call("", TOKENS - 1, 1)
        }],
    });
    requests.collect()
}

fn without_usage(totals: Totals) -> Totals {
    Totals {
        usage: Usage::ZERO,
        ..totals
    }
}

/// The most expensive come first, so usage also decides the order.
fn rows_without_usage(mut rows: Vec<BreakdownRow>) -> Vec<BreakdownRow> {
    for row in &mut rows {
        row.usage = Usage::ZERO;
    }
    rows.sort_by(|one, other| one.group.cmp(&other.group));
    rows
}

fn overview_without_usage(mut overview: Overview) -> Overview {
    overview.totals = without_usage(overview.totals);
    if let Some(previous) = &mut overview.previous {
        previous.totals = without_usage(previous.totals);
    }
    let series = &mut overview.cost_over_time;
    for CostBucket { cost, .. } in &mut series.buckets {
        *cost = Cost::ZERO;
    }
    for stack in &mut series.stacks {
        stack.costs.fill(Cost::ZERO);
    }
    series.stacks.sort_by(|one, other| one.group.cmp(&other.group));
    Overview {
        by_project: rows_without_usage(overview.by_project),
        by_model: rows_without_usage(overview.by_model),
        by_subagent: rows_without_usage(overview.by_subagent),
        ..overview
    }
}

fn report_without_usage(report: Report) -> Report {
    match report {
        Report::Usage(mut report) => {
            report.total = without_usage(report.total);
            for row in &mut report.rows {
                row.totals = without_usage(row.totals);
            }
            report.rows.sort_by(|one, other| one.group.cmp(&other.group));
            Report::Usage(report)
        }
        Report::Tools(report) => Report::Tools(report),
    }
}

fn sessions_without_usage(replica: &Replica, filter: &Filter) -> SessionPage {
    let mut page = sessions(replica, filter.clone());
    for row in &mut page.rows {
        row.usage = Usage::ZERO;
    }
    page
}

fn efficiency_without_usage(fixture: &Fixture, replica: &Replica, filter: &Filter) -> Efficiency {
    let mut efficiency = efficiency(fixture, replica, filter.clone());
    for bucket in &mut efficiency.buckets {
        bucket.tokens = Tokens::default();
    }
    efficiency
}

fn reports(replica: &Replica, filter: &Filter, by: &[Dimension]) -> Vec<Report> {
    let report = |&by: &Dimension| {
        let filter = filter.clone();
        replica.report(&ReportRequest { filter, by }).unwrap()
    };
    by.iter().map(report).collect()
}

fn tokens(report: &Report) -> Option<u64> {
    match report {
        Report::Usage(report) => Some(report.total.usage.tokens.total()),
        Report::Tools(_) => None,
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 10, ..ProptestConfig::default() })]

    #[test]
    fn client_requests_change_nothing_but_usage(work in work(), choices in vec(choice(), 3)) {
        let batches = work.batches();
        let mut batches_with_requests = batches.clone();
        for batch in &mut batches_with_requests {
            batch.client_requests = requests_beside_messages(batch);
        }
        let requests: usize = batches_with_requests.iter().map(|batch| batch.client_requests.len()).sum();
        let (fixture, without) = copy_of(batches);
        let (other_fixture, with) = copy_of(batches_with_requests);

        for choice in &choices {
            let (filter, now) = (choice.filter(&work), work.time(choice.now));
            let overviews = [&without, &with].map(|replica| overview_at(replica, filter.clone(), now));
            let [expected, found] = overviews.map(overview_without_usage);
            prop_assert_eq!(found, expected);
            let [expected, found] = [&without, &with].map(|replica| sessions_without_usage(replica, &filter));
            prop_assert_eq!(found, expected);
            let [expected, found] = [(&fixture, &without), (&other_fixture, &with)]
                .map(|(fixture, replica)| efficiency_without_usage(fixture, replica, &filter));
            prop_assert_eq!(found, expected);
            let [expected, found] = [&without, &with].map(|replica| reports(replica, &filter, &[choice.by, Dimension::Tool]));
            for (found, expected) in found.into_iter().zip(expected) {
                prop_assert_eq!(report_without_usage(found), report_without_usage(expected));
            }
        }

        let everything = Filter::new(LONDON, DateRange::default());
        let [expected, found] = [&without, &with].map(|replica| reports(replica, &everything, &DIMENSIONS));
        for (found, expected) in found.into_iter().zip(expected) {
            let used = tokens(&expected).map(|tokens| tokens + requests as u64 * TOKENS);
            prop_assert_eq!(tokens(&found), used);
            prop_assert_eq!(report_without_usage(found), report_without_usage(expected));
        }
    }
}

#[test]
fn a_request_of_its_own_counts_for_its_day_and_model_and_never_as_activity() {
    let reply = said(
        "message-1",
        main_thread("session-1"),
        "2026-10-20T12:00Z",
        "2026-10-20T12:02Z",
        vec![call("model-a", 3, 0)],
    );
    let request = ClientRequest {
        started_at: at("2026-10-22T09:00Z"),
        ended_at: at("2026-10-22T09:04Z"),
        model_calls: vec![call("model-b", 5, 0)],
        ..client_request("request-1", 0)
    };
    let (_fixture, replica) = copy_of([Batch {
        messages: vec![reply],
        client_requests: vec![request],
        ..batch("item-1")
    }]);

    let both_days = Filter::new(LONDON, dates("2026-10-20", "2026-10-22"));
    let by_day = report(&replica, both_days.clone(), Dimension::Day);
    let facts = |totals: &Totals| (totals.usage.cost, totals.sessions, totals.active_ms);
    let days: Vec<_> = by_day.rows.iter().map(|row| facts(&row.totals)).collect();
    assert_eq!(days, [(priced(3), 1, 120_000), (Cost::ZERO, 0, 0), (priced(10), 1, 0)]);
    assert_eq!(facts(&by_day.total), (priced(13), 1, 120_000));

    let by_model = overview(&replica, both_days).by_model;
    let model = |name: &str| Group::Model(Some(name.to_owned()));
    assert_eq!(
        costs_and_sessions(&by_model),
        [(model("model-b"), priced(10), 1), (model("model-a"), priced(3), 1)]
    );
}

#[test]
fn all_time_begins_and_ends_with_a_request_if_nothing_else_does() {
    let reply = said(
        "message-1",
        main_thread("session-1"),
        "2026-10-20T12:00Z",
        "2026-10-20T12:02Z",
        vec![call("model-a", 3, 0)],
    );
    for (requested_on, first, last) in [
        ("2026-10-22", "2026-10-20", "2026-10-22"),
        ("2026-10-17", "2026-10-17", "2026-10-20"),
    ] {
        let request = ClientRequest {
            started_at: at(&format!("{requested_on}T09:00Z")),
            ended_at: at("2026-10-29T09:00Z"),
            model_calls: vec![call("model-a", 5, 0)],
            ..client_request("request-1", 0)
        };
        let (fixture, replica) = copy_of([Batch {
            messages: vec![reply.clone()],
            client_requests: vec![request],
            ..batch("item-1")
        }]);
        let all_time = Filter::new(LONDON, DateRange::default());
        let same_days = Filter::new(LONDON, dates(first, last));

        let found = overview(&replica, all_time.clone());
        assert_eq!(found.totals.usage.cost, priced(8));
        assert_eq!((found.totals.sessions, found.totals.active_ms), (1, 120_000));
        let expected = Overview {
            previous: None,
            ..overview(&replica, same_days.clone())
        };
        assert_eq!(
            Overview {
                previous: None,
                ..found
            },
            expected
        );
        assert_eq!(
            reports(&replica, &all_time, &DIMENSIONS),
            reports(&replica, &same_days, &DIMENSIONS)
        );
        let page = sessions(&replica, all_time.clone());
        assert_eq!(page.rows[0].usage.cost, priced(8));
        assert_eq!(page, sessions(&replica, same_days.clone()));
        assert_eq!(
            tool(&replica, all_time.clone(), "Shell"),
            tool(&replica, same_days.clone(), "Shell")
        );
        assert_eq!(
            efficiency(&fixture, &replica, all_time),
            efficiency(&fixture, &replica, same_days)
        );
    }
}

#[test]
fn a_request_of_a_subagent_counts_for_its_type() {
    let thread = agent("session-1", "agent-1");
    let request = |id: &str, thread, input| ClientRequest {
        thread,
        started_at: at("2026-10-20T12:00Z"),
        ended_at: at("2026-10-20T12:04Z"),
        model_calls: vec![call("model-a", input, 0)],
        ..client_request(id, 0)
    };
    let (_fixture, replica) = copy_of([Batch {
        threads: vec![subagent(thread.clone(), Some("reviewer"))],
        client_requests: vec![
            request("request-1", thread, 5),
            request("request-2", main_thread("session-1"), 3),
        ],
        ..batch("item-1")
    }]);

    let filter = Filter::new(LONDON, dates("2026-10-20", "2026-10-20"));
    let by_subagent = report(&replica, filter, Dimension::Subagent);

    let costs = by_subagent
        .rows
        .iter()
        .map(|row| (row.group.clone(), row.totals.usage.cost));
    let expected = [
        (Group::SubagentType(Some("reviewer".to_owned())), priced(5)),
        (Group::MainThread, priced(3)),
    ];
    assert_eq!(costs.collect::<Vec<_>>(), expected);
    assert_eq!(by_subagent.total.active_ms, 0);
}
