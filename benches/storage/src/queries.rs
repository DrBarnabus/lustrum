use std::{
    iter,
    path::PathBuf,
    time::{Duration, Instant},
};

use lustrum_daemon::{DataFolder, Limits, RequestError, Supervisor};
use lustrum_dataset::Spec;
use lustrum_query::worker::{Answer, Request};

use crate::{
    error::Error,
    home::{Home, Saved},
    live::{Commits, Writer},
    memory::{self, Memory, Watched},
    output::Timings,
    requests::Question,
};

/// So few that what is committed meanwhile adds little to the last 7 days.
pub const ROUNDS_BETWEEN_RESTARTS: usize = 2;

pub struct Workers {
    pub folder: DataFolder,
    pub program: PathBuf,
}

/// Times are in the order of the questions.
pub struct Running {
    pub times: Vec<Timings>,
    pub memory: Watched,
    pub peak_memory_for_all_time: Memory,
    pub commits: Commits,
    /// The most events that were committed between two restarts while requests for a few days were timed.
    pub most_added: u64,
}

#[derive(Default)]
pub struct Rebuilds {
    pub until_ready: Timings,
    pub until_answered: Timings,
    /// How long clients waited each time before they were told that the copy is still being prepared.
    pub until_told_to_wait: Timings,
    /// While nothing but the copy itself was asked for.
    pub peak_memory: Memory,
}

struct Reply {
    answer: Answer,
    waited: Duration,
    told_to_wait_after: Vec<Duration>,
}

/// As a client that asks again at once if the copy is still being prepared.
fn ask(supervisor: &Supervisor, request: &Request) -> Result<Reply, Error> {
    let started = Instant::now();
    let mut told_to_wait_after = Vec::new();
    loop {
        let asked = Instant::now();
        match supervisor.request(request) {
            Ok(answer) => {
                return Ok(Reply {
                    answer,
                    waited: started.elapsed(),
                    told_to_wait_after,
                });
            }
            Err(RequestError::Preparing) => told_to_wait_after.push(asked.elapsed()),
            Err(error) => return Err(error.into()),
        }
    }
}

/// How long its requests take together.
fn ask_all(supervisor: &Supervisor, question: &Question) -> Result<Duration, Error> {
    let waits = question
        .requests
        .iter()
        .map(|request| Ok(ask(supervisor, request)?.waited));
    waits.sum()
}

/// How often to sample what takes long.
pub fn fewer(samples: usize) -> usize {
    samples.div_ceil(4)
}

fn no_times(count: usize) -> Vec<Timings> {
    iter::repeat_n(Timings::default(), count).collect()
}

/// A slow answer is timed rather than given up on.
fn patient() -> Limits {
    Limits {
        answer: Duration::from_mins(2),
        ..Limits::default()
    }
}

impl Workers {
    /// The worker itself only starts once something is asked.
    fn supervise(&self, limits: Limits) -> Result<Supervisor, Error> {
        let (program, folder) = (self.program.clone(), self.folder.clone());
        Ok(Supervisor::start(program, folder, limits)?)
    }

    pub fn answer(&self, request: &Request) -> Result<Answer, Error> {
        Ok(ask(&self.supervise(patient())?, request)?.answer)
    }

    pub fn while_rebuilding(
        &self,
        home: &Home,
        writer: &mut Writer,
        samples: usize,
        request: &Request,
    ) -> Result<(Rebuilds, Commits), Error> {
        writer.during(|_| {
            let mut rebuilds = Rebuilds::default();
            for _ in 0..samples {
                home.remove_copy()?;
                let supervisor = self.supervise(Limits::default())?;
                let (ready, memory) = memory::watch(|| supervisor.worker_id(), || ask(&supervisor, &Request::CatchUp))?;
                rebuilds.peak_memory = rebuilds.peak_memory.highest(memory.highest);
                rebuilds.until_ready.add(ready.waited);
                drop(supervisor);

                home.remove_copy()?;
                let answered = ask(&self.supervise(Limits::default())?, request)?;
                rebuilds.until_answered.add(answered.waited);
                for wait in ready.told_to_wait_after.into_iter().chain(answered.told_to_wait_after) {
                    rebuilds.until_told_to_wait.add(wait);
                }
            }
            Ok(rebuilds)
        })
    }

    pub fn while_running(
        &self,
        home: &Home,
        spec: Spec,
        samples: usize,
        questions: &[Question],
    ) -> Result<Running, Error> {
        let mut running = Running {
            times: no_times(questions.len()),
            memory: Watched::default(),
            peak_memory_for_all_time: Memory::default(),
            commits: Commits::default(),
            most_added: 0,
        };
        for first in (0..samples).step_by(ROUNDS_BETWEEN_RESTARTS) {
            let rounds = ROUNDS_BETWEEN_RESTARTS.min(samples - first);
            let (memory, commits) = self.time_from_start(home, spec, rounds, questions, false, &mut running.times)?;
            running.memory = Watched {
                highest: running.memory.highest.highest(memory.highest),
                ..memory
            };
            running.most_added = running.most_added.max(commits.events);
            running.commits.extend(commits);
        }
        let (memory, commits) =
            self.time_from_start(home, spec, fewer(samples), questions, true, &mut running.times)?;
        running.peak_memory_for_all_time = memory.highest;
        running.commits.extend(commits);
        Ok(running)
    }

    /// Asks everything once before anything is timed or committed, so that no time includes reading the copy from the
    /// disk.
    fn time_from_start(
        &self,
        home: &Home,
        spec: Spec,
        rounds: usize,
        questions: &[Question],
        is_slow: bool,
        times: &mut [Timings],
    ) -> Result<(Watched, Commits), Error> {
        home.start()?;
        let mut writer = Writer::start(&home.data(), spec)?;
        let supervisor = self.supervise(patient())?;
        let mut asked: Vec<_> = questions
            .iter()
            .zip(times)
            .filter(|(question, _)| question.is_slow == is_slow)
            .collect();
        for (question, _) in &asked {
            ask_all(&supervisor, question)?;
        }
        let (((), memory), commits) = writer.during(|commits| {
            memory::watch(
                || supervisor.worker_id(),
                || {
                    for _ in 0..rounds {
                        for (question, times) in &mut asked {
                            commits.wait()?;
                            times.add(ask_all(&supervisor, question)?);
                        }
                    }
                    Ok(())
                },
            )
        })?;
        Ok((memory, commits))
    }

    /// Asks the same thing for a while, again as soon as it is answered. Returns how often it was.
    pub fn without_a_pause(
        &self,
        home: &Home,
        spec: Spec,
        duration: Duration,
        question: &Question,
    ) -> Result<(u64, Commits), Error> {
        home.start()?;
        let mut writer = Writer::start(&home.data(), spec)?;
        let supervisor = self.supervise(patient())?;
        ask_all(&supervisor, question)?;
        writer.during(|_| {
            let started = Instant::now();
            let mut answers = 0;
            while started.elapsed() < duration {
                ask_all(&supervisor, question)?;
                answers += 1;
            }
            Ok(answers)
        })
    }

    /// Asks a new worker each time, which finds the copy as it was saved.
    pub fn once_stopped(
        &self,
        home: &Home,
        samples: usize,
        questions: &[(Saved, Question)],
    ) -> Result<Vec<Timings>, Error> {
        let mut times = no_times(questions.len());
        for _ in 0..samples {
            for ((copy, question), times) in questions.iter().zip(&mut times) {
                home.restore_copy(*copy)?;
                times.add(ask_all(&self.supervise(patient())?, question)?);
            }
        }
        Ok(times)
    }
}
