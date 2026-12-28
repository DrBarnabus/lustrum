//! How a finding is written, as text and as JSON.

use jiff::tz::TimeZone;
use lustrum_model::{self as model, Evidence, Rule, ThreadId};
use serde::Serialize;

use crate::{
    dates::{self, SHORT_TIME},
    format,
    output::{self, Block, Tone},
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
    pub rule: &'static str,
    /// `None` if it is about the session as a whole.
    pub thread: Option<Thread>,
    pub first_at: Option<String>,
    pub last_at: Option<String>,
    pub evidence: Numbers,
    /// The most that could have been saved. `None` if the rule has no cost, or if a price isn't known.
    pub max_avoidable_cost_usd: Option<f64>,
    /// Those that weigh most, if there are too many to list.
    pub involved: Vec<Involved>,
    #[serde(skip)]
    found: model::Finding,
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
    },
    ContextPressure {
        compactions: u64,
        in_subagents: u64,
        largest_tokens_before: Option<u64>,
    },
    SlowTool {
        tool: String,
        descriptor: Option<String>,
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
        kind_of: impl Fn(&ThreadId) -> Option<String>,
    ) -> Self {
        let model::FirstOf { total, first } = found;
        let is_cut_by_limit = first.len() > limit;
        let shown: Vec<_> = first.into_iter().take(limit).collect();
        let mut rules: Vec<Rule> = shown.iter().map(|finding| finding.evidence.rule()).collect();
        rules.sort_unstable();
        rules.dedup();
        Self {
            total,
            is_cut_by_limit,
            items: shown.into_iter().map(|found| Finding::new(found, &kind_of)).collect(),
            rules: rules
                .into_iter()
                .map(|rule| Described {
                    rule: rule.name(),
                    description: rule.description(),
                })
                .collect(),
        }
    }

    pub fn blocks(&self, zone: &TimeZone) -> Vec<Block> {
        if self.total == 0 {
            return vec![Block::Line(Tone::Plain, "no findings".to_owned())];
        }
        let mut blocks = vec![Block::Line(Tone::Heading, "findings:".to_owned())];
        blocks.extend(
            self.items
                .iter()
                .map(|finding| Block::Line(Tone::Plain, finding.line(zone))),
        );
        let omitted = self.total.saturating_sub(self.items.len() as u64);
        if omitted > 0 {
            let line = output::left_out(omitted, self.is_cut_by_limit);
            blocks.push(Block::Line(Tone::Plain, line));
        }
        blocks.push(Block::Line(Tone::Heading, "rules:".to_owned()));
        blocks.extend(
            self.rules
                .iter()
                .map(|described| Block::Line(Tone::Plain, format!("{}: {}", described.rule, described.description))),
        );
        blocks
    }
}

impl Finding {
    fn new(found: model::Finding, kind_of: &impl Fn(&ThreadId) -> Option<String>) -> Self {
        let subagent = |thread: &ThreadId| Subagent::of(thread, kind_of);
        Self {
            rule: found.evidence.rule().name(),
            thread: found.thread.as_ref().map(|thread| Thread {
                subagent: subagent(thread),
            }),
            first_at: dates::utc(found.first_at),
            last_at: dates::utc(found.last_at),
            evidence: numbers_of(&found.evidence),
            max_avoidable_cost_usd: found
                .avoidable_nanodollars
                .map(|nanodollars| spent::dollars(nanodollars as f64)),
            involved: found
                .involved
                .iter()
                .map(|involved| Involved {
                    subagent: subagent(&involved.thread),
                    id: involved.id.clone(),
                    occurred_at: dates::utc(involved.occurred_at),
                })
                .collect(),
            found,
        }
    }

    fn line(&self, zone: &TimeZone) -> String {
        let place = self.thread.as_ref().map_or_else(
            || "whole session".to_owned(),
            |thread| thread_name(thread.subagent.as_ref()),
        );
        let time = |at| dates::local(Some(at), zone, SHORT_TIME);
        let (first, last) = (time(self.found.first_at), time(self.found.last_at));
        let when = if first == last {
            first
        } else {
            format!("{first} to {last}")
        };
        let mut line = format!("- {}, {place}, {when}: {}", self.rule, in_words(&self.found.evidence));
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
    pub fn of(tool: &str, descriptor: Option<&'a str>) -> Self {
        match descriptor {
            None => Self::Absent,
            Some(descriptor) if descriptor == tool => Self::ShellName,
            Some(descriptor) => Self::Telling(descriptor),
        }
    }
}

fn numbers_of(evidence: &Evidence) -> Numbers {
    match evidence.clone() {
        Evidence::RepeatedFailure {
            tool,
            descriptor,
            failures,
        } => Numbers::RepeatedFailure {
            tool,
            descriptor,
            failures,
        },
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
        } => Numbers::LowCacheHit {
            messages,
            cache_read_tokens,
            uncached_tokens,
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
        } => Numbers::SlowTool {
            tool,
            descriptor,
            calls,
            longest_ms,
            total_ms,
        },
    }
}

fn in_words(evidence: &Evidence) -> String {
    let call = |tool: &str, descriptor: &Option<String>| match Descriptor::of(tool, descriptor.as_deref()) {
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
            // Those that are only alike in that may have been unlike calls, with other successes of the tool between.
            if matches!(Descriptor::of(tool, descriptor.as_deref()), Descriptor::Telling(_)) {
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
            "{results} large results of {tool}, {} in all, the largest {}",
            format::size(*total_bytes),
            format::size(*largest_bytes)
        ),
        Evidence::RepeatedRead {
            path,
            reads,
            result_bytes,
        } => format!("`{path}` was read {reads} times, {} each", format::size(*result_bytes)),
        Evidence::LowCacheHit {
            messages,
            cache_read_tokens,
            uncached_tokens,
        } => {
            let messages_read = if *messages == 1 {
                "1 message".to_owned()
            } else {
                format!("{messages} messages")
            };
            format!(
                "{messages_read} read {} of {} context tokens from the cache",
                format::count(*cache_read_tokens),
                format::count(cache_read_tokens.saturating_add(*uncached_tokens))
            )
        }
        Evidence::ContextPressure {
            compactions,
            in_subagents,
            largest_tokens_before,
        } => {
            let mut words = format!("{compactions} compactions");
            if *in_subagents > 0 {
                words = format!("{words}, {in_subagents} of them in subagents");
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
            "{calls} calls of {} took {} in all, the longest {}",
            call(tool, descriptor),
            format::duration(*total_ms),
            format::duration(*longest_ms)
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
        let findings = Findings::new(found, 10, |_| None);
        findings.items.first().unwrap().line(&TimeZone::UTC)
    }

    #[test]
    fn every_rule_says_its_numbers_and_only_a_low_cache_hit_rate_a_cost() {
        let shell = || "Bash".to_owned();
        let build = || Some("cargo build".to_owned());
        let low = || Evidence::LowCacheHit {
            messages: 3,
            cache_read_tokens: 10_000,
            uncached_tokens: 390_000,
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
                "a result of Read was 340.0 kB",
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
                "2 large results of Read, 500.0 kB in all, the largest 340.0 kB",
            ),
            (
                Evidence::RepeatedRead {
                    path: "/srv/pears.rs".to_owned(),
                    reads: 5,
                    result_bytes: 4_200,
                },
                None,
                "repeated-read",
                "`/srv/pears.rs` was read 5 times, 4.2 kB each",
            ),
            (
                low(),
                Some(1_200_000_000),
                "low-cache-hit",
                "3 messages read 10.0k of 400k context tokens from the cache; at most $1.20 avoidable",
            ),
            (
                low(),
                None,
                "low-cache-hit",
                "3 messages read 10.0k of 400k context tokens from the cache; what could have been saved isn't known",
            ),
            (
                Evidence::ContextPressure {
                    compactions: 3,
                    in_subagents: 1,
                    largest_tokens_before: Some(160_000),
                },
                None,
                "context-pressure",
                "3 compactions, 1 of them in subagents, at up to 160k tokens",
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
                "Bash took 3m 02s",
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
                "2 calls of Bash `cargo build` took 5m 10s in all, the longest 3m 02s",
            ),
        ] {
            assert_eq!(
                line(evidence, cost),
                format!("- {rule}, main thread, 03-02 10:00 to 03-02 10:02: {words}")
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
            serde_json::to_value(numbers_of(&evidence)).unwrap(),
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
            let findings = Findings::new(found(120, vec![pressure(2), pressure(3)]), limit, |_| None);
            lines(&findings)
        };

        assert!(shown(1).contains(&"(119 more; --limit shows more)".to_owned()));
        assert!(shown(2).contains(&"(118 more)".to_owned()));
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

        let findings = Findings::new(found(5, shown), 10, |_| Some("Explore".to_owned()));
        let lines = lines(&findings);

        assert_eq!(
            lines,
            [
                "findings:",
                "- repeated-read, subagent Explore a1, 03-02 10:00 to 03-02 10:02: `a` was read 4 times, 900 B each",
                "- repeated-read, subagent Explore a1, 03-02 10:00 to 03-02 10:02: `b` was read 4 times, 900 B each",
                "- context-pressure, whole session, 03-02 10:00 to 03-02 10:02: 2 compactions",
                "(2 more)",
                "rules:",
                &format!("repeated-read: {}", Rule::RepeatedRead.description()),
                &format!("context-pressure: {}", Rule::ContextPressure.description()),
            ]
        );
    }
}
