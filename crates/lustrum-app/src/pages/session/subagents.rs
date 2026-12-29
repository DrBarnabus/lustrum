//! The subagents of a session, by type if there are too many to read one by one.

use std::{cmp::Reverse, collections::HashMap};

use lustrum_model::{Cost, SessionDetail, ThreadDetail, ThreadId};

pub struct Group<'a> {
    pub subagent_type: Option<&'a str>,
    /// The most costly first.
    pub agents: Vec<&'a ThreadDetail>,
    /// Their own, without the subagents that they started, so that nothing counts twice.
    pub cost: Cost,
    pub active_ms: u64,
}

pub fn subagents(session: &SessionDetail) -> impl Iterator<Item = &ThreadDetail> {
    session.threads.iter().filter(|thread| thread.thread != ThreadId::Main)
}

pub fn own_cost<'a>(threads: impl IntoIterator<Item = &'a ThreadDetail>) -> Cost {
    let mut sum = Cost {
        nanodollars: None,
        unpriced_tokens: 0,
    };
    let mut is_empty = true;
    for thread in threads {
        is_empty = false;
        let cost = thread.usage.cost;
        sum.unpriced_tokens = sum.unpriced_tokens.saturating_add(cost.unpriced_tokens);
        let both = [sum.nanodollars, cost.nanodollars];
        sum.nanodollars = both.into_iter().flatten().reduce(u64::saturating_add);
    }
    if is_empty { Cost::ZERO } else { sum }
}

/// The most costly type first.
pub fn groups(session: &SessionDetail) -> Vec<Group<'_>> {
    let mut by_type: HashMap<Option<&str>, Vec<&ThreadDetail>> = HashMap::new();
    for thread in subagents(session) {
        by_type.entry(thread.subagent_type.as_deref()).or_default().push(thread);
    }
    let mut groups: Vec<_> = by_type
        .into_iter()
        .map(|(subagent_type, mut agents)| {
            agents.sort_by_key(|agent| Reverse(agent.usage_with_subagents.cost.nanodollars));
            Group {
                subagent_type,
                cost: own_cost(agents.iter().copied()),
                active_ms: agents.iter().map(|agent| agent.active_ms).sum(),
                agents,
            }
        })
        .collect();
    groups.sort_by_key(|group| (Reverse(group.cost.nanodollars), group.subagent_type));
    groups
}
