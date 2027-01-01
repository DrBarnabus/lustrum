use std::borrow::Cow;

use jiff::{Timestamp as Moment, tz::TimeZone};
use lustrum_format::{count, duration, exact_count, money, one_line, percentage, size};
use lustrum_model::{CompactionDetail, Cost, Outcome, ThreadDetail, ThreadId, Timestamp, ToolCallDetail};

use super::layout::{Group, Item, Layout, Unlisted};
use crate::wording;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Details {
    pub title: String,
    pub outcome: Option<&'static str>,
    pub has_failed: bool,
    /// Those that matter most first, because a narrow window cuts off the last.
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub label: &'static str,
    pub value: String,
}

pub const MODEL: &str = "Model";
const NOT_KNOWN: &str = "Not known";

impl Details {
    pub fn new(layout: &Layout, item: Item, zone: &TimeZone) -> Option<Self> {
        let times = Times::new(layout, zone);
        let thread = layout.detail(item.thread())?;
        Some(match item {
            Item::Thread(place) => {
                let failures = layout.thread(place)?.failures.spans.times().len();
                of_thread(layout, thread, failures as u64, &times)
            }
            Item::Call { call, .. } => of_call(layout, thread, thread.tool_calls.get(call)?, &times),
            Item::Compaction { compaction, .. } => of_compaction(thread, thread.compactions.get(compaction)?, &times),
            Item::Moment { at, what, .. } => {
                let context = layout.thread(item.thread())?.context.at(at);
                let context = context.filter(|_| what == Unlisted::Message);
                let mut fields = vec![field("Thread", thread_name(thread)), field("Started", times.exact(at))];
                fields.extend(context.map(|tokens| field("Context size", count(tokens))));
                let title = match what {
                    Unlisted::Message => "Message",
                    Unlisted::ToolCall => "Tool call that isn't listed",
                    Unlisted::Compaction => "Compaction that isn't listed",
                };
                Self::with(title, fields)
            }
        })
    }

    fn with(title: impl Into<String>, fields: Vec<Field>) -> Self {
        Self {
            title: title.into(),
            outcome: None,
            has_failed: false,
            fields,
        }
    }

    pub fn of_group(group: &Group) -> Self {
        let mut fields = vec![
            field("Agents", exact_count(group.threads.len() as u64)),
            field("Active", format!("{} combined", duration(group.active_ms))),
            field(
                "Tool calls",
                tool_calls(group.tool_calls, group.unlisted_tool_calls, group.listed_failures()),
            ),
            field("Cost", known_cost(group.nanodollars)),
        ];
        fields.extend(unpriced(group.unpriced_tokens));
        Self::with(type_name(group.subagent_type.as_deref()), fields)
    }

    pub fn values(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let outcome = self.outcome.map(|outcome| ("Outcome", outcome));
        let fields = self.fields.iter().map(|field| (field.label, field.value.as_str()));
        outcome.into_iter().chain(fields)
    }

    pub fn sentence(&self) -> String {
        let values = self.values().map(|(label, value)| format!(". {label}: {value}"));
        [self.title.clone()].into_iter().chain(values).collect()
    }
}

fn field(label: &'static str, value: impl Into<String>) -> Field {
    Field {
        label,
        value: value.into(),
    }
}

pub struct Times<'a> {
    zone: &'a TimeZone,
    has_several_days: bool,
}

impl<'a> Times<'a> {
    pub fn new(layout: &Layout, zone: &'a TimeZone) -> Self {
        let time = layout.time();
        let day = |at| clock(at, zone, "%F");
        Self {
            zone,
            has_several_days: day(time.start) != day(time.end),
        }
    }

    fn exact(&self, at: Timestamp) -> String {
        self.written(at, "%H:%M:%S")
    }

    pub fn to_the_minute(&self, at: Timestamp) -> String {
        self.written(at, "%H:%M")
    }

    fn written(&self, at: Timestamp, pattern: &str) -> String {
        if self.has_several_days {
            clock(at, self.zone, &format!("%-d %b {pattern}"))
        } else {
            clock(at, self.zone, pattern)
        }
    }
}

pub fn clock(at: Timestamp, zone: &TimeZone, pattern: &str) -> String {
    let at = Moment::from_millisecond(at).map(|at| zone.to_datetime(at).strftime(pattern).to_string());
    at.unwrap_or_else(|_| NOT_KNOWN.to_owned())
}

pub fn short_name(call: &ToolCallDetail) -> Cow<'_, str> {
    one_line(call.descriptor.as_deref().unwrap_or(&call.tool))
}

pub fn thread_name(thread: &ThreadDetail) -> Cow<'_, str> {
    match (&thread.thread, &thread.subagent_type) {
        (ThreadId::Main, _) => "Main thread".into(),
        (ThreadId::Subagent(_), subagent_type) => type_name(subagent_type.as_deref()),
    }
}

pub fn type_name(subagent_type: Option<&str>) -> Cow<'_, str> {
    one_line(subagent_type.unwrap_or("Subagent"))
}

/// Of a lane's label. Starts with "≥" if some of what was used has no price.
pub fn cost(nanodollars: Option<u64>, unpriced_tokens: u64) -> String {
    let cost = Cost {
        nanodollars,
        unpriced_tokens,
    };
    nanodollars.map_or_else(|| "-".to_owned(), |_| wording::cost(cost, money))
}

fn known_cost(nanodollars: Option<u64>) -> String {
    nanodollars.map_or_else(|| NOT_KNOWN.to_owned(), money)
}

fn unpriced(tokens: u64) -> Option<Field> {
    (tokens > 0).then(|| field("Unpriced", format!("{} tokens", count(tokens))))
}

fn of_call(layout: &Layout, thread: &ThreadDetail, call: &ToolCallDetail, times: &Times<'_>) -> Details {
    let title = match &call.descriptor {
        Some(descriptor) => format!("{}, {}", one_line(&call.tool), one_line(descriptor)),
        None => one_line(&call.tool).into_owned(),
    };
    let outcome = match call.outcome {
        Some(Outcome::Succeeded) => None,
        Some(Outcome::Failed) => Some("Failed"),
        Some(Outcome::Denied) => Some("Denied"),
        None => Some("Not finished"),
    };
    let started = times.exact(call.started_at);
    let has_run = call.outcome.is_none_or(Outcome::has_run);
    let took = match (call.elapsed_ms(), layout.now()) {
        (Some(elapsed), _) => duration(elapsed),
        (None, _) if !has_run => "Never ran".to_owned(),
        (None, Some(now)) if call.outcome.is_none() => {
            format!("{} so far", duration(u64::try_from(now - call.started_at).unwrap_or(0)))
        }
        (None, _) => "No end recorded".to_owned(),
    };
    let has_time = call.elapsed_ms().is_some() || (call.outcome.is_none() && layout.now().is_some());
    let mut fields = vec![
        field("Thread", thread_name(thread)),
        field(
            "Started",
            if call.has_exact_start {
                format!("{started}, exact")
            } else {
                started
            },
        ),
        field(
            "Took",
            if has_time && !call.has_exact_start {
                format!("{took}, may include waiting")
            } else {
                took
            },
        ),
    ];
    fields.extend(call.input_bytes.map(|bytes| field("Input", size(bytes))));
    fields.extend(call.result_bytes.map(|bytes| field("Result", size(bytes))));
    Details {
        title,
        outcome,
        has_failed: call.outcome == Some(Outcome::Failed),
        fields,
    }
}

fn of_compaction(thread: &ThreadDetail, compaction: &CompactionDetail, times: &Times<'_>) -> Details {
    let tokens = |tokens: Option<u64>| tokens.map_or_else(|| NOT_KNOWN.to_owned(), count);
    let mut fields = vec![
        field("Thread", thread_name(thread)),
        field("At", times.exact(compaction.occurred_at)),
        field("Context before", tokens(compaction.tokens_before)),
        field("After", tokens(compaction.tokens_after)),
    ];
    fields.extend(compaction.duration_ms.map(|elapsed| field("Took", duration(elapsed))));
    fields.extend(compaction.triggered_by.clone().map(|by| field("Triggered by", by)));
    Details::with("Compaction", fields)
}

fn of_thread(layout: &Layout, thread: &ThreadDetail, failures: u64, times: &Times<'_>) -> Details {
    let own = thread.usage.cost;
    let with_subagents = thread.usage_with_subagents.cost;
    let is_main = thread.thread == ThreadId::Main;
    let has_subagents = thread.usage_with_subagents != thread.usage;
    let mut cost_of_thread = known_cost(own.nanodollars);
    if let Some(all) = with_subagents.nanodollars.filter(|_| has_subagents && !is_main) {
        cost_of_thread = format!("{cost_of_thread}, {} with its subagents", money(all));
    }
    let started = thread.started_at.map(|at| times.exact(at));
    let listed = thread.tool_calls.len() as u64;
    let mut fields = vec![
        field("Started", started.unwrap_or_else(|| NOT_KNOWN.to_owned())),
        field("Active", duration(thread.active_ms)),
        field(
            "Tool calls",
            tool_calls(
                listed + thread.unlisted_tool_calls,
                thread.unlisted_tool_calls,
                failures,
            ),
        ),
        field(MODEL, thread.model.clone().unwrap_or_else(|| NOT_KNOWN.to_owned())),
        field("Cost", cost_of_thread),
    ];
    let share = thread
        .share_of_cost(&layout.session().summary.usage)
        .filter(|_| !is_main);
    fields.extend(share.map(|share| field("Share of the session", percentage(Some(share)))));
    fields.extend(unpriced(own.unpriced_tokens));
    Details::with(thread_name(thread), fields)
}

fn tool_calls(all: u64, unlisted: u64, listed_failures: u64) -> String {
    let mut text = exact_count(all);
    if listed_failures > 0 {
        let at_least = if unlisted > 0 { "at least " } else { "" };
        text = format!("{text}, {at_least}{} failed", exact_count(listed_failures));
    }
    if unlisted > 0 {
        text = format!("{text}, {} not listed", exact_count(unlisted));
    }
    text
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lustrum_model::Usage;

    use super::{
        super::made_up::{
            AFTERNOON, HOUR, MINUTE, SECOND, call, compaction, failed, main_thread, session, subagent, thread,
            unfinished, usage,
        },
        *,
    };

    fn details(threads: Vec<ThreadDetail>, now: Option<Timestamp>, item: Item) -> Details {
        let layout = Layout::new(Arc::new(session(threads)), now);
        Details::new(&layout, item, &TimeZone::UTC).unwrap()
    }

    fn of_call(call: ToolCallDetail, now: Option<Timestamp>) -> Details {
        details(vec![main_thread(vec![call])], now, Item::Call { thread: 0, call: 0 })
    }

    fn value<'a>(details: &'a Details, label: &str) -> &'a str {
        let field = details.fields.iter().find(|field| field.label == label);
        field.map_or("", |field| &field.value)
    }

    #[test]
    fn a_failed_call_says_everything_that_is_known_of_it() {
        let made_up = ToolCallDetail {
            descriptor: Some("cargo test".to_owned()),
            ..failed(call("a", "Bash", AFTERNOON..AFTERNOON + 47 * SECOND + 200))
        };
        assert_eq!(
            of_call(made_up, None).sentence(),
            "Bash, cargo test. Outcome: Failed. Thread: Main thread. Started: 14:00:00, exact. Took: 47.2s. Input: 112 B. \
             Result: 18 KB"
        );
    }

    #[test]
    fn a_time_that_may_include_waiting_says_so() {
        let derived = |call| ToolCallDetail {
            has_exact_start: false,
            ..call
        };
        let long = call("a", "Bash", AFTERNOON..AFTERNOON + MINUTE);
        let waiting = of_call(derived(long.clone()), None);
        assert_eq!(value(&waiting, "Took"), "1m 0s, may include waiting");
        assert_eq!(value(&waiting, "Started"), "14:00:00");

        let running = of_call(derived(unfinished(long)), Some(AFTERNOON + 2 * MINUTE));
        assert_eq!(value(&running, "Took"), "2m 0s so far, may include waiting");
    }

    #[test]
    fn a_call_that_has_not_finished_or_never_ran_says_so() {
        let long = call("a", "Bash", AFTERNOON..AFTERNOON + MINUTE);
        let open = unfinished(long.clone());
        let without_end = ToolCallDetail {
            ended_at: None,
            has_exact_start: false,
            ..long.clone()
        };
        let running = of_call(without_end, Some(AFTERNOON + 3 * MINUTE));
        assert_eq!(value(&running, "Took"), "No end recorded");
        let never_finished = ToolCallDetail {
            has_exact_start: false,
            ..open.clone()
        };
        assert_eq!(value(&of_call(never_finished, None), "Took"), "No end recorded");
        for (call, now, outcome, took) in [
            (open.clone(), None, "Not finished", "No end recorded"),
            (open, Some(AFTERNOON + 3 * MINUTE), "Not finished", "3m 0s so far"),
            (
                ToolCallDetail {
                    outcome: Some(Outcome::Denied),
                    has_exact_start: false,
                    ..long
                },
                None,
                "Denied",
                "Never ran",
            ),
        ] {
            let details = of_call(call, now);
            assert_eq!(details.outcome, Some(outcome));
            assert_eq!(value(&details, "Took"), took);
            assert!(!details.has_failed);
        }
    }

    #[test]
    fn times_name_the_day_only_if_there_are_several() {
        let calls = vec![
            call("a", "Read", AFTERNOON..AFTERNOON + 1),
            call("b", "Read", AFTERNOON + 24 * HOUR..AFTERNOON + 25 * HOUR),
        ];
        let details = details(vec![main_thread(calls)], None, Item::Call { thread: 0, call: 1 });
        assert_eq!(value(&details, "Started"), "23 Dec 14:00:00, exact");
    }

    #[test]
    fn a_subagent_has_its_share_of_the_session() {
        let main = ThreadDetail {
            usage: usage(Some(3_000_000_000)),
            ..main_thread(vec![call("a", "Read", AFTERNOON..AFTERNOON + 1)])
        };
        let alone = ThreadDetail {
            usage: usage(Some(1_000_000_000)),
            usage_with_subagents: usage(Some(1_000_000_000)),
            unlisted_tool_calls: 1000,
            ..subagent(
                "one",
                "Explore",
                vec![failed(call("a", "Read", AFTERNOON..AFTERNOON + 1))],
            )
        };
        let of_alone = details(vec![main.clone(), alone.clone()], None, Item::Thread(1));
        assert_eq!(of_alone.title, "Explore");
        assert_eq!(value(&of_alone, "Share of the session"), "25.0%");
        assert_eq!(value(&of_alone, "Cost"), "$1.00");
        assert!(of_alone.values().all(|(label, _)| label != "Unpriced"));
        assert_eq!(
            value(&of_alone, "Tool calls"),
            "1,001, at least 1 failed, 1,000 not listed"
        );

        let with_others = ThreadDetail {
            usage_with_subagents: usage(Some(2_000_000_000)),
            ..alone
        };
        let of_both = details(vec![main, with_others], None, Item::Thread(1));
        assert_eq!(value(&of_both, "Cost"), "$1.00, $2.00 with its subagents");
    }

    #[test]
    fn a_thread_says_nothing_of_failures_or_unlisted_calls_that_there_are_none_of() {
        let read = || call("a", "Read", AFTERNOON..AFTERNOON + 1);
        for (calls, expected) in [(vec![read()], "1"), (vec![failed(read()), read()], "2, 1 failed")] {
            let details = details(vec![main_thread(calls)], None, Item::Thread(0));
            assert_eq!(value(&details, "Tool calls"), expected);
        }
    }

    #[test]
    fn a_group_says_how_many_calls_failed_and_what_has_no_price() {
        let calls = || vec![failed(call("a", "Read", 0..MINUTE)), call("b", "Read", 0..MINUTE)];
        let priced = ThreadDetail {
            usage: usage(Some(1_000_000_000)),
            ..subagent("one", "Explore", calls())
        };
        let mut unpriced = ThreadDetail {
            unlisted_tool_calls: 10,
            ..subagent("two", "Explore", calls())
        };
        unpriced.usage.cost.unpriced_tokens = 12_300;
        let layout = Layout::new(Arc::new(session(vec![priced, unpriced])), None);
        assert_eq!(
            Details::of_group(&layout.groups()[0]).sentence(),
            "Explore. Agents: 2. Active: 2m 0s combined. Tool calls: 14, at least 2 failed, 10 not listed. Cost: $1.00. \
             Unpriced: 12K tokens"
        );
    }

    #[test]
    fn what_is_not_known_is_said_and_not_left_out() {
        let unpriced = Usage {
            cost: lustrum_model::Cost {
                nanodollars: None,
                unpriced_tokens: 12_300,
            },
            ..Usage::ZERO
        };
        let unknown = ThreadDetail {
            usage: unpriced,
            usage_with_subagents: unpriced,
            ..thread(ThreadId::Subagent("one".to_owned()))
        };
        let details = details(vec![unknown], None, Item::Thread(0));
        assert_eq!(details.title, "Subagent");
        for label in ["Started", MODEL, "Cost"] {
            assert_eq!(value(&details, label), "Not known", "{label}");
        }
        assert_eq!(value(&details, "Unpriced"), "12K tokens");
    }

    #[test]
    fn a_compaction_has_the_context_before_and_after() {
        let main = ThreadDetail {
            compactions: vec![CompactionDetail {
                tokens_after: None,
                ..compaction("a", AFTERNOON, 168_000, 0)
            }],
            ..main_thread(vec![call("a", "Read", AFTERNOON..AFTERNOON + 1)])
        };
        let item = Item::Compaction {
            thread: 0,
            compaction: 0,
        };
        let details = details(vec![main], None, item);
        assert_eq!(value(&details, "Context before"), "168K");
        assert_eq!(value(&details, "After"), "Not known");
        assert_eq!(value(&details, "Triggered by"), "auto");
    }

    #[test]
    fn the_cost_in_a_lane_label_says_that_a_part_of_it_is_unknown() {
        assert_eq!(cost(Some(1_000_000_000), 0), "$1.00");
        assert_eq!(cost(Some(1_000_000_000), 7), "≥ $1.00");
        assert_eq!(cost(Some(1_000_000), 7), "≥ $0.00");
        assert_eq!(cost(None, 7), "-");
    }
}
