//! How a finding is written, as text and as JSON.

use jiff::tz::TimeZone;
use lustrum_format::counted;
use lustrum_model::{self as model, Evidence, Rule, ThreadId};
use serde::Serialize;

use crate::{
    dates::{self, LONG_TIME, SHORT_TIME},
    format,
    output::{self, Block, List, More, Tone},
    spent,
};

/// A subagent, in JSON output. The main thread is `null` where one is expected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Subagent {
    /// `None` if it isn't known.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub id: String,
}

impl Subagent {
    pub fn of(thread: &ThreadId, kind_of: impl Fn(&ThreadId) -> Option<String>) -> Option<Self> {
        match thread {
            ThreadId::Main => None,
            ThreadId::Subagent(id) => Some(Self {
                kind: kind_of(thread),
                id: id.clone(),
            }),
        }
    }
}

/// What a thread is called in text output.
pub fn thread_name(subagent: Option<&Subagent>) -> String {
    match subagent {
        None => "main thread".to_owned(),
        Some(Subagent { kind: Some(kind), id }) => format!("subagent {kind} {id}"),
        Some(Subagent { kind: None, id }) => format!("subagent {id}"),
    }
}

/// The findings that are shown, with what each of their rules looks for.
#[derive(Debug, Serialize)]
pub struct Findings {
    pub total: u64,
    pub is_complete: bool,
    pub items: Vec<Finding>,
    pub rules: Vec<Described>,
    #[serde(skip)]
    is_cut_by_limit: bool,
}

#[derive(Debug, Serialize)]
pub struct Described {
    pub rule: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    /// The session that it is in, where that isn't said otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<Session>,
    pub rule: &'static str,
    /// `None` if it is about the session as a whole.
    pub thread: Option<Thread>,
    pub first_at: Option<String>,
    pub last_at: Option<String>,
    pub evidence: Numbers,
    /// The most that could have been saved. `None` if the rule has no cost, or if a price isn't known. It is that of
    /// the whole finding, even where only part of it is in the period or passes the filter.
    pub max_avoidable_cost_usd: Option<f64>,
    /// Those that weigh most, if there are too many to list.
    pub involved: List<Involved>,
    #[serde(skip)]
    found: model::Finding,
    #[serde(skip)]
    is_of_shell: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Session {
    pub agent_type: String,
    pub id: String,
}

#[derive(Debug, Serialize)]
pub struct Thread {
    pub subagent: Option<Subagent>,
}

#[derive(Debug, Serialize)]
pub struct Involved {
    pub subagent: Option<Subagent>,
    /// The agent's own ID for the call, message or compaction.
    pub id: String,
    pub occurred_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Numbers {
    RepeatedFailure {
        tool: String,
        descriptor: Option<String>,
        is_descriptor_known: bool,
        failures: u64,
    },
    OversizedResult {
        tool: String,
        results: u64,
        largest_bytes: u64,
        total_bytes: u64,
    },
    RepeatedRead {
        path: String,
        reads: u64,
        /// Of each one.
        result_bytes: u64,
    },
    LowCacheHit {
        messages: u64,
        cache_read_tokens: u64,
        uncached_tokens: u64,
        /// How many of the messages began longer after the one before them than the cache is kept, for 5 minutes and
        /// for an hour.
        after_5m_lifetime: u64,
        after_1h_lifetime: u64,
    },
    ContextPressure {
        compactions: u64,
        in_subagents: u64,
        largest_tokens_before: Option<u64>,
    },
    SlowTool {
        tool: String,
        descriptor: Option<String>,
        is_descriptor_known: bool,
        calls: u64,
        longest_ms: u64,
        total_ms: u64,
    },
}

impl Findings {
    /// `kind_of` gives the type of a subagent.
    pub fn new(
        found: model::FirstOf<model::Finding>,
        limit: usize,
        is_shell: impl Fn(&str) -> bool,
        kind_of: impl Fn(&model::SessionKey, &ThreadId) -> Option<String>,
    ) -> Self {
        let model::FirstOf { total, first } = found;
        let is_cut_by_limit = first.len() > limit;
        let shown: Vec<_> = first.into_iter().take(limit).collect();
        let mut rules: Vec<Rule> = shown.iter().map(|finding| finding.evidence.rule()).collect();
        rules.sort_unstable();
        rules.dedup();
        Self {
            total,
            is_complete: shown.len() as u64 >= total,
            is_cut_by_limit,
            items: shown
                .into_iter()
                .map(|found| {
                    let session = found.session.clone();
                    let is_of_shell = found.evidence.tool().is_some_and(&is_shell);
                    Finding::new(found, is_of_shell, &|thread| kind_of(&session, thread))
                })
                .collect(),
            rules: rules
                .into_iter()
                .map(|rule| Described {
                    rule: rule.name(),
                    description: rule.description(),
                })
                .collect(),
        }
    }

    /// Has each finding say which session it is in.
    pub fn name_sessions(&mut self) {
        for finding in &mut self.items {
            let model::SessionKey { agent_type, id } = finding.found.session.clone();
            finding.session = Some(Session { agent_type, id });
        }
    }

    /// Those of one session, which has been said.
    pub fn blocks(&self, zone: &TimeZone) -> Vec<Block> {
        if self.total == 0 {
            return vec![Block::Line(Tone::Plain, "no findings".to_owned())];
        }
        let mut blocks = vec![Block::Line(Tone::Heading, "findings:".to_owned())];
        let lines = self.items.iter().map(|finding| finding.line(zone, SHORT_TIME));
        blocks.extend(lines.map(|line| Block::Line(Tone::Plain, line)));
        let more = More::of_service_list(self.total, self.is_cut_by_limit);
        let left_out = (self.omitted() > 0).then(|| output::left_out(self.omitted(), more));
        self.end_blocks(left_out, &mut blocks);
        blocks
    }

    /// The sessions of those listed, each once, in the order of the first finding of each.
    pub fn session_keys(&self) -> Vec<&model::SessionKey> {
        let mut keys = Vec::new();
        for finding in &self.items {
            if !keys.contains(&&finding.found.session) {
                keys.push(&finding.found.session);
            }
        }
        keys
    }

    /// Those of any number of sessions, under the ID of each, so that it is written once. A session comes where the
    /// first of its findings does. Dates have their year, because the sessions can be far apart.
    pub fn blocks_by_session(
        &self,
        zone: &TimeZone,
        is_of_one_session: bool,
        heading: impl Fn(&model::SessionKey) -> String,
    ) -> Vec<Block> {
        let mut sessions: Vec<(&model::SessionKey, Vec<String>)> = Vec::new();
        for finding in &self.items {
            let key = &finding.found.session;
            let line = finding.line(zone, LONG_TIME);
            match sessions.iter_mut().find(|(session, _)| *session == key) {
                Some((_, lines)) => lines.push(line),
                None => sessions.push((key, vec![line])),
            }
        }
        let mut blocks = Vec::new();
        for (session, lines) in sessions {
            blocks.push(Block::Line(Tone::Heading, heading(session)));
            blocks.extend(lines.into_iter().map(|line| Block::Line(Tone::Plain, line)));
        }
        let omitted = self.omitted();
        let left_out = (omitted > 0).then(|| {
            let what = if omitted == 1 { "finding" } else { "findings" };
            let place = if is_of_one_session {
                ""
            } else {
                ", in these or other sessions"
            };
            let more = More::of_service_list(self.total, self.is_cut_by_limit);
            let others = if more == More::NotByLimit && !is_of_one_session {
                ", and a shorter period or a filter shows others"
            } else {
                ""
            };
            format!(
                "({} more {what}{place}; {}{others})",
                format::exact_count(omitted),
                more.hint()
            )
        });
        self.end_blocks(left_out, &mut blocks);
        blocks
    }

    fn omitted(&self) -> u64 {
        self.total.saturating_sub(self.items.len() as u64)
    }

    /// What is left out, and what the rules of those shown look for.
    fn end_blocks(&self, left_out: Option<String>, blocks: &mut Vec<Block>) {
        blocks.extend(left_out.map(|line| Block::Line(Tone::Plain, line)));
        blocks.push(Block::Line(Tone::Heading, "rules:".to_owned()));
        blocks.extend(
            self.rules
                .iter()
                .map(|described| Block::Line(Tone::Plain, format!("{}: {}", described.rule, described.description))),
        );
    }

    /// Whether any of them says what could have been saved.
    pub fn has_cost(&self) -> bool {
        self.items
            .iter()
            .any(|finding| finding.max_avoidable_cost_usd.is_some())
    }
}

impl Finding {
    fn new(found: model::Finding, is_of_shell: bool, kind_of: &impl Fn(&ThreadId) -> Option<String>) -> Self {
        let subagent = |thread: &ThreadId| Subagent::of(thread, kind_of);
        Self {
            session: None,
            rule: found.evidence.rule().name(),
            thread: found.thread.as_ref().map(|thread| Thread {
                subagent: subagent(thread),
            }),
            first_at: dates::utc(found.first_at),
            last_at: dates::utc(found.last_at),
            evidence: numbers_of(&found.evidence, is_of_shell),
            max_avoidable_cost_usd: found
                .avoidable_nanodollars
                .map(|nanodollars| spent::dollars(nanodollars as f64)),
            involved: List::new(
                found.evidence.count(),
                found
                    .involved
                    .iter()
                    .map(|involved| Involved {
                        subagent: subagent(&involved.thread),
                        id: involved.id.clone(),
                        occurred_at: dates::utc(involved.occurred_at),
                    })
                    .collect(),
            ),
            found,
            is_of_shell,
        }
    }

    fn line(&self, zone: &TimeZone, pattern: &str) -> String {
        let place = self.thread.as_ref().map_or_else(
            || "whole session".to_owned(),
            |thread| thread_name(thread.subagent.as_ref()),
        );
        let time = |at| dates::local(Some(at), zone, pattern);
        let (first, last) = (time(self.found.first_at), time(self.found.last_at));
        let when = if first == last {
            first
        } else {
            format!("{first} to {last}")
        };
        let mut line = format!(
            "- {}, {place}, {when}: {}",
            self.rule,
            in_words(&self.found.evidence, self.is_of_shell)
        );
        if self.found.evidence.rule() == Rule::LowCacheHit {
            let cost = self.found.avoidable_nanodollars.map_or_else(
                || "; what could have been saved isn't known".to_owned(),
                |cost| format!("; at most {} avoidable", format::money(cost)),
            );
            line.push_str(&cost);
        }
        line
    }
}

/// What a descriptor says about a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Descriptor<'a> {
    /// The tool has none.
    Absent,
    /// A shell command whose program isn't certain has the name of the shell, which is that of the tool.
    ShellName,
    Telling(&'a str),
}

impl<'a> Descriptor<'a> {
    pub fn of(is_shell: bool, tool: &str, descriptor: Option<&'a str>) -> Self {
        match descriptor {
            None => Self::Absent,
            Some(descriptor) if is_shell && descriptor == tool => Self::ShellName,
            Some(descriptor) => Self::Telling(descriptor),
        }
    }

    /// The `descriptor` and `is_descriptor_known` of JSON output.
    pub fn in_json(self) -> (Option<String>, bool) {
        match self {
            Self::Absent => (None, true),
            Self::ShellName => (None, false),
            Self::Telling(descriptor) => (Some(descriptor.to_owned()), true),
        }
    }
}

fn numbers_of(evidence: &Evidence, is_of_shell: bool) -> Numbers {
    match evidence.clone() {
        Evidence::RepeatedFailure {
            tool,
            descriptor,
            failures,
        } => {
            let (descriptor, is_descriptor_known) = Descriptor::of(is_of_shell, &tool, descriptor.as_deref()).in_json();
            Numbers::RepeatedFailure {
                tool,
                descriptor,
                is_descriptor_known,
                failures,
            }
        }
        Evidence::OversizedResult {
            tool,
            results,
            largest_bytes,
            total_bytes,
        } => Numbers::OversizedResult {
            tool,
            results,
            largest_bytes,
            total_bytes,
        },
        Evidence::RepeatedRead {
            path,
            reads,
            result_bytes,
        } => Numbers::RepeatedRead {
            path,
            reads,
            result_bytes,
        },
        Evidence::LowCacheHit {
            messages,
            cache_read_tokens,
            uncached_tokens,
            after_5m_lifetime,
            after_1h_lifetime,
        } => Numbers::LowCacheHit {
            messages,
            cache_read_tokens,
            uncached_tokens,
            after_5m_lifetime,
            after_1h_lifetime,
        },
        Evidence::ContextPressure {
            compactions,
            in_subagents,
            largest_tokens_before,
        } => Numbers::ContextPressure {
            compactions,
            in_subagents,
            largest_tokens_before,
        },
        Evidence::SlowTool {
            tool,
            descriptor,
            calls,
            longest_ms,
            total_ms,
        } => {
            let (descriptor, is_descriptor_known) = Descriptor::of(is_of_shell, &tool, descriptor.as_deref()).in_json();
            Numbers::SlowTool {
                tool,
                descriptor,
                is_descriptor_known,
                calls,
                longest_ms,
                total_ms,
            }
        }
    }
}

fn in_words(evidence: &Evidence, is_of_shell: bool) -> String {
    let call = |tool: &str, descriptor: &Option<String>| match Descriptor::of(is_of_shell, tool, descriptor.as_deref())
    {
        Descriptor::Absent => tool.to_owned(),
        Descriptor::ShellName => format!("{tool} (command not known)"),
        Descriptor::Telling(descriptor) => format!("{tool} `{descriptor}`"),
    };
    match evidence {
        Evidence::RepeatedFailure {
            tool,
            descriptor,
            failures,
        } => {
            let call_of = call(tool, descriptor);
            let failures = format::exact_count(*failures);
            // Those that are only alike in that may have been unlike calls, with other successes of the tool between.
            if matches!(
                Descriptor::of(is_of_shell, tool, descriptor.as_deref()),
                Descriptor::Telling(_)
            ) {
                format!("{call_of} failed {failures} times in a row")
            } else {
                format!("{call_of} failed {failures} times, with no success of a call like it in between")
            }
        }
        Evidence::OversizedResult {
            tool,
            results: 1,
            largest_bytes,
            ..
        } => format!("a result of {tool} was {}", format::size(*largest_bytes)),
        Evidence::OversizedResult {
            tool,
            results,
            largest_bytes,
            total_bytes,
        } => format!(
            "{} large results of {tool}, {} in all, the largest {}",
            format::exact_count(*results),
            format::size(*total_bytes),
            format::size(*largest_bytes)
        ),
        Evidence::RepeatedRead {
            path,
            reads,
            result_bytes,
        } => format!(
            "`{path}` was read {} times, {} each",
            format::exact_count(*reads),
            format::size(*result_bytes)
        ),
        Evidence::LowCacheHit {
            messages,
            cache_read_tokens,
            uncached_tokens,
            after_5m_lifetime,
            after_1h_lifetime,
        } => format!(
            "{} read {} of {} context tokens from the cache{}",
            counted(*messages, "message"),
            format::count(*cache_read_tokens),
            format::count(cache_read_tokens.saturating_add(*uncached_tokens)),
            after_lifetime(*messages, *after_5m_lifetime, *after_1h_lifetime)
        ),
        Evidence::ContextPressure {
            compactions,
            in_subagents,
            largest_tokens_before,
        } => {
            let mut words = format!("{} compactions", format::exact_count(*compactions));
            if *in_subagents > 0 {
                words = format!("{words}, {} of them in subagents", format::exact_count(*in_subagents));
            }
            if let Some(tokens) = largest_tokens_before {
                words = format!("{words}, at up to {} tokens", format::count(*tokens));
            }
            words
        }
        Evidence::SlowTool {
            tool,
            descriptor,
            calls: 1,
            longest_ms,
            ..
        } => format!("{} took {}", call(tool, descriptor), format::duration(*longest_ms)),
        Evidence::SlowTool {
            tool,
            descriptor,
            calls,
            longest_ms,
            total_ms,
        } => format!(
            "{} calls of {} took {} in all, the longest {}",
            format::exact_count(*calls),
            call(tool, descriptor),
            format::duration(*total_ms),
            format::duration(*longest_ms)
        ),
    }
}

/// How many of the messages began after the lifetime of the cache. Says nothing if none did, because it can also be that
/// no write to the cache is known.
fn after_lifetime(messages: u64, after_5m: u64, after_1h: u64) -> String {
    let after = after_5m.saturating_add(after_1h);
    let which = if messages == 1 {
        "and".to_owned()
    } else if after == messages {
        "all of them".to_owned()
    } else {
        format!("{} of them", format::exact_count(after))
    };
    match (after_5m, after_1h) {
        (0, 0) => String::new(),
        (_, 0) => format!(", {which} began over 5 minutes (the cache's lifetime) after the one before"),
        (0, _) => format!(", {which} began over 1 hour (the cache's lifetime) after the one before"),
        (after_5m, after_1h) => format!(
            ", {which} began after the cache's lifetime: {} over 5 minutes and {} over 1 hour after the one before",
            format::exact_count(after_5m),
            format::exact_count(after_1h)
        ),
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{Involved, SessionKey};

    use super::*;

    const AT: i64 = 1_772_445_600_000;

    fn finding(thread: Option<ThreadId>, evidence: Evidence, avoidable_nanodollars: Option<u64>) -> model::Finding {
        model::Finding {
            session: SessionKey {
                agent_type: "made-up".to_owned(),
                id: "session".to_owned(),
            },
            thread,
            evidence,
            first_at: AT,
            last_at: AT + 120_000,
            involved: vec![Involved {
                thread: ThreadId::Main,
                id: "toolu_1".to_owned(),
                occurred_at: AT,
            }],
            avoidable_nanodollars,
        }
    }

    fn found(total: u64, first: Vec<model::Finding>) -> model::FirstOf<model::Finding> {
        model::FirstOf { total, first }
    }

    fn line(evidence: Evidence, avoidable_nanodollars: Option<u64>) -> String {
        let found = found(1, vec![finding(Some(ThreadId::Main), evidence, avoidable_nanodollars)]);
        let findings = Findings::new(found, 10, |tool| tool == "Bash", |_, _| None);
        findings.items.first().unwrap().line(&TimeZone::UTC, SHORT_TIME)
    }

    #[test]
    fn every_rule_says_its_numbers_and_only_a_low_cache_hit_rate_a_cost() {
        let shell = || "Bash".to_owned();
        let build = || Some("cargo build".to_owned());
        let low = || Evidence::LowCacheHit {
            messages: 3,
            cache_read_tokens: 10_000,
            uncached_tokens: 390_000,
            after_5m_lifetime: 0,
            after_1h_lifetime: 0,
        };
        for (evidence, cost, rule, words) in [
            (
                Evidence::RepeatedFailure {
                    tool: shell(),
                    descriptor: build(),
                    failures: 4,
                },
                None,
                "repeated-failure",
                "Bash `cargo build` failed 4 times in a row",
            ),
            (
                Evidence::RepeatedFailure {
                    tool: shell(),
                    descriptor: Some(shell()),
                    failures: 3,
                },
                None,
                "repeated-failure",
                "Bash (command not known) failed 3 times, with no success of a call like it in between",
            ),
            (
                Evidence::RepeatedFailure {
                    tool: "Ask".to_owned(),
                    descriptor: None,
                    failures: 3,
                },
                None,
                "repeated-failure",
                "Ask failed 3 times, with no success of a call like it in between",
            ),
            (
                Evidence::OversizedResult {
                    tool: "Read".to_owned(),
                    results: 1,
                    largest_bytes: 340_000,
                    total_bytes: 340_000,
                },
                None,
                "oversized-result",
                "a result of Read was 340 KB",
            ),
            (
                Evidence::OversizedResult {
                    tool: "Read".to_owned(),
                    results: 2,
                    largest_bytes: 340_000,
                    total_bytes: 500_000,
                },
                None,
                "oversized-result",
                "2 large results of Read, 500 KB in all, the largest 340 KB",
            ),
            (
                Evidence::RepeatedRead {
                    path: "/srv/pears.rs".to_owned(),
                    reads: 5,
                    result_bytes: 4_200,
                },
                None,
                "repeated-read",
                "`/srv/pears.rs` was read 5 times, 4.2 KB each",
            ),
            (
                low(),
                Some(1_200_000_000),
                "low-cache-hit",
                "3 messages read 10K of 400K context tokens from the cache; at most $1.20 avoidable",
            ),
            (
                low(),
                None,
                "low-cache-hit",
                "3 messages read 10K of 400K context tokens from the cache; what could have been saved isn't known",
            ),
            (
                Evidence::ContextPressure {
                    compactions: 3,
                    in_subagents: 1,
                    largest_tokens_before: Some(160_000),
                },
                None,
                "context-pressure",
                "3 compactions, 1 of them in subagents, at up to 160K tokens",
            ),
            (
                Evidence::SlowTool {
                    tool: shell(),
                    descriptor: None,
                    calls: 1,
                    longest_ms: 182_000,
                    total_ms: 182_000,
                },
                None,
                "slow-tool",
                "Bash took 3m 2s",
            ),
            (
                Evidence::SlowTool {
                    tool: shell(),
                    descriptor: build(),
                    calls: 2,
                    longest_ms: 182_000,
                    total_ms: 310_000,
                },
                None,
                "slow-tool",
                "2 calls of Bash `cargo build` took 5m 10s in all, the longest 3m 2s",
            ),
        ] {
            assert_eq!(
                line(evidence, cost),
                format!("- {rule}, main thread, 03-02 10:00 to 03-02 10:02: {words}")
            );
        }
    }

    #[test]
    fn large_numbers_of_things_are_written_in_full() {
        let tool = "Bash".to_owned();
        let descriptor = Some("cargo build".to_owned());
        for (evidence, words) in [
            (
                Evidence::RepeatedFailure {
                    tool: tool.clone(),
                    descriptor: descriptor.clone(),
                    failures: 1234,
                },
                "Bash `cargo build` failed 1,234 times in a row",
            ),
            (
                Evidence::OversizedResult {
                    tool: tool.clone(),
                    results: 1234,
                    largest_bytes: 340_000,
                    total_bytes: 500_000_000,
                },
                "1,234 large results of Bash, 500 MB in all, the largest 340 KB",
            ),
            (
                Evidence::RepeatedRead {
                    path: "/srv/pears.rs".to_owned(),
                    reads: 1234,
                    result_bytes: 4_200,
                },
                "`/srv/pears.rs` was read 1,234 times, 4.2 KB each",
            ),
            (
                Evidence::LowCacheHit {
                    messages: 1234,
                    cache_read_tokens: 10_000,
                    uncached_tokens: 390_000,
                    after_5m_lifetime: 0,
                    after_1h_lifetime: 0,
                },
                "1,234 messages read 10K of 400K context tokens from the cache",
            ),
            (
                Evidence::ContextPressure {
                    compactions: 2345,
                    in_subagents: 1234,
                    largest_tokens_before: None,
                },
                "2,345 compactions, 1,234 of them in subagents",
            ),
            (
                Evidence::SlowTool {
                    tool,
                    descriptor,
                    calls: 1234,
                    longest_ms: 182_000,
                    total_ms: 310_000,
                },
                "1,234 calls of Bash `cargo build` took 5m 10s in all, the longest 3m 2s",
            ),
        ] {
            assert_eq!(in_words(&evidence, evidence.tool() == Some("Bash")), words);
        }
    }

    #[test]
    fn a_low_cache_hit_says_how_many_messages_came_after_the_lifetime_of_the_cache() {
        for (messages, after_5m_lifetime, after_1h_lifetime, words) in [
            (12, 0, 0, ""),
            (
                12,
                11,
                0,
                ", 11 of them began over 5 minutes (the cache's lifetime) after the one before",
            ),
            (
                12,
                12,
                0,
                ", all of them began over 5 minutes (the cache's lifetime) after the one before",
            ),
            (
                1,
                1,
                0,
                ", and began over 5 minutes (the cache's lifetime) after the one before",
            ),
            (
                2_000,
                0,
                1_234,
                ", 1,234 of them began over 1 hour (the cache's lifetime) after the one before",
            ),
            (
                4,
                1,
                2,
                ", 3 of them began after the cache's lifetime: 1 over 5 minutes and 2 over 1 hour after the one before",
            ),
        ] {
            let evidence = Evidence::LowCacheHit {
                messages,
                cache_read_tokens: 0,
                uncached_tokens: 5_400_000,
                after_5m_lifetime,
                after_1h_lifetime,
            };
            let read = format!(
                "{} read 0 of 5.4M context tokens from the cache",
                counted(messages, "message")
            );
            assert_eq!(
                in_words(&evidence, evidence.tool() == Some("Bash")),
                format!("{read}{words}")
            );
            assert_eq!(
                serde_json::to_value(numbers_of(&evidence, false)).unwrap(),
                serde_json::json!({
                    "messages": messages, "cache_read_tokens": 0, "uncached_tokens": 5_400_000,
                    "after_5m_lifetime": after_5m_lifetime, "after_1h_lifetime": after_1h_lifetime,
                })
            );
        }
    }

    #[test]
    fn repeated_reads_have_the_size_of_each_result_in_json() {
        let evidence = Evidence::RepeatedRead {
            path: "/srv/pears.rs".to_owned(),
            reads: 5,
            result_bytes: 4_200,
        };
        assert_eq!(
            serde_json::to_value(numbers_of(&evidence, false)).unwrap(),
            serde_json::json!({ "path": "/srv/pears.rs", "reads": 5, "result_bytes": 4_200 })
        );
    }

    fn lines(findings: &Findings) -> Vec<String> {
        let blocks = findings.blocks(&TimeZone::UTC).into_iter();
        blocks
            .map(|block| match block {
                Block::Line(_, line) => line,
                Block::Table(table) => table.title,
            })
            .collect()
    }

    #[test]
    fn only_a_shells_name_stands_for_a_command_that_is_not_known() {
        let said = |tool: &str, is_shell| {
            let descriptor = Some(tool.to_owned());
            let failed = Evidence::RepeatedFailure {
                tool: tool.to_owned(),
                descriptor: descriptor.clone(),
                failures: 3,
            };
            let slow = Evidence::SlowTool {
                tool: tool.to_owned(),
                descriptor,
                calls: 1,
                longest_ms: 1,
                total_ms: 1,
            };
            [failed, slow].map(|evidence| {
                let json = serde_json::to_value(numbers_of(&evidence, is_shell)).unwrap();
                (json["descriptor"].clone(), json["is_descriptor_known"].clone())
            })
        };

        let not_known = (serde_json::Value::Null, false.into());
        assert_eq!(said("Bash", true), [not_known.clone(), not_known]);
        let kept = ("Agent".into(), true.into());
        assert_eq!(said("Agent", false), [kept.clone(), kept]);
    }

    #[test]
    fn what_is_involved_says_whether_all_of_it_is_listed() {
        for (compactions, is_complete) in [(1, true), (21, false)] {
            let evidence = Evidence::ContextPressure {
                compactions,
                in_subagents: 0,
                largest_tokens_before: None,
            };
            let found = found(1, vec![finding(None, evidence, None)]);
            let findings = Findings::new(found, 10, |_| false, |_, _| None);

            let involved = &findings.items[0].involved;

            assert_eq!(involved.items.len(), 1);
            assert_eq!((involved.total, involved.is_complete), (compactions, is_complete));
        }
    }

    #[test]
    fn a_higher_limit_is_only_named_if_it_would_show_more() {
        let pressure = |compactions| {
            let evidence = Evidence::ContextPressure {
                compactions,
                in_subagents: 0,
                largest_tokens_before: None,
            };
            finding(None, evidence, None)
        };
        let shown = |limit| {
            let findings = Findings::new(
                found(120, vec![pressure(2), pressure(3)]),
                limit,
                |tool| tool == "Bash",
                |_, _| None,
            );
            lines(&findings)
        };

        assert!(shown(1).contains(&"(119 more; --limit shows up to 100)".to_owned()));
        assert!(shown(2).contains(&"(118 more; the service lists at most 100)".to_owned()));
        for limit in [100, 200] {
            let findings = Findings::new(
                found(150, vec![pressure(2); 100]),
                limit,
                |tool| tool == "Bash",
                |_, _| None,
            );
            assert_eq!((findings.total, findings.is_complete), (150, false), "{limit}");
        }
    }

    #[test]
    fn each_rule_that_is_shown_is_described_once() {
        let read = |path: &str| {
            let evidence = Evidence::RepeatedRead {
                path: path.to_owned(),
                reads: 4,
                result_bytes: 900,
            };
            finding(Some(ThreadId::Subagent("a1".to_owned())), evidence, None)
        };
        let pressure = Evidence::ContextPressure {
            compactions: 2,
            in_subagents: 0,
            largest_tokens_before: None,
        };
        let shown = vec![read("a"), read("b"), finding(None, pressure, None)];

        let findings = Findings::new(
            found(103, shown),
            10,
            |tool| tool == "Bash",
            |_, _| Some("Explore".to_owned()),
        );
        let lines = lines(&findings);

        assert_eq!(
            lines,
            [
                "findings:",
                "- repeated-read, subagent Explore a1, 03-02 10:00 to 03-02 10:02: `a` was read 4 times, 900 B each",
                "- repeated-read, subagent Explore a1, 03-02 10:00 to 03-02 10:02: `b` was read 4 times, 900 B each",
                "- context-pressure, whole session, 03-02 10:00 to 03-02 10:02: 2 compactions",
                "(100 more; the service lists at most 100)",
                "rules:",
                &format!("repeated-read: {}", Rule::RepeatedRead.description()),
                &format!("context-pressure: {}", Rule::ContextPressure.description()),
            ]
        );
    }

    fn heading(session: &SessionKey) -> String {
        format!("session {}", session.id)
    }

    #[test]
    fn findings_of_many_sessions_are_under_each_id_once_with_the_year() {
        let of = |id: &str, compactions| {
            let evidence = Evidence::ContextPressure {
                compactions,
                in_subagents: 0,
                largest_tokens_before: None,
            };
            let mut finding = finding(None, evidence, None);
            id.clone_into(&mut finding.session.id);
            finding
        };
        let shown = vec![of("a", 4), of("b", 3), of("a", 2)];
        let findings = Findings::new(found(3, shown), 10, |tool| tool == "Bash", |_, _| None);

        let blocks = findings.blocks_by_session(&TimeZone::UTC, false, heading);

        let lines: Vec<_> = blocks
            .into_iter()
            .filter_map(|block| match block {
                Block::Line(_, line) => Some(line),
                Block::Table(_) => None,
            })
            .collect();
        let line = |count| {
            format!("- context-pressure, whole session, 2026-03-02 10:00 to 2026-03-02 10:02: {count} compactions")
        };
        assert_eq!(
            lines.get(..5).unwrap(),
            [
                "session a".to_owned(),
                line(4),
                line(2),
                "session b".to_owned(),
                line(3)
            ]
        );
    }

    #[test]
    fn what_is_left_out_of_many_sessions_says_how_to_see_it() {
        let shown = |total, listed, limit, is_of_one_session| {
            let evidence = Evidence::ContextPressure {
                compactions: 2,
                in_subagents: 0,
                largest_tokens_before: None,
            };
            let shown = vec![finding(None, evidence, None); listed];
            let findings = Findings::new(found(total, shown), limit, |tool| tool == "Bash", |_, _| None);
            let blocks = findings.blocks_by_session(&TimeZone::UTC, is_of_one_session, heading);
            let line = blocks.into_iter().find_map(|block| match block {
                Block::Line(_, line) if line.starts_with('(') => Some(line),
                _ => None,
            });
            line.unwrap()
        };

        assert_eq!(
            shown(5, 2, 1, false),
            "(4 more findings, in these or other sessions; --limit shows more)"
        );
        assert_eq!(
            shown(101, 1, 200, false),
            "(100 more findings, in these or other sessions; the service lists at most 100, and a shorter period or \
             a filter shows others)"
        );
        assert_eq!(shown(2, 2, 1, true), "(1 more finding; --limit shows more)");
        assert_eq!(
            shown(101, 1, 200, true),
            "(100 more findings; the service lists at most 100)"
        );
        assert_eq!(shown(101, 2, 1, true), "(100 more findings; --limit shows up to 100)");
    }
}
