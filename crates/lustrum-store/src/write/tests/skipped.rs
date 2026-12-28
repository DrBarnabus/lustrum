use lustrum_model::{SkipReason, Skipped, SkippedCount};

use super::*;

fn unknown(name: &str) -> SkipReason {
    SkipReason::UnknownType {
        of: "record".to_owned(),
        name: Some(name.to_owned()).filter(|name| !name.is_empty()),
    }
}

fn malformed(error: &str) -> SkipReason {
    SkipReason::Malformed {
        error: error.to_owned(),
    }
}

fn with(reading: u32, skipped: &[(SkipReason, &[u64])]) -> Batch {
    let skipped = skipped.iter().map(|(reason, positions)| Skipped {
        reason: reason.clone(),
        positions: positions.to_vec(),
    });
    Batch {
        reading,
        skipped: skipped.collect(),
        ..batch("item-1")
    }
}

#[track_caller]
fn assert_counted(store: &Store, expected: &[(SkipReason, u64)]) {
    let mut counted = store.skipped_in("home", "item-1").unwrap();
    counted.sort_by(|one, other| one.reason.cmp(&other.reason));
    let expected = expected.iter().map(|(reason, times)| SkippedCount {
        reason: reason.clone(),
        times: *times,
    });
    assert_eq!(counted, expected.collect::<Vec<_>>());
}

#[test]
fn what_was_skipped_is_counted_once_however_often_it_is_described() {
    let mut store = empty_store();
    let first = with(1, &[(unknown("pear"), &[0, 40, 40]), (malformed("cut_off"), &[90])]);
    let second = with(1, &[(unknown("pear"), &[200]), (unknown(""), &[300])]);
    let whole = with(
        1,
        &[
            (unknown("pear"), &[0, 40, 40, 200]),
            (malformed("cut_off"), &[90]),
            (unknown(""), &[300]),
        ],
    );

    store.apply(&first).unwrap();
    assert_counted(&store, &[(malformed("cut_off"), 1), (unknown("pear"), 3)]);
    for batch in [&second, &second, &whole, &first] {
        store.apply(batch).unwrap();
        let expected = [(malformed("cut_off"), 1), (unknown(""), 1), (unknown("pear"), 4)];
        assert_counted(&store, &expected);
    }
    let before = dump(&store);
    store.apply(&first).unwrap();
    assert_eq!(dump(&store), before);
}

#[test]
fn only_what_is_new_is_counted_when_some_of_it_is_described_again() {
    let mut store = empty_store();
    for positions in [&[0, 40][..], &[40, 80]] {
        store.apply(&with(1, &[(unknown("pear"), positions)])).unwrap();
    }

    assert_counted(&store, &[(unknown("pear"), 3)]);
    assert_eq!(value::<i64>(&store, "SELECT times FROM skipped"), 3);
}

#[test]
fn a_new_reading_replaces_what_the_one_before_it_skipped() {
    let mut store = empty_store();
    store
        .apply(&with(1, &[(unknown("pear"), &[0, 40]), (unknown("plum"), &[80])]))
        .unwrap();
    let mut other = with(1, &[(unknown("plum"), &[0])]);
    other.item = "item-2".to_owned();
    store.apply(&other).unwrap();

    store.apply(&with(2, &[(unknown("pear"), &[20])])).unwrap();

    assert_counted(&store, &[(unknown("pear"), 1)]);
    store.apply(&with(3, &[])).unwrap();
    assert_counted(&store, &[]);
    assert_eq!(store.skipped_in("home", "item-2").unwrap().len(), 1);
}

#[test]
fn what_an_older_parser_skipped_is_only_listed_for_that_parser() {
    let mut store = empty_store();
    let mut by_newer = with(1, &[(unknown("plum"), &[0])]);
    (by_newer.item, by_newer.parser_version) = ("item-2".to_owned(), 2);
    let mut elsewhere = with(1, &[(unknown("fig"), &[0])]);
    elsewhere.source = "work".to_owned();
    for batch in [with(1, &[(unknown("pear"), &[0])]), by_newer, elsewhere] {
        store.apply(&batch).unwrap();
    }

    let listed = |parser_version| {
        let skipped = store.skipped("home", parser_version).unwrap();
        let skipped = skipped.into_iter();
        let skipped = skipped.map(|(item, counts)| (item, counts[0].reason.clone(), counts.len()));
        skipped.collect::<Vec<_>>()
    };

    let (first, second) = ("item-1".to_owned(), "item-2".to_owned());
    assert_eq!(
        listed(1),
        [(first, unknown("pear"), 1), (second.clone(), unknown("plum"), 1)]
    );
    assert_eq!(listed(2), [(second, unknown("plum"), 1)]);
    assert_eq!(listed(3), []);
}
