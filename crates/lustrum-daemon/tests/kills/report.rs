use std::{
    collections::BTreeMap,
    fmt::{self, Display, Formatter},
    time::Duration,
};

type Tally<K> = BTreeMap<K, u32>;

#[derive(Default)]
pub struct Report {
    pub rounds: u32,
    pub lustrumd: Tally<&'static str>,
    pub worker: Tally<&'static str>,
    /// By what the worker had been doing, and why the next one had to rebuild the copy, unless it could keep it.
    pub copies: Tally<(&'static str, Option<String>)>,
    pub batches: u64,
    pub skipped_records: u32,
    pub unreported_batches: u32,
    pub unfinished_sqlite_checkpoints: u32,
    pub restarts_beside_old_worker: u32,
    pub old_workers_still_running: u32,
    /// Only where nothing tells a copy that is still in use from a damaged one.
    pub rebuilds_beside_old_worker: u32,
    pub longest_outlived: Duration,
}

pub fn count<K: Ord>(tally: &mut Tally<K>, key: K) {
    *tally.entry(key).or_default() += 1;
}

pub fn add_all<K: Ord>(tally: &mut Tally<K>, more: Tally<K>) {
    for (key, times) in more {
        *tally.entry(key).or_default() += times;
    }
}

impl Display for Report {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        writeln!(
            formatter,
            "{} rounds, {} batches, {} skipped records",
            self.rounds, self.batches, self.skipped_records
        )?;
        for (process, tally) in [("lustrumd", &self.lustrumd), ("worker", &self.worker)] {
            writeln!(formatter, "{process} killed while")?;
            for (doing, times) in tally {
                writeln!(formatter, "  {doing:<32} {times:>6}")?;
            }
        }
        writeln!(formatter, "rebuilds after the worker was killed while")?;
        for ((doing, rebuild), times) in &self.copies {
            let rebuild = rebuild.as_deref().unwrap_or("none needed");
            writeln!(formatter, "  {doing:<32} {times:>6}  {rebuild}")?;
        }
        writeln!(
            formatter,
            "batches committed just before a kill, but not reported: {}",
            self.unreported_batches
        )?;
        writeln!(
            formatter,
            "kills that cut short SQLite's own checkpoint: {}",
            self.unfinished_sqlite_checkpoints
        )?;
        writeln!(
            formatter,
            "restarts at once after a kill: {}, with the old worker still running once the next had started: {}, rebuilt because of it: {}",
            self.restarts_beside_old_worker, self.old_workers_still_running, self.rebuilds_beside_old_worker
        )?;
        write!(
            formatter,
            "longest time a killed lustrumd's worker took to go: {:?}",
            self.longest_outlived
        )
    }
}
