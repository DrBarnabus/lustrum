use std::collections::{HashMap, hash_map::Entry};

use duckdb::Connection;
use lustrum_model::{
    BucketSize, Compactions, Efficiency, EfficiencyBucket, EfficiencyRequest, Rule, RuleFindings, SessionCompaction,
};
use lustrum_store::Snapshot;

use super::{
    activity::{self, Compaction},
    bucket_size,
    calendar::Calendar,
    findings::{findings, in_time, named_sessions, thread},
    grouping::id_list,
    recorded, resolve,
    selection::Selection,
    tools,
    usage::Usage,
};
use crate::QueryError;

pub fn efficiency(
    connection: &Connection,
    main_database: Snapshot<'_>,
    request: &EfficiencyRequest,
) -> Result<Efficiency, QueryError> {
    let filter = &request.filter;
    let calendar = Calendar::new(&filter.time_zone)?;
    let recorded = recorded(connection, &calendar)?;
    let Some(period) = resolve(filter.dates, recorded)? else {
        return Ok(Efficiency {
            period: None,
            bucket_size: BucketSize::Day,
            buckets: Vec::new(),
            compactions: Compactions::default(),
            by_rule: Rule::ALL.iter().copied().map(RuleFindings::none).collect(),
            sessions_with_findings: 0,
            tools: Vec::new(),
            sessions: Vec::new(),
        });
    };
    let range = calendar.range(period)?;
    let bucket_size = bucket_size(period);
    let starts = calendar.buckets(period, bucket_size)?;

    // A finding can involve something from long before or after the period.
    let everything = recorded.map_or_else(|| Ok(range.clone()), |recorded| calendar.range(recorded))?;
    let selection = Selection::create(connection, filter, &calendar, &everything)?;
    let usage = Usage::read(connection, &selection, None, &starts, range.end)?;
    let counted = usage.sessions();
    let ids = id_list(counted.iter().copied().map(Some));
    let mut compactions = activity::compactions(connection, &selection, &range, ids.clone())?;
    let of_sessions = compactions.iter().filter(|one| counted.contains(&one.session_id));
    let findings = findings(connection, &main_database, &selection, ids, of_sessions, &range)?;
    compactions.retain(|one| one.passes_filter && range.contains(&one.occurred_at));
    let compactions = listed(&main_database, compactions)?;
    let of_rules = findings.by_rule.iter().flat_map(|of_rule| &of_rule.findings.first);
    let sessions = named_sessions(&main_database, of_rules, &compactions.latest)?;
    drop(main_database);
    let used = usage.by_bucket()?;
    let outcomes = tools::outcomes(connection, &selection, &range, &starts)?;

    Ok(Efficiency {
        period: Some(period),
        bucket_size,
        buckets: starts
            .iter()
            .map(|starts_at| {
                let outcomes = outcomes.get(starts_at).copied().unwrap_or_default();
                EfficiencyBucket {
                    starts_at: *starts_at,
                    tokens: used
                        .get(starts_at)
                        .map(|totals| totals.usage.tokens)
                        .unwrap_or_default(),
                    succeeded_tool_calls: outcomes.succeeded,
                    failed_tool_calls: outcomes.failed,
                }
            })
            .collect(),
        compactions,
        by_rule: findings.by_rule,
        sessions_with_findings: findings.sessions_with_findings,
        tools: findings.tools,
        sessions,
    })
}

fn listed(main_database: &Snapshot<'_>, mut compactions: Vec<Compaction>) -> Result<Compactions, QueryError> {
    let total = compactions.len() as u64;
    let median_tokens_before = median_size(&compactions);
    compactions.sort_by(|one, other| in_time(one).cmp(&in_time(other)));
    compactions.drain(..compactions.len().saturating_sub(Compactions::MOST));

    let mut names = HashMap::new();
    let latest = compactions.into_iter().map(|compaction| {
        let names = match names.entry(compaction.session_id) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(unknown) => unknown.insert(main_database.names_of_session(compaction.session_id)?),
        };
        Ok(SessionCompaction {
            session: names.session.clone(),
            thread: thread(names, compaction.thread_id)?.clone(),
            id: compaction.external_id,
            occurred_at: compaction.occurred_at,
            triggered_by: compaction.triggered_by,
            tokens_before: compaction.tokens_before,
            tokens_after: compaction.tokens_after,
        })
    });
    Ok(Compactions {
        total,
        median_tokens_before,
        latest: latest.collect::<Result<_, QueryError>>()?,
    })
}

/// The smallest size that at least half of them don't exceed, as for the times of tool calls.
fn median_size(compactions: &[Compaction]) -> Option<u64> {
    let mut sizes: Vec<_> = compactions
        .iter()
        .filter_map(|compaction| compaction.tokens_before)
        .collect();
    sizes.sort_unstable();
    sizes.get(sizes.len().checked_sub(1)? / 2).copied()
}
