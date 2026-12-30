use std::{
    fs::File,
    io::{self, BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom},
};

use lustrum_model::{Batch, ThreadId, Timestamp};

use super::{
    checkpoint::{Checkpoint, END_LENGTH, Ends},
    disk::{Disk, Stamp},
    kind_of,
    transcript::{Transcript, metadata_of},
};
use crate::claude_code::{
    PARSER_VERSION,
    parser::{Launch, Parser, WorkflowRun},
    report::Report,
};

pub const BUFFER_LENGTH: usize = 256 * 1024;

/// What is known about a transcript that has been read before.
#[derive(Debug, Clone)]
pub struct Known {
    pub reading: u32,
    pub is_expired: bool,
    pub read_again: bool,
    /// `None` if the stored one can't be understood.
    pub checkpoint: Option<Checkpoint>,
}

impl Known {
    /// How much there is to read of the transcript, unless it turns out to be another one.
    pub fn unread_bytes(&self, size: u64) -> u64 {
        let resumed = self
            .checkpoint
            .as_ref()
            .filter(|checkpoint| !self.read_again && checkpoint.parser_version >= PARSER_VERSION);
        let read = resumed.map_or(0, |checkpoint| checkpoint.position);
        size.checked_sub(read).unwrap_or(size)
    }
}

#[derive(Debug)]
pub struct Task {
    pub path: String,
    pub transcript: Transcript,
    pub modified_at: Timestamp,
    pub known: Option<Known>,
    /// How much of the transcript is expected to be read.
    pub bytes: u64,
}

#[derive(Debug)]
pub struct Outcome {
    pub file: Stamp,
    /// `None` if there is nothing to store. The file may still have been touched, or have more of an incomplete line.
    pub reading: Option<Box<Reading>>,
    /// Keeps only the metadata from being read.
    pub metadata_failure: Option<ErrorKind>,
}

#[derive(Debug)]
pub struct Reading {
    pub batch: Batch,
    pub checkpoint: Checkpoint,
    pub report: Report,
    /// As in [`Parsed`](crate::claude_code::parser::Parsed).
    pub finished_at: Option<Timestamp>,
    /// As in [`Parsed`](crate::claude_code::parser::Parsed).
    pub prompted_at: Option<Timestamp>,
    pub launches: Vec<Launch>,
    /// Those whose calls are in this batch.
    pub started_runs: Vec<WorkflowRun>,
    /// Whether the metadata was read as well.
    pub has_metadata: bool,
}

pub fn read(disk: &Disk, task: &Task, now: Timestamp) -> io::Result<Outcome> {
    let mut file = File::open(disk.open_path(&task.path))?;
    let stamp = Stamp::from(&file.metadata()?);
    let known = task.known.as_ref();
    let known_checkpoint = known.and_then(|known| known.checkpoint.as_ref());

    let ends = match known_checkpoint {
        Some(checkpoint) => unchanged_ends(&mut file, stamp, checkpoint)?,
        None => None,
    };
    let is_same_reading =
        ends.is_some() && known_checkpoint.is_some_and(|known| known.parser_version >= PARSER_VERSION);
    let resumed = known_checkpoint.filter(|_| is_same_reading && !known.is_some_and(|known| known.read_again));
    let reading = known.map_or(1, |known| {
        if is_same_reading {
            known.reading
        } else {
            known.reading.saturating_add(1)
        }
    });
    let mut checkpoint = resumed.cloned().unwrap_or_else(|| Checkpoint {
        parser_version: PARSER_VERSION,
        workflow_runs: known_checkpoint.map_or_else(Vec::new, |known| known.workflow_runs.clone()),
        ..Checkpoint::default()
    });
    let mut ends = ends.filter(|_| resumed.is_some()).unwrap_or_default();

    let mut parser = Parser::new(
        task.transcript.thread.clone(),
        task.transcript.content,
        checkpoint.state.clone(),
        now,
    );
    let metadata = match task.transcript.thread.thread {
        ThreadId::Main => Ok(None),
        ThreadId::Subagent(_) => read_changed_metadata(disk, &task.path, checkpoint.metadata),
    };
    if let Ok(Some((stamp, json))) = &metadata {
        checkpoint.metadata = Some(*stamp);
        let described = parser.read_metadata(json);
        checkpoint.is_without_call = described.is_some_and(|thread| thread.spawning_tool_call.is_none());
    }

    let start = checkpoint.position;
    file.seek(SeekFrom::Start(start))?;
    let mut lines = BufReader::with_capacity(BUFFER_LENGTH, file.take(stamp.size.saturating_sub(start)));
    let mut line = Vec::new();
    loop {
        line.clear();
        let length = lines.read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            break;
        }
        parser.read_line(checkpoint.position, &line);
        ends.extend(&line);
        checkpoint.position += length as u64;
    }

    let has_metadata = matches!(metadata, Ok(Some(_)));
    let is_back = known.is_some_and(|known| known.is_expired);
    let metadata_failure = metadata.err().map(|error| kind_of(&error));
    if resumed.is_some() && !has_metadata && !is_back && checkpoint.position == start {
        return Ok(Outcome {
            file: stamp,
            reading: None,
            metadata_failure,
        });
    }

    let mut parsed = parser.finish();
    checkpoint.file = stamp;
    checkpoint.ends = ends.hash();
    checkpoint.state = parsed.state;
    checkpoint.parser_version = checkpoint.parser_version.min(PARSER_VERSION);
    let of_sessions = parsed.batch.sessions.iter();
    let of_sessions = of_sessions.filter_map(|session| session.first_event_at.zip(session.last_event_at));
    let of_requests = parsed.batch.client_requests.iter();
    let of_requests = of_requests.map(|request| (request.started_at, request.ended_at));
    for (first, last) in of_sessions.chain(of_requests) {
        let (earliest, latest) = checkpoint.events.unwrap_or((first, last));
        checkpoint.events = Some((earliest.min(first), latest.max(last)));
    }
    for run in &parsed.workflow_runs {
        if !checkpoint.workflow_runs.contains(run) {
            checkpoint.workflow_runs.push(run.clone());
        }
    }
    parsed.batch.item.clone_from(&task.path);
    parsed.batch.reading = reading;
    parsed.batch.checkpoint = checkpoint.encode();
    let reading = Reading {
        batch: parsed.batch,
        checkpoint,
        report: parsed.report,
        finished_at: parsed.finished_at,
        prompted_at: parsed.prompted_at,
        launches: parsed.launches,
        started_runs: parsed.workflow_runs,
        has_metadata,
    };
    Ok(Outcome {
        file: stamp,
        reading: Some(Box::new(reading)),
        metadata_failure,
    })
}

/// The ends of what has been read, or `None` if the file is no longer the one that it was read from.
fn unchanged_ends(file: &mut File, stamp: Stamp, checkpoint: &Checkpoint) -> io::Result<Option<Ends>> {
    if stamp.size < checkpoint.file.size {
        return Ok(None);
    }
    let length = checkpoint.position.min(END_LENGTH);
    let mut read_from = |start| {
        let mut end = Vec::new();
        file.seek(SeekFrom::Start(start))?;
        file.by_ref().take(length).read_to_end(&mut end)?;
        Ok::<_, io::Error>(end)
    };
    let ends = Ends {
        first: read_from(0)?,
        last: read_from(checkpoint.position - length)?,
    };
    Ok((ends.hash() == checkpoint.ends).then_some(ends))
}

/// `None` if there is none, or nothing has changed.
fn read_changed_metadata(disk: &Disk, transcript: &str, known: Option<Stamp>) -> io::Result<Option<(Stamp, Vec<u8>)>> {
    let mut file = match File::open(disk.open_path(&metadata_of(transcript))) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let stamp = Stamp::from(&file.metadata()?);
    if Some(stamp) == known {
        return Ok(None);
    }
    let mut json = Vec::new();
    file.read_to_end(&mut json)?;
    Ok(Some((stamp, json)))
}
