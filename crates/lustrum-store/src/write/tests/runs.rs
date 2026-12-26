use super::*;
use crate::LastChange;

const RUNS: &str = "SELECT previous_change_number FROM write_run ORDER BY id";

#[test]
fn each_opening_that_changes_something_starts_a_new_run() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    let mut store = Store::open(&path).unwrap();
    assert_eq!(column::<i64>(&store, RUNS), [] as [i64; 0]);

    store.register_source(&source("home")).unwrap();
    store.apply(&batch("item-1")).unwrap();
    assert_eq!(column::<i64>(&store, RUNS), [0]);
    let end_of_first_run = change_number(&store);
    drop(store);

    let mut store = Store::open(&path).unwrap();
    store.apply(&batch("item-1")).unwrap();
    assert_eq!(column::<i64>(&store, RUNS), [0]);
    store.apply(&batch("item-2")).unwrap();
    store.apply(&batch("item-3")).unwrap();
    assert_eq!(column::<i64>(&store, RUNS), [0, end_of_first_run]);
}

#[test]
fn a_failed_batch_does_not_start_a_run() {
    let mut store = Store {
        caches: Caches::default(),
        ..empty_store()
    };
    let before = column::<i64>(&store, RUNS);
    let mut failing = batch("item-1");
    failing.messages.push(Message {
        context_tokens: Some(u64::MAX),
        ..message("message-1", 0, 100)
    });

    store.apply(&failing).unwrap_err();

    assert_eq!(column::<i64>(&store, RUNS), before);
}

#[test]
fn an_opening_starts_one_run_however_many_batches_fail() {
    let mut store = empty_store();
    let mut failing = batch("item-1");
    failing.messages.push(Message {
        context_tokens: Some(u64::MAX),
        ..message("message-1", 0, 100)
    });

    for item in ["item-2", "item-3", "item-4"] {
        store.apply(&failing).unwrap_err();
        store.apply(&batch(item)).unwrap();
    }

    assert_eq!(column::<i64>(&store, RUNS).len(), 1);
}

#[test]
fn the_time_of_the_latest_change_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let mut store = Store::open(folder.path().join("store.db")).unwrap();
    assert_eq!(store.last_change().unwrap(), None);
    store.register_source(&source("home")).unwrap();

    let first = store.last_change().unwrap().unwrap();
    assert_eq!(first.number, change_number(&store));
    assert!(first.stored_at > 1_766_700_000_000);

    let long_ago = LastChange { stored_at: 5, ..first };
    store
        .connection
        .execute("UPDATE write_run SET changed_at = 5", [])
        .unwrap();
    store.register_source(&source("home")).unwrap();
    assert_eq!(store.last_change().unwrap(), Some(long_ago));

    store.apply(&batch("item-1")).unwrap();
    let last = store.last_change().unwrap().unwrap();
    assert!(last.number > first.number && last.stored_at >= first.stored_at);
}
