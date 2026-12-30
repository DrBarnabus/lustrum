use jiff::tz::TimeZone;
use lustrum_format::{count, duration, exact_count, money, one_line, size};
use lustrum_model::{Evidence, Finding, LONGEST_CALL_MS, SessionDetail, ThreadId, ToolKind};

use crate::timeline::{clock, thread_name};

pub const DAY: &str = "%-d %b";
pub const DAY_AND_YEAR: &str = "%-d %b %Y";

/// What the words have to know of the session that a finding is about.
pub trait AboutSession {
    fn kind_of(&self, tool: &str) -> Option<ToolKind>;

    fn name_of(&self, thread: &ThreadId) -> Option<String>;

    /// How the days of its times are written, or `None` if they go without saying.
    fn day_pattern(&self, finding: &Finding, zone: &TimeZone) -> Option<&'static str>;
}

impl AboutSession for SessionDetail {
    fn kind_of(&self, tool: &str) -> Option<ToolKind> {
        let row = self.tools.iter().find(|row| row.tool.name == tool)?;
        Some(row.tool.kind)
    }

    fn name_of(&self, thread: &ThreadId) -> Option<String> {
        let detail = self.threads.iter().find(|detail| detail.thread == *thread)?;
        Some(thread_name(detail).into_owned())
    }

    fn day_pattern(&self, finding: &Finding, zone: &TimeZone) -> Option<&'static str> {
        let day = |at| clock(at, zone, "%F");
        let has_several = match [self.summary.started_at, self.ended_at] {
            [Some(started), Some(ended)] => day(started) != day(ended),
            _ => day(finding.first_at) != day(finding.last_at),
        };
        has_several.then_some(DAY)
    }
}

/// The same for as long as it is the same finding, however many calls or messages it has by now. Which ones it lists can
/// change with their number.
pub fn identity(finding: &Finding) -> String {
    let first = || finding.involved.first().map(|first| first.id.as_str());
    let tells_apart = match &finding.evidence {
        Evidence::LowCacheHit { .. } | Evidence::ContextPressure { .. } => [None, None],
        Evidence::OversizedResult { tool, .. } => [Some(tool.as_str()), None],
        Evidence::SlowTool { tool, descriptor, .. } => [Some(tool.as_str()), descriptor.as_deref()],
        // These list the first ones, and a thread can have several with the same tool or file.
        Evidence::RepeatedFailure { .. } | Evidence::RepeatedRead { .. } => [first(), None],
    };
    let Finding { session, thread, .. } = finding;
    let rule = finding.evidence.rule().name();
    format!(
        "{rule} {} {} {thread:?} {tells_apart:?}",
        session.agent_type, session.id
    )
}

pub struct Words {
    pub title: String,
    /// The thread that it is about, unless it is about the session as a whole.
    pub place: Option<String>,
    pub detail: String,
    /// If the detail leaves it out, because the finding is about the session as a whole.
    pub when: Option<String>,
    /// What could have been saved, for a rule that can tell.
    pub avoidable: Option<String>,
    /// The whole of what the title shortens to a file name.
    pub path: Option<String>,
}

impl Words {
    pub fn detail_with_avoidable(&self) -> String {
        let place = self.place.as_ref().map(|place| format!("{place}, "));
        let avoidable = self.avoidable.as_ref().map(|avoidable| format!(". {avoidable}"));
        [place.as_deref(), Some(&self.detail), avoidable.as_deref()]
            .into_iter()
            .flatten()
            .collect()
    }
}

pub fn words(finding: &Finding, session: &dyn AboutSession, zone: &TimeZone) -> Words {
    let when = when(finding, session, zone);
    let place = finding.thread.as_ref().map(|thread| {
        let name = session.name_of(thread);
        name.unwrap_or_else(|| "Subagent".to_owned())
    });
    let mut path = None;
    let (title, detail) = match &finding.evidence {
        Evidence::RepeatedFailure {
            tool,
            descriptor,
            failures,
        } => {
            let times = exact_count(*failures);
            let title = match telling(tool, descriptor.as_deref()) {
                Some(descriptor) if is_shell(session, tool) => format!("{descriptor} failed {times} times in a row"),
                Some(descriptor) => {
                    let short = shortened(session, tool, descriptor, &mut path);
                    format!("{tool} of {short} failed {times} times in a row")
                }
                None => format!("{} failed {times} times", unnamed(session, tool, descriptor.as_deref())),
            };
            (title, when.clone())
        }
        Evidence::OversizedResult {
            tool,
            results: 1,
            largest_bytes,
            ..
        } => (
            format!("{tool} returned a result of {}", size(*largest_bytes)),
            when.clone(),
        ),
        Evidence::OversizedResult {
            tool,
            results,
            largest_bytes,
            total_bytes,
        } => (
            format!(
                "{} large results of {tool}, {} in all",
                exact_count(*results),
                size(*total_bytes)
            ),
            format!("{when}, the largest {}", size(*largest_bytes)),
        ),
        Evidence::RepeatedRead {
            path: read,
            reads,
            result_bytes,
        } => (
            format!("{} was read {} times", file_name(read), exact_count(*reads)),
            format!("{when}, {} each", size(*result_bytes)),
        ),
        Evidence::LowCacheHit {
            messages,
            after_5m_lifetime,
            after_1h_lifetime,
            ..
        } => {
            let before = after_lifetime(*messages, *after_5m_lifetime, *after_1h_lifetime);
            let messages = number(*messages, "message");
            (format!("Low cache hit rate in {messages}{before}"), when.clone())
        }
        Evidence::ContextPressure {
            compactions,
            in_subagents,
            largest_tokens_before,
        } => {
            let mut title = number(*compactions, "compaction");
            if *in_subagents > 0 {
                title = format!("{title}, {} in subagents", exact_count(*in_subagents));
            }
            let detail = largest_tokens_before.map_or_else(
                || "No context size is known".to_owned(),
                |tokens| format!("The largest context before one was {}", count(tokens)),
            );
            (title, detail)
        }
        Evidence::SlowTool {
            tool,
            descriptor,
            calls,
            longest_ms,
            ..
        } => {
            let call = match telling(tool, descriptor.as_deref()) {
                Some(descriptor) if is_shell(session, tool) => format!(" of {descriptor}"),
                Some(descriptor) => {
                    let short = shortened(session, tool, descriptor, &mut path);
                    format!(" of {tool} ({short})")
                }
                None => format!(" of {}", unnamed(session, tool, descriptor.as_deref())),
            };
            let title = format!(
                "{}{call} took over {} minutes",
                number(*calls, "call"),
                LONGEST_CALL_MS / 60_000
            );
            let longest = duration(*longest_ms);
            let detail = if *calls == 1 {
                format!("{when}, {longest}")
            } else {
                format!("{when}, the longest {longest}")
            };
            (title, detail)
        }
    };
    let is_of_whole_session = matches!(finding.evidence, Evidence::ContextPressure { .. });
    if let Evidence::RepeatedRead { path: read, .. } = &finding.evidence {
        path = Some(read.clone());
    }
    let line = |text: String| one_line(&text).into_owned();
    Words {
        title: line(title),
        detail: line(detail),
        when: is_of_whole_session.then_some(when),
        place: place.filter(|_| !is_of_whole_session).map(line),
        avoidable: avoidable(finding),
        path: path.map(line),
    }
}

fn avoidable(finding: &Finding) -> Option<String> {
    match finding.avoidable_nanodollars {
        Some(cost) => Some(format!("At most {} avoidable", money(cost))),
        None if finding.evidence.rule().has_cost() => Some("What could have been saved isn't known".to_owned()),
        None => None,
    }
}

/// How many of the messages came so late that the cache had run out. Says nothing if none did, because it can also be that
/// no earlier write to the cache is known.
fn after_lifetime(messages: u64, after_5m: u64, after_1h: u64) -> String {
    let after = after_5m.saturating_add(after_1h);
    let which = if messages == 1 {
        String::new()
    } else if after == messages {
        "all of them ".to_owned()
    } else {
        format!("{} of them ", exact_count(after))
    };
    match (after_5m, after_1h) {
        (0, 0) => String::new(),
        (_, 0) => format!(", {which}over 5 minutes after the one before"),
        (0, _) => format!(", {which}over 1 hour after the one before"),
        _ => format!(", {which}after their cache's lifetime"),
    }
}

/// The descriptor, if it says more than the tool's name does.
fn telling<'a>(tool: &str, descriptor: Option<&'a str>) -> Option<&'a str> {
    descriptor.filter(|descriptor| *descriptor != tool)
}

fn is_shell(session: &dyn AboutSession, tool: &str) -> bool {
    session.kind_of(tool) == Some(ToolKind::Shell)
}

/// Splits at both separators, because a session of another machine can be read.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path)
}

/// Files by their name, with the path kept for the hover text.
fn shortened<'a>(session: &dyn AboutSession, tool: &str, descriptor: &'a str, path: &mut Option<String>) -> &'a str {
    match session.kind_of(tool) {
        Some(ToolKind::FileRead | ToolKind::FileEdit) => {
            *path = Some(descriptor.to_owned());
            file_name(descriptor)
        }
        _ => descriptor,
    }
}

/// A shell command whose program isn't certain has the name of the shell as its descriptor.
fn unnamed(session: &dyn AboutSession, tool: &str, descriptor: Option<&str>) -> String {
    match descriptor {
        Some(_) if is_shell(session, tool) => format!("{tool} (command not known)"),
        _ => tool.to_owned(),
    }
}

fn number(count: u64, what: &str) -> String {
    let ending = if count == 1 { "" } else { "s" };
    format!("{} {what}{ending}", exact_count(count))
}

fn when(finding: &Finding, session: &dyn AboutSession, zone: &TimeZone) -> String {
    let [first, last] = [finding.first_at, finding.last_at].map(|at| clock(at, zone, "%H:%M"));
    let days = session
        .day_pattern(finding, zone)
        .map(|pattern| [finding.first_at, finding.last_at].map(|at| clock(at, zone, pattern)));
    match days {
        Some([day, last_day]) if day != last_day => format!("{day}, {first} to {last_day}, {last}"),
        Some([day, _]) if first == last => format!("{day}, {first}"),
        Some([day, _]) => format!("{day}, {first} to {last}"),
        None if first == last => first,
        None => format!("{first} to {last}"),
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{Involved, SessionKey};

    use super::*;

    /// As a page of many sessions has it, which gets less of each.
    struct OfMany;

    impl AboutSession for OfMany {
        fn kind_of(&self, tool: &str) -> Option<ToolKind> {
            (tool == "PowerShell").then_some(ToolKind::Shell)
        }

        fn name_of(&self, thread: &ThreadId) -> Option<String> {
            (*thread == ThreadId::Main).then(|| "Main thread".to_owned())
        }

        fn day_pattern(&self, _: &Finding, _: &TimeZone) -> Option<&'static str> {
            Some(DAY)
        }
    }

    fn finding(evidence: Evidence) -> Finding {
        let is_of_whole_session = matches!(evidence, Evidence::ContextPressure { .. });
        Finding {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: "a-session".to_owned(),
            },
            thread: (!is_of_whole_session).then_some(ThreadId::Main),
            evidence,
            first_at: 1_797_948_000_000,
            last_at: 1_797_948_060_000,
            involved: Vec::new(),
            avoidable_nanodollars: None,
        }
    }

    #[test]
    fn a_finding_is_said_with_what_is_known_of_its_session() {
        let said = |tool: &str, thread: ThreadId| {
            let evidence = Evidence::RepeatedFailure {
                tool: tool.to_owned(),
                descriptor: Some("cargo test".to_owned()),
                failures: 3,
            };
            let finding = Finding {
                thread: Some(thread),
                ..finding(evidence)
            };
            let words = words(&finding, &OfMany, &TimeZone::UTC);
            [words.title, words.place.unwrap(), words.detail]
        };
        assert_eq!(
            said("PowerShell", ThreadId::Main),
            [
                "cargo test failed 3 times in a row",
                "Main thread",
                "22 Dec, 14:00 to 14:01"
            ]
        );
        assert_eq!(
            said("Unheard", ThreadId::Subagent("gone".to_owned())),
            [
                "Unheard of cargo test failed 3 times in a row",
                "Subagent",
                "22 Dec, 14:00 to 14:01"
            ]
        );
    }

    #[test]
    fn a_low_cache_hit_says_how_many_messages_came_after_the_lifetime_of_the_cache() {
        for (messages, after_5m, after_1h, title) in [
            (12, 0, 0, "Low cache hit rate in 12 messages"),
            (
                12,
                11,
                0,
                "Low cache hit rate in 12 messages, 11 of them over 5 minutes after the one before",
            ),
            (
                7,
                7,
                0,
                "Low cache hit rate in 7 messages, all of them over 5 minutes after the one before",
            ),
            (
                1,
                1,
                0,
                "Low cache hit rate in 1 message, over 5 minutes after the one before",
            ),
            (
                2_000,
                0,
                1_234,
                "Low cache hit rate in 2,000 messages, 1,234 of them over 1 hour after the one before",
            ),
            (
                4,
                1,
                2,
                "Low cache hit rate in 4 messages, 3 of them after their cache's lifetime",
            ),
            (
                2,
                1,
                1,
                "Low cache hit rate in 2 messages, all of them after their cache's lifetime",
            ),
        ] {
            let evidence = Evidence::LowCacheHit {
                messages,
                cache_read_tokens: 0,
                uncached_tokens: 5_400_000,
                after_5m_lifetime: after_5m,
                after_1h_lifetime: after_1h,
            };
            assert_eq!(words(&finding(evidence), &OfMany, &TimeZone::UTC).title, title);
        }
    }

    #[test]
    fn a_finding_about_a_whole_session_says_its_time_apart() {
        let evidence = Evidence::ContextPressure {
            compactions: 2,
            in_subagents: 0,
            largest_tokens_before: Some(168_000),
        };
        let words = words(&finding(evidence), &OfMany, &TimeZone::UTC);
        assert_eq!(words.detail, "The largest context before one was 168K");
        assert_eq!(words.when.as_deref(), Some("22 Dec, 14:00 to 14:01"));
    }

    #[test]
    fn a_finding_is_the_same_one_whatever_its_numbers_are() {
        let involving = |ids: &[&str], evidence| Finding {
            involved: ids
                .iter()
                .map(|id| Involved {
                    thread: ThreadId::Main,
                    id: (*id).to_owned(),
                    occurred_at: 1_797_948_000_000,
                })
                .collect(),
            ..finding(evidence)
        };
        let slow = |calls, descriptor: &str| Evidence::SlowTool {
            tool: "Bash".to_owned(),
            descriptor: Some(descriptor.to_owned()),
            calls,
            longest_ms: calls * 130_000,
            total_ms: calls * 130_000,
        };
        let failed = |failures| Evidence::RepeatedFailure {
            tool: "Bash".to_owned(),
            descriptor: Some("cargo test".to_owned()),
            failures,
        };

        // A finding of many calls only lists those that weigh most.
        let few = identity(&involving(&["a", "b"], slow(2, "cargo build")));
        assert_eq!(few, identity(&involving(&["b", "c"], slow(3, "cargo build"))));
        assert_ne!(few, identity(&involving(&["a", "b"], slow(2, "cargo test"))));

        let row = identity(&involving(&["a", "b", "c"], failed(3)));
        assert_eq!(row, identity(&involving(&["a", "b", "c", "d"], failed(4))));
        assert_ne!(row, identity(&involving(&["e", "f", "g"], failed(3))));
        assert_ne!(few, row);
    }
}
