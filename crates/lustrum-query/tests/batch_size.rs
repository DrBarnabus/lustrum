//! Built without `cfg(test)`, so rows reach DuckDB in batches of the size that is shipped.
#![cfg(test)]

use duckdb::{Config, Connection};
use lustrum_model::{
    Batch, Message, ModelCall, ModelCallKind, Positions, Source, SourceMode, SourceState, ThreadId, ThreadKey, Tokens,
};
use lustrum_query::Replica;
use lustrum_store::{ReadOnlyStore, Store};

const MESSAGES: u64 = 20_000;

fn messages(numbers: std::ops::Range<u64>) -> Batch {
    let message = |n: u64| Message {
        id: format!("message-{n}"),
        thread: ThreadKey {
            session: "session-1".to_owned(),
            thread: ThreadId::Main,
        },
        positions: Positions { first: n, last: n },
        occurred_at: 100,
        ended_at: 200,
        turn: None,
        location: None,
        stop_reason: None,
        skill: None,
        effort: None,
        context_tokens: None,
        model_calls: vec![ModelCall {
            kind: ModelCallKind::Message,
            model: Some("model-a".to_owned()),
            speed: None,
            inference_region: None,
            web_searches: 0,
            tokens: Tokens {
                input: n,
                ..Tokens::default()
            },
        }],
        tool_calls: Vec::new(),
    };
    Batch {
        source: "home".to_owned(),
        item: "item-1".to_owned(),
        parser_version: 1,
        messages: numbers.map(message).collect(),
        ..Batch::default()
    }
}

fn input_tokens(copy: &std::path::Path) -> (i64, i64) {
    let config = Config::default().enable_autoload_extension(false).unwrap();
    Connection::open_with_flags(copy, config)
        .unwrap()
        .query_row(
            "SELECT count(*), sum(input_tokens)::BIGINT FROM model_call",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

#[test]
fn more_rows_than_fit_in_one_batch_are_copied() {
    let folder = tempfile::tempdir().unwrap();
    let database = folder.path().join("store.db");
    let copy = folder.path().join("analytics.duckdb");
    let mut store = Store::open(&database).unwrap();
    store
        .register_source(&Source {
            name: "home".to_owned(),
            path: "/home/sam".to_owned(),
            agent_type: "agent-a".to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        })
        .unwrap();
    store.apply(&messages(0..MESSAGES)).unwrap();
    let mut reader = ReadOnlyStore::open(&database).unwrap();
    let expected = |messages: u64| {
        let count = i64::try_from(messages).unwrap();
        (count, count * (count - 1) / 2)
    };

    let mut replica = Replica::open(&copy, &mut reader).unwrap().replica;
    drop(replica);
    assert_eq!(input_tokens(&copy), expected(MESSAGES));

    replica = Replica::open(&copy, &mut reader).unwrap().replica;
    store.apply(&messages(MESSAGES..2 * MESSAGES)).unwrap();
    replica.catch_up(&mut reader).unwrap();
    drop(replica);
    assert_eq!(input_tokens(&copy), expected(2 * MESSAGES));
    assert!(Replica::open(&copy, &mut reader).unwrap().rebuilt.is_none());
}
