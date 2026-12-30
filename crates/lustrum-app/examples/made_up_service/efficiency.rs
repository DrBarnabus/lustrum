//! The made-up numbers of Efficiency.

use jiff::{Timestamp as Moment, ToSpan, civil::date, tz::TimeZone};
use lustrum_model::{
    Avoidable, BucketSize, Compactions, Efficiency, EfficiencyBucket, Evidence, Finding, FirstOf, Involved,
    NamedSession, NamedSubagent, Period, Project, Rule, RuleFindings, SessionCompaction, SessionDetail, SessionKey,
    ThreadId, Timestamp, Tokens, Tool, ToolKind,
};

const CENT: u64 = 10_000_000;
const MINUTE: Timestamp = 60_000;
/// More than an answer lists.
const LOW_CACHE_HITS: u64 = 172;

/// Title, project, and the type of its subagent.
const SESSIONS: [(&str, &str, &str); 7] = [
    (
        "Rebuild the search index in the background",
        "harbour-docs",
        "general-purpose",
    ),
    (
        "Split the pairing service from the gateway",
        "lantern-api",
        "code-reviewer",
    ),
    ("Draw the harbour map from vector tiles", "tidewater", "general-purpose"),
    ("Find why the nightly import doubles rows", "tidewater", "Explore"),
    ("Check every link in the handbook", "harbour-docs", "Explore"),
    (
        "Rename every configuration key of the gateway, its tests and its handbook, and keep the old ones as aliases until the spring release",
        "lantern-api",
        "documentation-reviewer-for-the-handbook",
    ),
    ("", "tidewater", "general-purpose"),
];
const LONG_SESSION: usize = 5;
const UNTITLED_SESSION: usize = 6;

/// The findings and compactions of this session among those of others.
pub fn efficiency(session: &SessionDetail) -> Efficiency {
    let mut answer = with_findings(session);
    let own = session.threads.iter().flat_map(|thread| {
        thread.compactions.iter().map(|compaction| SessionCompaction {
            session: session.summary.session.clone(),
            thread: thread.thread.clone(),
            id: compaction.id.clone(),
            occurred_at: compaction.occurred_at,
            triggered_by: Some("auto".to_owned()),
            tokens_before: compaction.tokens_before,
            tokens_after: compaction.tokens_after,
        })
    });
    answer.compactions = compactions(own.chain(others_compactions(22)).collect());
    answer
}

/// More compactions than an answer lists, some of them without a size.
pub fn many_compactions(session: &SessionDetail) -> Efficiency {
    let mut latest: Vec<_> = others_compactions(1_234).collect();
    for compaction in latest.iter_mut().step_by(100) {
        compaction.tokens_before = None;
    }
    Efficiency {
        compactions: compactions(latest),
        ..efficiency(session)
    }
}

pub fn compactions(mut all: Vec<SessionCompaction>) -> Compactions {
    let mut sizes: Vec<_> = all.iter().filter_map(|compaction| compaction.tokens_before).collect();
    sizes.sort_unstable();
    all.sort_by_key(|compaction| compaction.occurred_at);
    let total = all.len();
    Compactions {
        total: total as u64,
        median_tokens_before: sizes.get(sizes.len() / 2).copied(),
        latest: all.split_off(total.saturating_sub(Compactions::MOST)),
    }
}

/// Spread over the 30 days, without a pattern that could be seen.
fn others_compactions(count: u64) -> impl Iterator<Item = SessionCompaction> {
    const MINUTES: i64 = 29 * 24 * 60;
    (0..count).map(move |number| {
        let mixed = (number + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32;
        let session = number as usize % SESSIONS.len();
        let is_main = mixed % 5 < 3;
        let size = if is_main { 291_000 } else { 162_000 };
        SessionCompaction {
            session: key(session),
            thread: if is_main {
                ThreadId::Main
            } else {
                ThreadId::Subagent(subagent(session))
            },
            id: format!("compaction-{number}"),
            occurred_at: at(900 - mixed as i64 % MINUTES),
            triggered_by: Some(if mixed % 9 == 0 { "manual" } else { "auto" }.to_owned()),
            tokens_before: Some(size + mixed % 18_000),
            tokens_after: Some(24_000 + mixed % 4_000),
        }
    })
}

fn with_findings(session: &SessionDetail) -> Efficiency {
    let mut findings = session.findings.first.clone();
    findings.extend(low_cache_hits());
    findings.extend(others());
    let mut tools: Vec<_> = session.tools.iter().map(|row| row.tool.clone()).collect();
    tools.push(Tool {
        name: "mcp__fruit_bowl__pick_the_ripest".to_owned(),
        kind: ToolKind::Mcp,
        mcp_server: Some("fruit_bowl".to_owned()),
    });
    tools.retain(|tool| {
        findings
            .iter()
            .any(|finding| finding.evidence.tool() == Some(&tool.name))
    });
    tools.sort_by(|one, other| one.name.cmp(&other.name));
    let mut sessions: Vec<_> = SESSIONS.iter().enumerate().map(named).collect();
    let summary = &session.summary;
    sessions.push(NamedSession {
        session: summary.session.clone(),
        title: summary.title.clone(),
        project: summary.project.clone(),
        subagents: Vec::new(),
    });
    sessions.sort_by(|one, other| one.session.cmp(&other.session));
    of(findings, tools, sessions)
}

pub fn without_findings() -> Efficiency {
    of(Vec::new(), Vec::new(), Vec::new())
}

pub fn nothing() -> Efficiency {
    Efficiency {
        buckets: Vec::new(),
        ..without_findings()
    }
}

/// An answer with these findings, in which each rule counts its own.
pub fn of(findings: Vec<Finding>, tools: Vec<Tool>, sessions: Vec<NamedSession>) -> Efficiency {
    let mut with_findings: Vec<_> = findings.iter().map(|finding| &finding.session).collect();
    with_findings.sort();
    with_findings.dedup();
    Efficiency {
        period: Some(Period {
            first: date(2026, 11, 30),
            last: date(2026, 12, 29),
        }),
        bucket_size: BucketSize::Day,
        buckets: buckets(),
        compactions: Compactions::default(),
        sessions_with_findings: with_findings.len() as u64,
        by_rule: Rule::ALL.iter().map(|&rule| of_rule(rule, &findings)).collect(),
        tools,
        sessions,
    }
}

fn of_rule(rule: Rule, findings: &[Finding]) -> RuleFindings {
    let found = findings.iter().filter(|finding| finding.evidence.rule() == rule);
    let mut found: Vec<_> = found.cloned().collect();
    found.sort_by(Finding::compare);
    let mut sessions: Vec<_> = found.iter().map(|finding| finding.session.clone()).collect();
    sessions.sort();
    sessions.dedup();
    let costs = found.iter().map(|finding| finding.avoidable_nanodollars);
    let avoidable = Avoidable {
        nanodollars: costs.clone().flatten().sum(),
        unpriced_findings: costs.filter(Option::is_none).count() as u64,
    };
    RuleFindings {
        rule,
        sessions: sessions.len() as u64,
        findings: FirstOf::new(found.into_iter()),
        avoidable: rule.has_cost().then_some(avoidable),
    }
}

fn buckets() -> Vec<EfficiencyBucket> {
    let days = date(2026, 11, 30).series(1.day()).take(30);
    days.enumerate()
        .map(|(number, day)| {
            let number = number as u64;
            // Nobody worked on these days.
            let is_quiet = [6, 13, 20, 21, 27].contains(&number);
            let context = if is_quiet {
                0
            } else {
                40_000_000 + number * 1_300_000 % 17_000_000
            };
            let missed_permille = if number == 17 { 154 } else { 30 + number * 7 % 25 };
            let missed = context * missed_permille / 1000;
            let starts_at = TimeZone::UTC.to_timestamp(day.at(0, 0, 0, 0));
            EfficiencyBucket {
                starts_at: starts_at.map(Moment::as_millisecond).unwrap_or_default(),
                tokens: Tokens {
                    cache_read: context - missed,
                    cache_write_5m: missed,
                    ..Tokens::default()
                },
                succeeded_tool_calls: if is_quiet { 0 } else { 180 + number * 37 % 120 },
                failed_tool_calls: match number {
                    _ if is_quiet => 0,
                    22 => 8,
                    _ => number * 5 % 5 + number % 4,
                },
            }
        })
        .collect()
}

fn key(number: usize) -> SessionKey {
    SessionKey {
        agent_type: "claude-code".to_owned(),
        id: format!("inefficient-{number}"),
    }
}

fn subagent(number: usize) -> String {
    format!("subagent-{number}")
}

fn named((number, (title, project, subagent_type)): (usize, &(&str, &str, &str))) -> NamedSession {
    NamedSession {
        session: key(number),
        title: (!title.is_empty()).then(|| (*title).to_owned()),
        project: Some(Project {
            root_path: format!("/home/dev/{project}"),
            host: None,
            display_name: (*project).to_owned(),
        }),
        subagents: (number..LOW_CACHE_HITS as usize)
            .step_by(SESSIONS.len())
            .map(|agent| NamedSubagent {
                id: subagent(agent),
                subagent_type: Some((*subagent_type).to_owned()),
            })
            .collect(),
    }
}

/// Minutes from the start of 29 December 2026.
fn at(minutes: i64) -> Timestamp {
    let day = TimeZone::UTC.to_timestamp(date(2026, 12, 29).at(0, 0, 0, 0));
    day.map(Moment::as_millisecond).unwrap_or_default() + minutes * MINUTE
}

/// As if what is involved had come in equal steps.
pub fn finding(
    session: SessionKey,
    thread: Option<ThreadId>,
    evidence: Evidence,
    [first_at, last_at]: [Timestamp; 2],
    avoidable_nanodollars: Option<u64>,
) -> Finding {
    let count = evidence.count().min(20) as i64;
    let involved = (0..count).map(|number| {
        let occurred_at = first_at + (last_at - first_at) * number / (count - 1).max(1);
        Involved {
            thread: thread.clone().unwrap_or(ThreadId::Main),
            id: format!("{}-{occurred_at}-{number}", evidence.rule().name()),
            occurred_at,
        }
    });
    Finding {
        session,
        involved: involved.collect(),
        thread,
        evidence,
        first_at,
        last_at,
        avoidable_nanodollars,
    }
}

fn low_cache_hits() -> impl Iterator<Item = Finding> {
    (0..LOW_CACHE_HITS - 1).map(|number| {
        let session = number as usize % SESSIONS.len();
        let messages = match number {
            0 => 12,
            1 => 7,
            2 => 3,
            3 => 2,
            number => 1 + (number * 5) % 9,
        };
        let late = match number {
            0 => messages - 1,
            3 => 0,
            number if number % 4 == 0 => messages / 2,
            _ => messages,
        };
        let hours = if number % 5 == 2 { late } else { late * (number % 7 / 6) };
        let evidence = Evidence::LowCacheHit {
            messages,
            cache_read_tokens: messages * 16_000,
            uncached_tokens: messages * 190_000,
            after_5m_lifetime: late - hours,
            after_1h_lifetime: hours,
        };
        // A thread never has more than one of these.
        let thread = if session as u64 == number && number % 3 == 2 {
            ThreadId::Main
        } else {
            ThreadId::Subagent(subagent(number as usize))
        };
        let began = at(662 - number as i64 * 231);
        let ended = began + (messages as i64 - 1) * 23 * MINUTE;
        let cost = 2184 * CENT * 10 / (10 + number * 3);
        let has_price = number % 57 != 5;
        finding(
            key(session),
            Some(thread),
            evidence,
            [began, ended],
            has_price.then_some(cost),
        )
    })
}

fn others() -> Vec<Finding> {
    let main = Some(ThreadId::Main);
    let of_subagent = |session| Some(ThreadId::Subagent(subagent(session)));
    let slow = |tool: &str, descriptor: &str, calls, longest_ms| Evidence::SlowTool {
        tool: tool.to_owned(),
        descriptor: Some(descriptor.to_owned()),
        calls,
        longest_ms,
        total_ms: longest_ms * calls * 3 / 4,
    };
    let large = |tool: &str, results, largest_bytes| Evidence::OversizedResult {
        tool: tool.to_owned(),
        results,
        largest_bytes,
        total_bytes: largest_bytes * results * 3 / 4,
    };
    let failed = |tool: &str, descriptor: &str, failures| Evidence::RepeatedFailure {
        tool: tool.to_owned(),
        descriptor: Some(descriptor.to_owned()),
        failures,
    };
    let made = [
        (
            0,
            main.clone(),
            slow("Bash", "cargo build", 3, 382_000),
            [-7_938, -7_905],
        ),
        (
            1,
            of_subagent(1),
            slow("Bash", "cargo test", 2, 211_000),
            [-29_410, -29_380],
        ),
        (2, main.clone(), slow("Bash", "Bash", 1, 128_000), [871, 871]),
        (
            LONG_SESSION,
            of_subagent(LONG_SESSION),
            slow(
                "mcp__fruit_bowl__pick_the_ripest",
                "mcp__fruit_bowl__pick_the_ripest",
                4,
                611_000,
            ),
            [-3_010, -1_400],
        ),
        (4, of_subagent(4), large("Read", 1, 674_000), [-39_454, -39_454]),
        (
            UNTITLED_SESSION,
            main.clone(),
            large("Bash", 5, 340_000),
            [-10_020, -9_875],
        ),
        (3, main.clone(), failed("Bash", "cargo test", 5), [-19_300, -19_279]),
        (
            LONG_SESSION,
            of_subagent(LONG_SESSION),
            failed(
                "Edit",
                "/home/dev/lantern-api/services/gateway/configuration/compatibility/aliases_of_renamed_configuration_keys.rs",
                4,
            ),
            [-2_990, -2_951],
        ),
        (
            0,
            None,
            Evidence::ContextPressure {
                compactions: 4,
                in_subagents: 1,
                largest_tokens_before: Some(304_000),
            },
            [-7_980, -7_702],
        ),
    ];
    made.into_iter()
        .map(|(session, thread, evidence, times)| finding(key(session), thread, evidence, times.map(at), None))
        .collect()
}
