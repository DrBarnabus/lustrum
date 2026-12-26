use std::time::Duration;

use super::{Sample, whole::Whole};
use crate::{
    memory::MEMORY_COLUMNS,
    output::{Numbers, print_table},
};

const TARGET_SECONDS: f64 = 10.0;
const TARGET_BYTES: f64 = 750e6;

pub fn print(samples: &[Sample], added_bytes: &[u64]) {
    let row = |name: &str, decimals, number: &dyn Fn(&Sample) -> f64| {
        let numbers: Numbers = samples.iter().map(number).collect();
        [&[name.to_owned()][..], &numbers.cells(decimals)].concat()
    };
    println!(
        "{} samples. MB are millions of bytes, kB are thousands, and events are API messages and tool calls. The set of \
         files is fixed at the start of each sample. What running sessions add to them afterwards, or in new files, \
         can be read as well, but is neither waited for nor counted in their size. What was deleted meanwhile isn't \
         subtracted from it.\n",
        samples.len()
    );
    let added: Numbers = added_bytes.iter().map(|bytes| *bytes as f64 / 1e3).collect();
    let rows = [
        row("Files", 0, &|sample| sample.files as f64),
        row("Size, MB", 1, &|sample| megabytes(sample.bytes)),
        [&["Added during a sample, kB".to_owned()][..], &added.cells(0)].concat(),
        row("Events stored", 0, &|sample| f64::from(sample.from_memory.events)),
    ];
    print_table(1, &["Transcripts", "Median", "Range"], rows);

    println!("## The whole import\n");
    println!(
        "From starting `lustrumd` with an empty database until every transcript in the set was stored, which is noticed \
         up to about 10 ms late. The time for 750 MB assumes that it grows in proportion to the size. The processor time \
         is that of all threads together, and the memory is the highest seen by looking every 20 ms.\n\n\
         **From memory:** every file had just been read, so the system had it in its cache. {}\n",
        if samples.iter().any(|sample| sample.from_disk.is_some()) {
            "**From disk:** the system was asked to drop the contents of the transcripts and the files beside them from \
             its cache first. The folder listings, `lustrumd` itself and any file that a program had open could stay in \
             it, and so could whatever the disk caches by itself. An import straight after a restart can \
             therefore be slower still, and isn't measured."
        } else {
            "An import that reads from the disk isn't measured, because this system only empties its cache for an \
             administrator."
        }
    );
    let from_memory: Vec<_> = samples
        .iter()
        .map(|sample| (sample.bytes, &sample.from_memory))
        .collect();
    let from_disk: Vec<_> = samples
        .iter()
        .filter_map(|sample| Some((sample.bytes, &sample.from_disk.as_ref()?.whole)))
        .collect();
    let mut times = Vec::new();
    let mut used = Vec::new();
    for (name, wholes) in [("Memory", from_memory), ("Disk", from_disk)] {
        if wholes.is_empty() {
            continue;
        }
        let cells = |decimals, number: &dyn Fn(&(u64, &Whole)) -> f64| {
            wholes.iter().map(number).collect::<Numbers>().cells(decimals)
        };
        let name = [name.to_owned()];
        times.push(
            [
                &name[..],
                &cells(2, &|(_, whole)| whole.time.as_secs_f64()),
                &cells(2, &|(bytes, whole)| for_target(whole.time, *bytes)),
                &[format!("{TARGET_SECONDS:.0}")],
            ]
            .concat(),
        );
        used.push(
            [
                &name[..],
                &cells(2, &|(_, whole)| whole.used.processor_time.as_secs_f64()),
                &cells(1, &|(_, whole)| whole.used.highest.own_mebibytes()),
            ]
            .concat(),
        );
    }
    let header = ["Read from", "Time, s", "Range", "For 750 MB, s", "Range", "Target, s"];
    print_table(1, &header, times);
    let [memory, _] = MEMORY_COLUMNS;
    let memory = format!("{memory}, MiB");
    let header = ["Read from", "Processor time, s", "Range", &memory, "Range"];
    print_table(1, &header, used);

    println!("## Where the time goes\n");
    println!(
        "The same work inside this program, with the files in memory. Files are read and parsed by several threads while \
         one stores what they found, so the steps overlap. Each row is therefore a run of its own that also does what \
         the rows above it do, and the difference between two rows is only what the later step adds, not how long it \
         takes. Processor times nearly add up, so there the difference is roughly the work of that step.\n\n\
         - **Reading** is the transcripts alone, with as many threads as the collector and in the same order. The \
         metadata beside subagents is left to the next row.\n\
         - **Parsing** includes finding the files, their projects and which call started a subagent.\n\
         - **Storing** starts from an empty database that already has its prices. Commits are the part of that run in \
         which something was being stored, while the other threads went on reading.\n\
         - The whole import also starts the process, creates and prices the database, and starts to watch the folder.\n"
    );
    let step = |name: &str, time: &dyn Fn(&Sample) -> Duration, processor: Option<&dyn Fn(&Sample) -> Duration>| {
        let cells = |time: &dyn Fn(&Sample) -> Duration| {
            let times = samples.iter().map(|sample| time(sample).as_secs_f64());
            times.collect::<Numbers>().cells(2)
        };
        let processor = processor.map_or_else(Default::default, cells);
        [&[name.to_owned()][..], &cells(time), &processor].concat()
    };
    let rows = [
        step(
            "Reading",
            &|sample| sample.reading.time,
            Some(&|sample| sample.reading.processor_time),
        ),
        step(
            "Reading and parsing",
            &|sample| sample.parsing.time,
            Some(&|sample| sample.parsing.processor_time),
        ),
        step(
            "Reading, parsing and storing",
            &|sample| sample.storing.step.time,
            Some(&|sample| sample.storing.step.processor_time),
        ),
        step("Commits within that", &|sample| sample.storing.commits, None),
    ];
    print_table(1, &["Step", "Time, s", "Range", "Processor time, s", "Range"], rows);
    let from_disk: Numbers = samples
        .iter()
        .filter_map(|sample| Some(sample.from_disk.as_ref()?.reading.as_secs_f64()))
        .collect();
    if !from_disk.is_empty() {
        let [median, range] = from_disk.cells(2);
        println!("Reading alone takes {median} s ({range}) from the disk.\n");
        let not_dropped = samples
            .iter()
            .filter_map(|sample| Some(sample.from_disk.as_ref()?.not_dropped));
        println!(
            "The most files in one sample that the system refused to drop from its cache: {}.\n",
            not_dropped.max().unwrap_or_default()
        );
    }
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / 1e6
}

fn for_target(time: Duration, bytes: u64) -> f64 {
    time.as_secs_f64() * TARGET_BYTES / bytes as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_scaled_to_the_size_of_the_target() {
        assert_eq!(for_target(Duration::from_secs(3), 1_500_000_000), 1.5);
    }
}
