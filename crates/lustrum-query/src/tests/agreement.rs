//! For the same filter, every request gives the same numbers on a generated dataset.

use std::collections::{BTreeSet, HashMap};

use jiff::civil::Date;
use lustrum_dataset::Spec;
use lustrum_model::{
    BreakdownRow, CallList, Cost, DateRange, Dimension, Direction, Efficiency, EfficiencyBucket, Filter, Finding,
    FirstOf, Group, Overview, ProjectKey, SessionColumn, SessionPage, SessionsRequest, ThreadKind, Tokens, ToolReport,
    ToolRequest, ToolTotals, Weekday,
};

use super::{
    Fixture,
    filtered::Work,
    findings::{Details, assert_filtered},
    one_session::detail,
    sessions::{every_order, pages},
    tools::detail_of_descriptor,
    work::*,
};
use crate::Replica;

const EVENTS: u64 = 20_000;
const PAGE: u32 = 20;

fn dataset() -> (Fixture, Replica) {
    let mut fixture = Fixture::new();
    lustrum_dataset::load(&mut fixture.store, Spec::new(8, EVENTS)).unwrap();
    let (replica, _) = fixture.rebuild();
    (fixture, replica)
}

fn busiest<T>(rows: &[BreakdownRow], name: impl Fn(&Group) -> Option<T>) -> T {
    rows.iter().find_map(|row| name(&row.group)).unwrap()
}

/// All time, then each kind of condition by itself and all of them at once, for all time and for a part of it.
fn filters(replica: &Replica) -> Vec<Filter> {
    let all_time = Filter::new(LONDON, DateRange::default());
    let everything = overview(replica, all_time.clone());
    let project = busiest(&everything.by_project, |group| match group {
        Group::Project(Some(project)) => Some(ProjectKey {
            root_path: project.root_path.clone(),
            host: project.host.clone(),
        }),
        _ => None,
    });
    let of_project = Filter {
        projects: vec![Some(project)],
        ..all_time.clone()
    };
    let by_branch = overview(replica, of_project.clone()).by_project;
    let of_branch = Filter {
        branches: vec![Some(busiest(&by_branch, |group| match group {
            Group::Branch { branch, .. } => branch.clone(),
            _ => None,
        }))],
        ..all_time.clone()
    };
    let of_model = Filter {
        models: vec![Some(busiest(&everything.by_model, |group| match group {
            Group::Model(model) => model.clone(),
            _ => None,
        }))],
        ..all_time.clone()
    };
    let of_source = Filter {
        sources: vec![lustrum_dataset::sources()[0].name.clone()],
        ..all_time.clone()
    };
    let of_type = Filter {
        threads: vec![ThreadKind::SubagentType(busiest(
            &everything.by_subagent,
            |group| match group {
                Group::SubagentType(subagent_type) => Some(subagent_type.clone()),
                _ => None,
            },
        ))],
        ..all_time.clone()
    };
    let of_hours = Filter {
        weekdays: vec![Weekday::Monday, Weekday::Tuesday, Weekday::Friday],
        hours: (8..20).map(hour).collect(),
        ..all_time.clone()
    };
    let of_everything = Filter {
        projects: of_project.projects.clone(),
        branches: of_branch.branches.clone(),
        models: of_model.models.clone(),
        sources: of_source.sources.clone(),
        weekdays: Weekday::ALL[..6].to_vec(),
        hours: (6..24).map(hour).collect(),
        threads: vec![ThreadKind::MainThread, of_type.threads[0].clone()],
        ..all_time.clone()
    };
    let last = everything.period.unwrap().last;
    let days_before = |days| last.checked_sub(jiff::Span::new().days(days)).unwrap();
    let parts = [
        DateRange::default(),
        DateRange {
            first: Some(days_before(400)),
            last: Some(days_before(200)),
        },
        DateRange {
            first: Some(days_before(60)),
            last: Some(last),
        },
    ];
    let filters = [
        all_time,
        of_project,
        of_branch,
        of_model,
        of_source,
        of_type,
        of_hours,
        of_everything,
    ];
    let filters = filters.iter().flat_map(|filter| {
        parts.map(|dates| Filter {
            dates,
            ..filter.clone()
        })
    });
    filters.collect()
}

fn added(costs: impl Iterator<Item = Cost>) -> (u64, u64) {
    costs.fold((0, 0), |(nanodollars, unpriced_tokens), cost| {
        (
            nanodollars + cost.nanodollars.unwrap_or(0),
            unpriced_tokens + cost.unpriced_tokens,
        )
    })
}

fn total(tokens: impl Iterator<Item = Tokens>) -> Tokens {
    tokens.fold(Tokens::default(), |sum, tokens| Tokens {
        input: sum.input + tokens.input,
        output: sum.output + tokens.output,
        thinking: sum
            .thinking
            .into_iter()
            .chain(tokens.thinking)
            .reduce(|one, other| one + other),
        cache_read: sum.cache_read + tokens.cache_read,
        cache_write_5m: sum.cache_write_5m + tokens.cache_write_5m,
        cache_write_1h: sum.cache_write_1h + tokens.cache_write_1h,
    })
}

fn assert_sessions_agree(replica: &Replica, filter: &Filter, page: &SessionPage, overview: &Overview) {
    let totals = overview.totals;
    assert_eq!(page.period, overview.period);
    assert_eq!((page.total, page.rows.len() as u64), (totals.sessions, totals.sessions));
    assert_eq!(
        added(page.rows.iter().map(|row| row.usage.cost)),
        added([totals.usage.cost].into_iter())
    );
    assert_eq!(total(page.rows.iter().map(|row| row.usage.tokens)), totals.usage.tokens);
    assert!(page.rows.iter().all(|row| row.active_ms <= totals.active_ms));

    let mut by_project: HashMap<Group, (u64, u64)> = HashMap::new();
    for row in &page.rows {
        let (cost, sessions) = by_project.entry(Group::Project(row.project.clone())).or_default();
        *cost += row.usage.cost.nanodollars.unwrap_or(0);
        *sessions += 1;
    }
    let report = report(replica, filter.clone(), Dimension::Project);
    for sort_by in [SessionColumn::Cost, SessionColumn::ActiveMs] {
        let request = SessionsRequest {
            filter: filter.clone(),
            sort_by,
            direction: Direction::Descending,
            offset: 1,
            limit: 3,
            with_totals: true,
        };
        let with_totals = replica.sessions(&request).unwrap();
        assert_eq!(with_totals.totals, Some(report.total), "{filter:?}");
        let without_totals = SessionsRequest {
            with_totals: false,
            ..request
        };
        let expected = SessionPage {
            totals: None,
            ..with_totals
        };
        assert_eq!(replica.sessions(&without_totals).unwrap(), expected, "{filter:?}");
    }
    // Work that goes on into the period makes a row, but its session doesn't count.
    let rows = report.rows.into_iter().filter(|row| row.totals.sessions > 0);
    let reported: HashMap<_, _> = rows
        .map(|row| {
            let cost = row.totals.usage.cost.nanodollars.unwrap_or(0);
            (row.group, (cost, row.totals.sessions))
        })
        .collect();
    assert_eq!(by_project, reported);
}

fn assert_same_counts<'a>(parts: impl Iterator<Item = &'a ToolTotals>, whole: &ToolTotals) {
    let counts = |totals: &ToolTotals| {
        let total_ms = totals.time.map_or(0, |time| time.total_ms);
        let total_bytes = totals.results.map_or(0, |results| results.total_bytes);
        [
            totals.calls,
            totals.succeeded,
            totals.failed,
            totals.denied,
            total_ms,
            total_bytes,
        ]
    };
    let mut sum = [0; 6];
    for part in parts {
        sum = std::array::from_fn(|index| sum[index] + counts(part)[index]);
    }
    assert_eq!(sum, counts(whole));
}

fn assert_tools_agree(replica: &Replica, filter: &Filter, report: &ToolReport, starts: &[i64]) {
    for row in report.rows.iter().take(3) {
        let detail = tool(replica, filter.clone(), &row.tool.name);
        assert_eq!(detail.period, report.period);
        assert_eq!(detail.totals, row.totals);
        assert_same_counts(
            detail.over_time.buckets.iter().map(|bucket| &bucket.totals),
            &row.totals,
        );
        if detail.descriptors.total == detail.descriptors.first.len() as u64 {
            assert_same_counts(detail.descriptors.first.iter().map(|row| &row.totals), &row.totals);
        }
        let buckets = detail.over_time.buckets.iter();
        assert_eq!(buckets.map(|bucket| bucket.starts_at).collect::<Vec<_>>(), starts);

        let finished = row.totals.succeeded + row.totals.failed;
        for (list, total) in [
            (CallList::Slowest, finished),
            (CallList::Failed, row.totals.failed),
            (CallList::Denied, row.totals.denied),
        ] {
            let request = ToolRequest {
                calls: list,
                ..tool_request(filter.clone(), &row.tool.name)
            };
            let listed = replica.tool(&request).unwrap().calls;
            assert_eq!(listed.total, total, "{list:?}");
            assert_eq!(listed.first.len() as u64, total.min(FirstOf::<()>::MOST as u64));
        }
        let slowest = &detail.calls.first;
        assert!(slowest.is_sorted_by(|one, next| one.elapsed_ms >= next.elapsed_ms));
        let slowest = slowest.first().and_then(|call| call.elapsed_ms);
        assert!(slowest >= row.totals.time.map(|time| time.p95_ms));

        for of_descriptor in detail.descriptors.first.iter().take(2) {
            let Some(descriptor) = &of_descriptor.descriptor else {
                continue;
            };
            let narrower = detail_of_descriptor(replica, filter.clone(), &row.tool.name, descriptor);
            assert_eq!(narrower.descriptors, detail.descriptors);
            assert_eq!(narrower.totals, of_descriptor.totals);
            let buckets = narrower.over_time.buckets.iter().map(|bucket| &bucket.totals);
            assert_same_counts(buckets, &of_descriptor.totals);
            let mut slowest = narrower.calls.first.iter();
            assert!(slowest.all(|call| call.descriptor.as_ref() == Some(descriptor)));
        }
    }
}

fn assert_findings_agree(efficiency: &Efficiency, page: &SessionPage, details: &Details, work: &Work, filter: &Filter) {
    let period = efficiency.period.unwrap();
    let start = |date: Date| date.in_tz(LONDON).unwrap().timestamp().as_millisecond();
    let range = start(period.first)..start(period.last.tomorrow().unwrap());
    assert_filtered(efficiency, details, page, &range, work, filter);
}

fn assert_efficiency_agrees(buckets: &[EfficiencyBucket], overview: &Overview, tools: &ToolReport) {
    let starts = overview.cost_over_time.buckets.iter().map(|bucket| bucket.starts_at);
    assert!(buckets.iter().map(|bucket| bucket.starts_at).eq(starts));
    assert_eq!(
        total(buckets.iter().map(|bucket| bucket.tokens)),
        overview.totals.usage.tokens
    );
    let calls = |count: fn(&EfficiencyBucket) -> u64| buckets.iter().map(count).sum::<u64>();
    assert_eq!(calls(|bucket| bucket.succeeded_tool_calls), tools.total.succeeded);
    assert_eq!(calls(|bucket| bucket.failed_tool_calls), tools.total.failed);
}

#[test]
fn every_request_gives_the_same_numbers_for_the_same_filter() {
    let (fixture, replica) = dataset();
    let all_time = Filter::new(LONDON, DateRange::default());
    let sessions = sessions(&replica, all_time.clone()).rows.into_iter();
    let details = sessions.map(|row| (row.session.clone(), detail(&fixture, &row.session.id)));
    let details = details.collect();
    let of_all_time = efficiency(&fixture, &replica, all_time);
    assert!(of_all_time.findings().total > FirstOf::<Finding>::MOST as u64);
    let mut subagents = of_all_time.sessions.iter().flat_map(|session| &session.subagents);
    assert!(subagents.any(|subagent| subagent.subagent_type.is_some()));
    let work = Work::read(&fixture);
    for filter in filters(&replica) {
        let overview = overview(&replica, filter.clone());
        assert!(overview.totals.sessions > 0, "{filter:?}");
        let by_cost = (SessionColumn::Cost, Direction::Descending);
        let page = pages(&replica, &filter, by_cost, PAGE);
        assert_sessions_agree(&replica, &filter, &page, &overview);

        let by_tool = tool_report(&replica, filter.clone());
        let calls = page.rows.iter().map(|row| row.tool_calls).sum::<u64>();
        let failures = page.rows.iter().map(|row| row.failed_tool_calls).sum::<u64>();
        if filter.dates == DateRange::default() && filter.weekdays.is_empty() {
            assert_eq!((calls, failures), (by_tool.total.calls, by_tool.total.failed));
        } else {
            // A call can start in the period or hour though no message of its session did.
            assert!(calls <= by_tool.total.calls);
        }

        let efficiency = efficiency(&fixture, &replica, filter.clone());
        assert_eq!(efficiency.period, overview.period);
        assert_findings_agree(&efficiency, &page, &details, &work, &filter);
        assert_efficiency_agrees(&efficiency.buckets, &overview, &by_tool);
        let starts: Vec<_> = efficiency.buckets.iter().map(|bucket| bucket.starts_at).collect();
        assert_tools_agree(&replica, &filter, &by_tool, &starts);
    }
}

#[test]
fn every_compaction_counts_once() {
    let (fixture, replica) = dataset();
    let recorded: u64 = replica
        .connection
        .query_row("SELECT count(*) FROM compaction", [], |row| row.get(0))
        .unwrap();
    let all_time = Filter::new(LONDON, DateRange::default());
    let of_sources = Filter {
        sources: lustrum_dataset::sources().map(|source| source.name).to_vec(),
        ..all_time.clone()
    };
    assert!(recorded > 0);
    for filter in [all_time, of_sources] {
        assert_eq!(efficiency(&fixture, &replica, filter).compactions.total, recorded);
    }
}

#[test]
fn pages_give_each_session_exactly_once_in_every_order() {
    let (_fixture, replica) = dataset();
    let all_time = Filter::new(LONDON, DateRange::default());
    let expected = overview(&replica, all_time.clone()).totals.sessions;
    assert!(expected > u64::from(PAGE));
    let mut rows = None;
    for order in every_order() {
        let page = pages(&replica, &all_time, order, PAGE);
        let ids: BTreeSet<_> = page.rows.iter().map(|row| row.session.clone()).collect();
        assert_eq!(
            (page.rows.len() as u64, ids.len() as u64),
            (expected, expected),
            "{order:?}"
        );
        let mut sorted = page.rows;
        sorted.sort_by(|one, other| one.session.cmp(&other.session));
        assert_eq!(*rows.get_or_insert_with(|| sorted.clone()), sorted, "{order:?}");
    }
}
