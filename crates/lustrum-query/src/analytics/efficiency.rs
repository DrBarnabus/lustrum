use duckdb::Connection;
use lustrum_model::{BucketSize, Efficiency, EfficiencyBucket, EfficiencyRequest, FirstOf, Timestamp};
use lustrum_store::Snapshot;

use super::{
    activity::{self, Compaction},
    bucket_size,
    calendar::Calendar,
    findings::{findings, named_sessions},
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
            findings: FirstOf::new([].into_iter()),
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
    let sessions = named_sessions(&main_database, &findings.first)?;
    drop(main_database);
    compactions.retain(|one| one.passes_filter && range.contains(&one.occurred_at));
    let used = usage.by_bucket()?;
    let outcomes = tools::outcomes(connection, &selection, &range, &starts)?;

    let buckets = starts.iter().zip(by_bucket(&compactions, &starts));
    Ok(Efficiency {
        period: Some(period),
        bucket_size,
        buckets: buckets
            .map(|(starts_at, compactions)| {
                let outcomes = outcomes.get(starts_at).copied().unwrap_or_default();
                EfficiencyBucket {
                    starts_at: *starts_at,
                    tokens: used
                        .get(starts_at)
                        .map(|totals| totals.usage.tokens)
                        .unwrap_or_default(),
                    compactions: compactions.len() as u64,
                    median_tokens_before_compaction: median_size(&compactions),
                    succeeded_tool_calls: outcomes.succeeded,
                    failed_tool_calls: outcomes.failed,
                }
            })
            .collect(),
        findings,
        sessions,
    })
}

fn by_bucket<'a>(compactions: &'a [Compaction], starts: &[Timestamp]) -> Vec<Vec<&'a Compaction>> {
    let mut buckets = vec![Vec::new(); starts.len()];
    for compaction in compactions {
        let bucket = starts.partition_point(|&start| start <= compaction.occurred_at);
        if let Some(bucket) = bucket.checked_sub(1).and_then(|bucket| buckets.get_mut(bucket)) {
            bucket.push(compaction);
        }
    }
    buckets
}

/// The smallest size that at least half of them don't exceed, as for the times of tool calls.
fn median_size(compactions: &[&Compaction]) -> Option<u64> {
    let mut sizes: Vec<_> = compactions
        .iter()
        .filter_map(|compaction| compaction.tokens_before)
        .collect();
    sizes.sort_unstable();
    sizes.get(sizes.len().checked_sub(1)? / 2).copied()
}
