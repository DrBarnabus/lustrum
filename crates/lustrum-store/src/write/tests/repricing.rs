use lustrum_model::{
    LongContext, PriceCheck, PriceCheckFailure, PriceCheckProblem,
    PriceOrigin::{self, Bundled, Downloaded, Override},
    TokenRates,
};

use super::*;

const MODEL: &str = "model-a";

fn priced(starts_at: i64, dollars: u64) -> Price {
    with_input(price(MODEL, starts_at), dollars)
}

/// One session with a call of 1,000 input tokens at each time.
fn store_with_calls_at(times: &[i64]) -> Store {
    let mut store = empty_store();
    store.apply(&calls_at(times)).unwrap();
    store
}

fn calls_at(times: &[i64]) -> Batch {
    let mut batch = batch("item-1");
    batch.messages = (0..)
        .zip(times)
        .map(|(position, &time)| Message {
            model_calls: vec![model_call(MODEL, 1_000, 0)],
            ..message(&format!("message-{time}"), position, time)
        })
        .collect();
    batch
}

/// In thousandths of a dollar, by the time of the call.
fn costs(store: &Store) -> Vec<Option<i64>> {
    column(
        store,
        "SELECT cost_nanodollars / 1000000 FROM model_call JOIN message ON message.id = message_id
         ORDER BY occurred_at",
    )
}

#[test]
fn a_price_change_partway_through_a_session_applies_from_its_start() {
    let times = [100, 199, 200, 300];
    let (old, new) = (priced(0, 3), priced(200, 5));
    let expected = [Some(3), Some(3), Some(5), Some(5)];

    let mut known_first = empty_store();
    known_first
        .replace_prices(Bundled, &[old.clone(), new.clone()])
        .unwrap();
    known_first.apply(&calls_at(&times)).unwrap();
    assert_eq!(costs(&known_first), expected);

    let mut arrives_later = empty_store();
    arrives_later
        .replace_prices(Bundled, std::slice::from_ref(&old))
        .unwrap();
    arrives_later.apply(&calls_at(&times)).unwrap();
    assert_eq!(costs(&arrives_later), [Some(3); 4]);
    let before = change_number(&arrives_later);
    arrives_later.replace_prices(Bundled, &[old, new]).unwrap();
    assert_eq!(costs(&arrives_later), expected);
    let untouched = format!(
        "SELECT occurred_at FROM model_call JOIN message ON message.id = message_id
         WHERE model_call.change_number <= {before} ORDER BY occurred_at"
    );
    assert_eq!(column::<i64>(&arrives_later, &untouched), [100, 199]);
}

#[test]
fn a_call_is_priced_once_its_model_has_a_price() {
    let mut store = store_with_calls_at(&[100]);
    assert_eq!(costs(&store), [None]);

    store.replace_prices(Bundled, &[price("model-b", 0)]).unwrap();
    assert_eq!(costs(&store), [None]);

    store.replace_prices(Bundled, &[priced(500, 3)]).unwrap();
    assert_eq!(costs(&store), [Some(3)]);
}

#[test]
fn prices_from_before_a_restart_count_for_calls_after_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    let mut store = Store::open(&path).unwrap();
    store.replace_prices(Downloaded, &[priced(0, 3)]).unwrap();
    drop(store);

    let mut store = Store::open(&path).unwrap();
    store.register_source(&source("home")).unwrap();
    store.apply(&calls_at(&[100])).unwrap();

    assert_eq!(costs(&store), [Some(3)]);
}

#[test]
fn prices_are_read_back_as_they_were_stored() {
    let mut full = priced(200, 5);
    full.long_context = Some(LongContext {
        threshold_tokens: 200_000,
        rates: TokenRates {
            cache_write_1h: None,
            ..priced(0, 7).rates
        },
    });
    full.speed_multipliers.insert("fast".to_owned(), 2_000_000);
    full.inference_region_multipliers.insert("us".to_owned(), 1_100_000);
    let mut bare = price("model-b", 100);
    bare.rates.cache_read = None;
    bare.rates.cache_write_5m = None;
    bare.rates.cache_write_1h = None;
    bare.web_search_nanodollars = None;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("store.db");
    let mut store = Store::open(&path).unwrap();
    store.replace_prices(Bundled, &[priced(0, 3)]).unwrap();
    store
        .replace_prices(Downloaded, &[bare.clone(), full.clone(), priced(100, 4)])
        .unwrap();
    drop(store);

    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.prices(Override).unwrap(), []);
    assert_eq!(store.prices(Bundled).unwrap(), [priced(0, 3)]);
    assert_eq!(store.prices(Downloaded).unwrap(), [priced(100, 4), full.clone(), bare]);

    full.speed_multipliers.clear();
    store.replace_prices(Downloaded, std::slice::from_ref(&full)).unwrap();
    assert_eq!(store.prices(Downloaded).unwrap(), [full]);
}

#[test]
fn a_call_is_priced_once_the_rate_it_needs_is_known() {
    let mut store = empty_store();
    let mut batch = calls_at(&[100]);
    batch.messages[0].model_calls[0].speed = Some("fast".to_owned());
    let mut price = priced(0, 3);
    store.replace_prices(Bundled, std::slice::from_ref(&price)).unwrap();
    store.apply(&batch).unwrap();
    assert_eq!(costs(&store), [None]);

    price.speed_multipliers.insert("fast".to_owned(), 2_000_000);
    store.replace_prices(Bundled, std::slice::from_ref(&price)).unwrap();
    assert_eq!(costs(&store), [Some(6)]);

    price.speed_multipliers.clear();
    store.replace_prices(Bundled, &[price]).unwrap();
    assert_eq!(costs(&store), [None]);
}

#[test]
fn a_corrected_start_or_rate_applies_to_calls_already_stored() {
    let mut store = store_with_calls_at(&[100, 200, 300]);
    for (prices, expected) in [
        ([priced(0, 3), priced(300, 5)], [3, 3, 5]),
        ([priced(0, 3), priced(200, 5)], [3, 5, 5]),
        ([priced(0, 3), priced(400, 5)], [3, 3, 3]),
        ([priced(0, 4), priced(300, 5)], [4, 4, 5]),
        ([priced(150, 6), priced(300, 5)], [6, 6, 5]),
    ] {
        store.replace_prices(Bundled, &prices).unwrap();
        assert_eq!(costs(&store), expected.map(Some), "{prices:?}");
    }
}

#[test]
fn an_override_counts_from_its_start_until_it_is_removed() {
    let mut store = store_with_calls_at(&[100, 200, 300]);
    store.replace_prices(Bundled, &[priced(0, 3), priced(300, 5)]).unwrap();

    for (overrides, expected) in [
        (vec![priced(200, 9)], [3, 9, 9]),
        (vec![priced(200, 8)], [3, 8, 8]),
        (vec![priced(0, 7), priced(200, 8)], [7, 8, 8]),
        (vec![priced(200, 8)], [3, 8, 8]),
        (vec![], [3, 3, 5]),
    ] {
        store.replace_prices(Override, &overrides).unwrap();
        assert_eq!(costs(&store), expected.map(Some), "{overrides:?}");
    }
}

#[test]
fn a_bundled_price_replaces_a_downloaded_one_with_the_same_start() {
    let mut store = store_with_calls_at(&[100, 200]);
    store.replace_prices(Bundled, &[priced(0, 3)]).unwrap();
    store.replace_prices(Downloaded, &[priced(200, 5)]).unwrap();
    assert_eq!(costs(&store), [Some(3), Some(5)]);

    store.replace_prices(Bundled, &[priced(0, 3), priced(200, 5)]).unwrap();

    assert_eq!(costs(&store), [Some(3), Some(5)]);
    let origins = "SELECT origin FROM model_call JOIN price ON price.id = price_id ORDER BY message_id";
    assert_eq!(column::<String>(&store, origins), ["bundled", "bundled"]);
}

#[test]
fn a_call_is_unpriced_once_no_price_is_left() {
    let mut store = store_with_calls_at(&[100]);
    store.replace_prices(Bundled, &[priced(0, 3)]).unwrap();
    assert_eq!(costs(&store), [Some(3)]);

    store.replace_prices(Bundled, &[]).unwrap();

    assert_eq!(costs(&store), [None]);
    assert_eq!(value::<Option<i64>>(&store, "SELECT price_id FROM model_call"), None);
}

#[test]
fn withdrawn_calls_stay_as_they_are() {
    let mut store = store_with_calls_at(&[100]);
    let mut emptied = calls_at(&[100]);
    emptied.reading = 2;
    emptied.messages[0].model_calls.clear();
    store.apply(&emptied).unwrap();
    let withdrawn = "SELECT change_number FROM model_call WHERE withdrawn AND price_id IS NULL";
    let before = column::<i64>(&store, withdrawn);
    assert_eq!(before.len(), 1);

    store.replace_prices(Bundled, &[priced(0, 3)]).unwrap();

    assert_eq!(column::<i64>(&store, withdrawn), before);
}

#[test]
fn prices_and_the_costs_they_change_are_stored_together_or_not_at_all() {
    let mut store = store_with_calls_at(&[100]);
    store.replace_prices(Bundled, &[priced(0, 3)]).unwrap();
    let before = dump(&store);
    store
        .connection
        .execute_batch(
            "CREATE TEMP TRIGGER fail BEFORE UPDATE OF cost_nanodollars ON model_call
             BEGIN SELECT raise(ABORT, 'made to fail'); END",
        )
        .unwrap();

    store.replace_prices(Bundled, &[priced(0, 5)]).unwrap_err();

    assert_eq!(dump(&store), before);
    store.connection.execute_batch("DROP TRIGGER fail").unwrap();
    store.replace_prices(Bundled, &[priced(0, 5)]).unwrap();
    assert_eq!(costs(&store), [Some(5)]);
}

#[test]
fn storing_the_same_prices_again_writes_nothing() {
    let mut store = store_with_calls_at(&[100, 200]);
    let mut prices = [priced(0, 3), priced(150, 4)];
    prices[1].speed_multipliers.insert("fast".to_owned(), 2_000_000);
    for origin in PriceOrigin::ALL {
        store.replace_prices(*origin, &prices).unwrap();
    }
    let before = store.connection.total_changes();

    for origin in PriceOrigin::ALL {
        store.replace_prices(*origin, &prices).unwrap();
    }

    assert_eq!(store.connection.total_changes(), before);
}

#[test]
fn prices_of_several_origins_are_replaced_in_a_single_commit() {
    let mut store = store_with_calls_at(&[100, 200]);
    store.replace_prices(Bundled, &[priced(0, 3)]).unwrap();
    store.replace_prices(Downloaded, &[priced(200, 5)]).unwrap();
    let before = change_number(&store);

    let bundled = [priced(0, 3), priced(150, 4)];
    store
        .replace_prices_together(&[(Bundled, &bundled), (Downloaded, &[])])
        .unwrap();

    assert_eq!(costs(&store), [Some(3), Some(4)]);
    // One each for the new price, the one that was withdrawn, and the only cost that changed.
    assert_eq!(change_number(&store), before + 3);
}

#[test]
fn how_a_price_check_went_is_stored_with_the_prices_it_brought() {
    let mut store = store_with_calls_at(&[100]);
    let skipped = ["model-c".to_owned(), "model-b".to_owned()];
    let failure = |at, problem| PriceCheckFailure { at, problem };
    assert_eq!(store.price_check().unwrap(), PriceCheck::default());

    let unreachable = failure(1, PriceCheckProblem::Unreachable);
    store.note_failed_price_check(unreachable).unwrap();
    let mut expected = PriceCheck {
        failure: Some(unreachable),
        ..PriceCheck::default()
    };
    assert_eq!(store.price_check().unwrap(), expected);

    assert!(store.update_downloaded_prices(&[priced(0, 3)], &skipped, 2).unwrap());
    assert_eq!(costs(&store), [Some(3)]);
    expected = PriceCheck {
        checked_at: Some(2),
        changed_at: Some(2),
        failure: None,
        skipped: vec!["model-b".to_owned(), "model-c".to_owned()],
    };
    assert_eq!(store.price_check().unwrap(), expected);

    let before = store.last_change().unwrap();
    assert!(
        !store
            .update_downloaded_prices(&[priced(0, 3)], &skipped[..1], 3)
            .unwrap()
    );
    expected.checked_at = Some(3);
    expected.skipped = vec!["model-c".to_owned()];
    assert_eq!(store.price_check().unwrap(), expected);

    for problem in PriceCheckProblem::ALL {
        store.note_failed_price_check(failure(4, *problem)).unwrap();
        expected.failure = Some(failure(4, *problem));
        assert_eq!(store.price_check().unwrap(), expected);
    }
    // Nothing that anyone copies has changed.
    assert_eq!(store.last_change().unwrap(), before);
}

#[test]
fn prices_and_how_their_check_went_are_stored_together_or_not_at_all() {
    let mut store = store_with_calls_at(&[100]);
    let before = dump(&store);
    store
        .connection
        .execute_batch(
            "CREATE TEMP TRIGGER fail BEFORE INSERT ON price_check
             BEGIN SELECT raise(ABORT, 'made to fail'); END",
        )
        .unwrap();

    store.update_downloaded_prices(&[priced(0, 3)], &[], 1).unwrap_err();

    assert_eq!(dump(&store), before);
}
