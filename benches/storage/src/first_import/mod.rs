//! Measures the first import of a real Claude Code folder. The folder is only read, and nothing that it holds is
//! printed.

mod interruption;
mod report;
mod steps;
#[cfg(test)]
mod tests;
mod transcripts;
mod whole;

use std::{
    path::{self, Path},
    time::Duration,
};

use lustrum_daemon::Config;
use lustrum_model::Source;

use crate::{Programs, dataset::Scratch, error::Error, machine};
use interruption::Interruption;
use steps::{Step, Storing};
use transcripts::{CAN_DROP_FROM_CACHE, Transcripts};
use whole::Whole;

struct Sample {
    files: usize,
    bytes: u64,
    from_memory: Whole,
    reading: Step,
    parsing: Step,
    storing: Storing,
    /// `None` where the system can't be made to read from the disk again.
    from_disk: Option<FromDisk>,
}

struct FromDisk {
    whole: Whole,
    reading: Duration,
    /// Files that may have been read from the cache after all.
    not_dropped: usize,
}

/// `folder` is the user's own Claude Code folder if it isn't given.
pub fn run(programs: &Programs, folder: Option<&Path>, samples: usize) -> Result<(), Error> {
    let interruption = Interruption::by_signal()?;
    let scratch = Scratch::new(programs.files().join("first-import"))?;
    let (measured, added_bytes) = measure_all(&programs.lustrumd(), &scratch, folder, samples, &interruption)
        // `lustrumd` is told to stop as well, so that may be noticed first.
        .map_err(|error| interruption.check().err().unwrap_or(error))?;
    println!("# First import\n");
    machine::describe("The transcripts of a real Claude Code folder")?;
    report::print(&measured, &added_bytes);
    Ok(())
}

/// Returns the samples, and how many bytes running sessions added during each.
fn measure_all(
    lustrumd: &Path,
    scratch: &Scratch,
    folder: Option<&Path>,
    samples: usize,
    interruption: &Interruption,
) -> Result<(Vec<Sample>, Vec<u64>), Error> {
    let source = source_at(folder, scratch.path())?;
    let mut transcripts = Transcripts::find(&source, interruption)?;
    let mut measured = Vec::with_capacity(samples);
    let mut added_bytes = Vec::with_capacity(samples);
    for number in 1..=samples {
        eprintln!("Sample {number} of {samples}");
        let sample = measure(lustrumd, scratch.path(), &source, &transcripts, interruption)?;
        let since = Transcripts::find(&source, interruption)?;
        added_bytes.push(since.added_since(&transcripts));
        transcripts = since;
        measured.push(sample);
    }
    Ok((measured, added_bytes))
}

/// The files must be in the system's cache.
fn measure(
    lustrumd: &Path,
    scratch: &Path,
    source: &Source,
    transcripts: &Transcripts,
    interruption: &Interruption,
) -> Result<Sample, Error> {
    let home = scratch.join("home");
    let from_memory = whole::import(lustrumd, &home, source, transcripts, interruption)?;
    let reading = steps::read(transcripts, interruption)?;
    let parsing = steps::read_and_parse(source, interruption)?;
    let storing = steps::read_parse_and_store(source, &scratch.join("steps"), interruption)?;
    let from_disk = if CAN_DROP_FROM_CACHE {
        let not_dropped = transcripts.drop_from_cache()?;
        let whole = whole::import(lustrumd, &home, source, transcripts, interruption)?;
        let not_dropped = not_dropped.max(transcripts.drop_from_cache()?);
        let reading = steps::read(transcripts, interruption)?.time;
        Some(FromDisk {
            whole,
            reading,
            not_dropped,
        })
    } else {
        None
    };
    Ok(Sample {
        files: transcripts.all().len(),
        bytes: transcripts.size(),
        from_memory,
        reading,
        parsing,
        storing,
        from_disk,
    })
}

/// As `lustrumd` would describe it without a configuration.
fn source_at(folder: Option<&Path>, home: &Path) -> Result<Source, Error> {
    let default = Config::read(&home.join("config.toml"))?.sources.into_iter().next();
    let source = default.ok_or(Error::Unexpected("there is no source by default"))?;
    let Some(folder) = folder else {
        return Ok(source);
    };
    let path = path::absolute(folder)?.into_os_string().into_string();
    Ok(Source {
        path: path.map_err(|_| Error::Unexpected("the path of the folder isn't valid Unicode"))?,
        ..source
    })
}
