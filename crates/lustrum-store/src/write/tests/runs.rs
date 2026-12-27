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

#[test]
fn every_change_is_stored_at_another_time_than_the_one_before() {
    const NOW: i64 = 1_766_700_000_000;
    const HOUR: i64 = 60 * 60 * 1_000;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    let mut store = Store::open(&path).unwrap();
    let mut item = 0;
    let mut change_at = |store: &mut Store, clock: i64| {
        item += 1;
        let batch = batch(&format!("item-{item}"));
        store.write_by(|| Ok(clock), |writer| writer.apply(&batch)).unwrap();
        store.last_change().unwrap().unwrap().stored_at - NOW
    };
    store
        .write_by(|| Ok(NOW - 1), |writer| writer.register_source(&source("home")))
        .unwrap();

    let burst = [0; 5].map(|_| change_at(&mut store, NOW));
    assert_eq!(burst, [0, 1, 2, 3, 4]);
    assert_eq!(change_at(&mut store, NOW + 2), 5, "still behind the last one");
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(change_at(&mut store, NOW + 5), 6, "in a new run");
    assert_eq!(change_at(&mut store, NOW + 500), 500);
    assert_eq!(change_at(&mut store, NOW - 500), 501);
    assert_eq!(change_at(&mut store, NOW - HOUR), -HOUR, "the clock was set back");
    assert_eq!(change_at(&mut store, NOW - HOUR), 1 - HOUR);
}
