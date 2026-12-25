use std::{path::Path, time::Instant};

use lustrum_dataset::Spec;
use lustrum_model::{Batch, PriceOrigin};
use lustrum_store::Store;

use crate::{
    dataset::empty_folder,
    error::Error,
    events,
    output::{TIMING_COLUMNS, Timings, print_table},
    queries,
};

const EVENTS: u64 = 50_000;
const FEWEST_ROUNDS: usize = 3;
const ITEMS_IN_A_COMMIT: [usize; 3] = [1, 10, 100];

pub fn run(folder: &Path, spec: Spec, samples: usize) -> Result<(), Error> {
    let rounds = queries::fewer(samples).max(FEWEST_ROUNDS);
    let items = newest_items(spec);
    let events: u64 = items.iter().flatten().map(events::of_batch).sum();
    let mut imports = ITEMS_IN_A_COMMIT.map(|size| (size, Timings::default(), Timings::default()));
    for _ in 0..rounds {
        for (size, whole, commits) in &mut imports {
            let times = import(folder, spec, &items, *size)?;
            whole.add(times.total());
            commits.extend(times);
        }
    }

    println!("## Bulk import\n");
    println!(
        "The newest {events} events, from {} source items, {rounds} times over. The rates are those of the median \
         import, and the times are for one commit, in ms. This is only the storing: it excludes reading and parsing \
         files. The database starts empty.\n",
        items.len()
    );
    let rows = imports.map(|(size, whole, commits)| {
        let seconds = whole.median().as_secs_f64();
        let rates = [items.len() as u64, events].map(|count| format!("{:.0}", count as f64 / seconds));
        [&[size.to_string()][..], &rates, &commits.cells()].concat()
    });
    let header = [&["Items in a commit", "Items/s", "Events/s"][..], &TIMING_COLUMNS].concat();
    print_table(0, &header, rows);
    Ok(())
}

fn import(folder: &Path, spec: Spec, items: &[Vec<Batch>], size: usize) -> Result<Timings, Error> {
    let mut store = Store::open(empty_folder(folder)?.join("import.db"))?;
    store.replace_prices(PriceOrigin::Bundled, &lustrum_dataset::prices(&spec))?;
    for source in lustrum_dataset::sources() {
        store.register_source(&source)?;
    }
    let mut times = Timings::default();
    for items in items.chunks(size) {
        let started = Instant::now();
        store.apply_all(items.iter().flatten())?;
        times.add(started.elapsed());
    }
    Ok(times)
}

fn newest_items(spec: Spec) -> Vec<Vec<Batch>> {
    let mut items: Vec<Vec<Batch>> = Vec::new();
    let mut stored = 0;
    for batch in lustrum_dataset::batches(spec) {
        let is_same_item = |last: &&mut Vec<Batch>| {
            last.first()
                .is_some_and(|first| (&first.source, &first.item) == (&batch.source, &batch.item))
        };
        let events = events::of_batch(&batch);
        match items.last_mut().filter(is_same_item) {
            Some(item) => item.push(batch),
            None if stored >= EVENTS => break,
            None => items.push(vec![batch]),
        }
        stored += events;
    }
    items
}
