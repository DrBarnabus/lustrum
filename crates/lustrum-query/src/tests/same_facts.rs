//! The copy holds the same facts as SQLite, whatever happens to either.

use std::fs;

use lustrum_model::{
    Batch, ClientRequest, Compaction, Location, Message, Outcome, PriceOrigin, Project, RecordedTotal, RecordedUsage,
    Session, Thread, ThreadId, ThreadKey, ToolKind, ToolResult, ToolStart, Turn, TurnSpan,
};
use lustrum_store::Store;
use proptest::{collection::vec, option, prelude::*};

use super::{
    Fixture,
    facts::{SOURCES, batch, client_request, message, model_call, price, tool_call},
};
use crate::RebuildReason;

#[derive(Debug, Clone)]
enum Step {
    Apply(Box<Batch>),
    StorePrice(String),
    MarkExpired(String, String),
    ReopenStore,
    CatchUp,
    ReopenCopy,
    DeleteCopy,
}

fn text(prefix: &'static str) -> impl Strategy<Value = String> {
    (0..3_u8).prop_map(move |n| format!("{prefix}-{n}"))
}

fn known(prefix: &'static str) -> impl Strategy<Value = Option<String>> {
    option::of(text(prefix))
}

fn time() -> impl Strategy<Value = i64> {
    0..6_i64
}

fn thread_id() -> impl Strategy<Value = ThreadId> {
    prop_oneof![Just(ThreadId::Main), text("agent").prop_map(ThreadId::Subagent)]
}

fn thread_key() -> impl Strategy<Value = ThreadKey> {
    (text("session"), thread_id()).prop_map(|(session, thread)| ThreadKey { session, thread })
}

fn tool_kind() -> impl Strategy<Value = ToolKind> {
    prop::sample::select(ToolKind::ALL.to_vec())
}

fn tool_call_id() -> impl Strategy<Value = String> {
    (0..8_u8).prop_map(|n| format!("call-{n}"))
}

prop_compose! {
    fn any_session()(
        id in text("session"),
        holds_main_thread: bool,
        last_position in 0..6_u64,
        times in (option::of(time()), option::of(time())),
        project in option::of((text("/repo"), text("shop"))),
        title in known("title"),
    ) -> Session {
        Session {
            id,
            holds_main_thread,
            last_position,
            first_event_at: times.0,
            last_event_at: times.1,
            project: project.map(|(root_path, display_name)| Project { root_path, host: None, display_name }),
            guessed_project: None,
            start_directory: None,
            entrypoint: None,
            title,
            client_version: None,
        }
    }
}

prop_compose! {
    fn any_thread()(
        key in thread_key(),
        subagent_type in known("type"),
        model in known("model"),
        parent in option::of(thread_id()),
        spawning_tool_call in option::of(tool_call_id()),
    ) -> Thread {
        Thread { key, subagent_type, model, effort: None, depth: None, parent, spawning_tool_call }
    }
}

prop_compose! {
    fn any_message()(
        id in 0..4_u8,
        thread in thread_key(),
        position in 0..6_u64,
        times in (time(), 0..3_i64),
        turn in known("turn"),
        place in option::of((text("/dir"), known("branch"), known("worktree"))),
        skill in known("skill"),
        model_calls in prop_oneof![Just(Vec::new()), vec((known("model"), 0..3_u64), 1..4)],
        tool_calls in prop::collection::btree_map(tool_call_id(), (text("tool"), tool_kind(), known("about")), 0..3),
    ) -> Message {
        Message {
            thread,
            occurred_at: times.0,
            ended_at: times.0 + times.1,
            turn,
            location: place.map(|(directory, branch, worktree)| Location {
                host: None,
                directory,
                branch,
                worktree,
                guessed_worktree: None,
            }),
            skill,
            model_calls: model_calls
                .into_iter()
                .map(|(model, input)| lustrum_model::ModelCall { model, ..model_call(input) })
                .collect(),
            tool_calls: tool_calls
                .into_iter()
                .map(|(id, (name, kind, descriptor))| {
                    let mut call = tool_call(&id, position);
                    call.called_at = times.0;
                    call.tool.name = name;
                    call.tool.kind = kind;
                    call.descriptor = descriptor;
                    call
                })
                .collect(),
            ..message(&format!("message-{id}"), position)
        }
    }
}

fn any_client_request() -> impl Strategy<Value = ClientRequest> {
    let calls = vec((known("model"), 0..3_u64), 0..3);
    ((0..3_u8, thread_key()), 0..6_u64, (time(), 0..3_i64), calls).prop_map(
        |((id, thread), position, (started_at, duration), calls)| ClientRequest {
            thread,
            started_at,
            ended_at: started_at + duration,
            model_calls: calls
                .into_iter()
                .map(|(model, input)| lustrum_model::ModelCall {
                    model,
                    ..model_call(input)
                })
                .collect(),
            ..client_request(&format!("request-{id}"), position)
        },
    )
}

fn any_result() -> impl Strategy<Value = ToolResult> {
    let outcome = prop_oneof![Just(Outcome::Succeeded), Just(Outcome::Failed), Just(Outcome::Denied)];
    (tool_call_id(), time(), outcome, option::of(0..3_u64)).prop_map(|(tool_call, ended_at, outcome, result_bytes)| {
        ToolResult {
            tool_call,
            ended_at,
            outcome,
            result_bytes,
        }
    })
}

fn any_turn() -> impl Strategy<Value = Turn> {
    (thread_key(), text("turn"), option::of(time())).prop_map(|(thread, id, started_at)| Turn {
        thread,
        id,
        started_at,
        started_by: None,
    })
}

fn any_turn_span() -> impl Strategy<Value = TurnSpan> {
    (thread_key(), text("turn"), text("span"), time(), 0..3_u64).prop_map(
        |(thread, turn, id, ended_at, duration_ms)| TurnSpan {
            thread,
            turn,
            id,
            ended_at,
            duration_ms,
        },
    )
}

fn any_compaction() -> impl Strategy<Value = Compaction> {
    let sizes = (option::of(0..3_u64), option::of(0..3_u64));
    (thread_key(), text("compaction"), time(), known("trigger"), sizes).prop_map(
        |(thread, id, occurred_at, triggered_by, (tokens_before, tokens_after))| Compaction {
            thread,
            id,
            occurred_at,
            triggered_by,
            tokens_before,
            tokens_after,
            duration_ms: None,
        },
    )
}

fn any_recorded_total() -> impl Strategy<Value = RecordedTotal> {
    (
        text("session"),
        0..3_u64,
        option::of(time()),
        known("model"),
        option::of(0..3_u64),
    )
        .prop_map(
            |(session, position, latest_message_at, model, cost_nanodollars)| RecordedTotal {
                session,
                position,
                latest_message_at,
                starts_at: None,
                usage: vec![RecordedUsage {
                    model,
                    web_searches: 0,
                    input_tokens: 1,
                    output_tokens: 1,
                    thinking_tokens: None,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    cache_write_5m_tokens: None,
                    cache_write_1h_tokens: None,
                    cost_nanodollars,
                }],
            },
        )
}

fn source() -> impl Strategy<Value = String> {
    prop::sample::select(SOURCES.to_vec()).prop_map(str::to_owned)
}

prop_compose! {
    fn any_batch()(
        item in (source(), (0..2_u8).prop_map(|n| format!("item-{n}"))),
        parser_version in 1..3_u32,
        reading in 0..3_u32,
        sessions in vec(any_session(), 0..3),
        threads in vec(any_thread(), 0..3),
        turns in vec(any_turn(), 0..3),
        turn_spans in vec(any_turn_span(), 0..3),
        said in (vec(any_message(), 0..5), vec(any_client_request(), 0..3)),
        tool_starts in vec((tool_call_id(), time()), 0..3),
        tool_results in vec(any_result(), 0..4),
        more in (vec(any_compaction(), 0..3), vec(any_recorded_total(), 0..3)),
    ) -> Batch {
        Batch {
            source: item.0,
            parser_version,
            reading,
            sessions,
            threads,
            turns,
            turn_spans,
            messages: said.0,
            client_requests: said.1,
            tool_starts: tool_starts
                .into_iter()
                .map(|(tool_call, started_at)| ToolStart { tool_call, started_at })
                .collect(),
            tool_results,
            compactions: more.0,
            recorded_totals: more.1,
            ..batch(&item.1)
        }
    }
}

fn any_step() -> impl Strategy<Value = Step> {
    prop_oneof![
        10 => any_batch().prop_map(|batch| Step::Apply(Box::new(batch))),
        1 => text("model").prop_map(Step::StorePrice),
        1 => (source(), text("item")).prop_map(|(source, item)| Step::MarkExpired(source, item)),
        1 => Just(Step::ReopenStore),
        6 => Just(Step::CatchUp),
        2 => Just(Step::ReopenCopy),
        1 => Just(Step::DeleteCopy),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn the_copy_always_holds_the_same_facts(steps in vec(any_step(), 1..16)) {
        let mut fixture = Fixture::new();
        let mut reader = fixture.reader();
        let (mut replica, _) = fixture.rebuild();
        for step in steps.into_iter().chain([Step::CatchUp, Step::ReopenCopy]) {
            match step {
                Step::Apply(batch) => {
                    fixture.store.apply(&batch).unwrap();
                    continue;
                }
                Step::StorePrice(model) => {
                    fixture.store.replace_prices(PriceOrigin::Bundled, &[price(&model)]).unwrap();
                    continue;
                }
                Step::MarkExpired(source, item) => {
                    let is_known = fixture.store.source_item(&source, &item).unwrap().is_some();
                    prop_assert_eq!(fixture.store.mark_expired(&source, [&item]).is_ok(), is_known);
                    continue;
                }
                Step::ReopenStore => {
                    fixture.store = Store::open(fixture.database()).unwrap();
                    continue;
                }
                Step::CatchUp => drop(replica.catch_up(&mut reader).unwrap()),
                Step::ReopenCopy => {
                    drop(replica);
                    replica = fixture.open();
                }
                Step::DeleteCopy => {
                    drop(replica);
                    fs::remove_file(fixture.copy()).unwrap();
                    let (rebuilt, reason) = fixture.rebuild();
                    prop_assert!(matches!(reason, RebuildReason::Missing));
                    replica = rebuilt;
                }
            }
            fixture.assert_same_facts(&replica);
        }
    }
}
