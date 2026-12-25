use std::{
    collections::{BTreeMap, BTreeSet},
    thread,
    time::{Duration, Instant, SystemTime},
};

use clap::Parser;
use lustrum_dataset::Spec;
use rand_xoshiro::{
    Xoshiro256PlusPlus,
    rand_core::{Rng as _, SeedableRng},
};

use crate::{
    checks::{check, processes_using},
    copy,
    lustrumd::{Analysing, Lustrumd, Writing, wait_closely},
    reference::Reference,
    report::{Report, count},
    service::Event,
    sqlite,
    support::{Home, eventually},
};

/// How often a kind of kill that came too late every time is tried again at the end.
const EXTRA_TRIES: u32 = 20;
const DAMAGED: &str = "damaged";
const ROUNDS_BETWEEN_SIGNS_OF_LIFE: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Victim {
    Lustrumd,
    Worker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Moment {
    OpeningTheDatabase,
    Applying,
    CatchingUp,
    BuildingTheCopy,
    OpeningTheCopy,
    CheckpointingTheCopy,
    ShuttingDown,
    /// The next `lustrumd` starts at once, while the old worker may still have the copy open.
    RestartingAtOnce,
    Any,
}

impl Moment {
    fn usual_length(self) -> Duration {
        Duration::from_millis(match self {
            Self::OpeningTheDatabase | Self::Applying => 5,
            Self::CatchingUp => 10,
            Self::ShuttingDown => 20,
            Self::BuildingTheCopy | Self::OpeningTheCopy | Self::RestartingAtOnce => 60,
            Self::CheckpointingTheCopy => 100,
            Self::Any => 500,
        })
    }
}

type Kill = (Victim, Moment);

const KILLS: [Kill; 14] = [
    (Victim::Lustrumd, Moment::OpeningTheDatabase),
    (Victim::Lustrumd, Moment::Applying),
    (Victim::Lustrumd, Moment::CatchingUp),
    (Victim::Lustrumd, Moment::BuildingTheCopy),
    (Victim::Lustrumd, Moment::OpeningTheCopy),
    (Victim::Lustrumd, Moment::CheckpointingTheCopy),
    (Victim::Lustrumd, Moment::ShuttingDown),
    (Victim::Lustrumd, Moment::RestartingAtOnce),
    (Victim::Lustrumd, Moment::Any),
    (Victim::Worker, Moment::CatchingUp),
    (Victim::Worker, Moment::BuildingTheCopy),
    (Victim::Worker, Moment::OpeningTheCopy),
    (Victim::Worker, Moment::CheckpointingTheCopy),
    (Victim::Worker, Moment::Any),
];

/// Kills lustrumd and its analytics worker over and over, and checks what is left each time.
#[derive(Debug, Clone, Copy, Parser)]
pub struct Campaign {
    #[arg(long)]
    rounds: u32,
    #[arg(long)]
    seed: u64,
    /// Messages and tool calls stored before the first round.
    #[arg(long)]
    events: u64,
}

impl Campaign {
    pub fn short() -> Self {
        Self {
            rounds: KILLS.len() as u32,
            seed: 1,
            events: 1_000,
        }
    }

    pub fn run(self) {
        let mut rounds = Rounds::prepare(self);
        let mut deck = Vec::new();
        for _ in 0..self.rounds {
            if deck.is_empty() {
                deck = rounds.random.shuffled(KILLS);
            }
            rounds.play(deck.pop().unwrap());
        }
        for kill in KILLS {
            for _ in 0..EXTRA_TRIES {
                if !rounds.landed.contains(&kill) {
                    rounds.play(kill);
                }
            }
            assert!(rounds.landed.contains(&kill), "{kill:?} never came in time");
        }
        rounds.finish();
    }
}

struct Random(Xoshiro256PlusPlus);

impl Random {
    fn fraction(&mut self) -> f64 {
        (self.0.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.0.next_u64() % bound
    }

    fn shuffled(&mut self, mut kills: [Kill; KILLS.len()]) -> Vec<Kill> {
        for last in (1..kills.len()).rev() {
            kills.swap(last, self.below(last as u64 + 1) as usize);
        }
        kills.to_vec()
    }
}

struct Rounds {
    campaign: Campaign,
    spec: Spec,
    random: Random,
    home: Home,
    reference: Reference,
    committed: u64,
    is_copy_usable: bool,
    /// At the start of the round, or after its kill.
    has_lacked_headers: bool,
    last_checkpointed: SystemTime,
    /// How long after the start of a moment its kill may come. It adapts to how long that lasts on this machine.
    latest: BTreeMap<Moment, Duration>,
    latest_kill: Option<Kill>,
    landed: BTreeSet<Kill>,
    report: Report,
    started: Instant,
}

impl Rounds {
    fn prepare(campaign: Campaign) -> Self {
        let started = Instant::now();
        let spec = Spec::new(campaign.seed, campaign.events);
        let home = Home::new();
        lustrum_dataset::load(&mut home.store(), spec).unwrap();
        Self {
            campaign,
            spec,
            random: Random(Xoshiro256PlusPlus::seed_from_u64(campaign.seed)),
            reference: Reference::new(&home, spec),
            committed: 0,
            is_copy_usable: false,
            has_lacked_headers: false,
            last_checkpointed: sqlite::last_checkpointed(&home.data()),
            latest: BTreeMap::new(),
            latest_kill: None,
            landed: BTreeSet::new(),
            report: Report::default(),
            started,
            home,
        }
    }

    fn start(&mut self) -> Lustrumd {
        self.last_checkpointed = sqlite::last_checkpointed(&self.home.data());
        self.has_lacked_headers = copy::lacks_headers(&self.home.data());
        Lustrumd::start(&self.home, self.spec, self.committed)
    }

    fn play(&mut self, kill: Kill) {
        self.report.rounds += 1;
        self.latest_kill = Some(kill);
        let (victim, moment) = kill;
        let latest = *self.latest.entry(moment).or_insert(moment.usual_length());
        let has_landed = match moment {
            Moment::RestartingAtOnce => self.restart_at_once(latest),
            _ => self.kill_at(victim, moment, latest),
        };
        if has_landed {
            self.landed.insert(kill);
        }
        if !matches!(moment, Moment::RestartingAtOnce | Moment::Any) {
            self.latest
                .insert(moment, latest.mul_f64(if has_landed { 1.1 } else { 0.7 }));
        }
        if self.report.rounds.is_multiple_of(ROUNDS_BETWEEN_SIGNS_OF_LIFE) {
            println!("{} rounds in {:.0?}", self.report.rounds, self.started.elapsed());
        }
    }

    /// Returns whether the kill came in time.
    fn kill_at(&mut self, victim: Victim, moment: Moment, latest: Duration) -> bool {
        let folder = self.home.data();
        self.prepare_copy_for(moment);
        let old_checkpoint = copy::unfinished_checkpoint(&folder);
        let old_log_length = copy::log_length(&folder);

        let mut lustrumd = self.start();
        self.wait_for(moment, &mut lustrumd, old_log_length);
        thread::sleep(latest.mul_f64(self.random.fraction()));

        let is_copy_in_use = copy::is_in_use(&folder);
        let (writing, analysing, checkpoint) = match victim {
            Victim::Lustrumd => {
                let writing = self.kill_lustrumd(&mut lustrumd);
                self.has_lacked_headers |= copy::lacks_headers(&folder);
                (writing, lustrumd.analysing(), copy::unfinished_checkpoint(&folder))
            }
            Victim::Worker => {
                let analysing = lustrumd.kill_worker();
                self.has_lacked_headers |= copy::lacks_headers(&folder);
                let checkpoint = copy::unfinished_checkpoint(&folder);
                let is_stopping = self.random.fraction() < 0.5;
                if is_stopping {
                    lustrumd.close_input();
                }
                let analysing = lustrumd.was_still(analysing);
                if !is_stopping {
                    lustrumd.wait_for_new_worker_to_answer();
                }
                assert!(lustrumd.stop().success());
                (None, analysing, checkpoint)
            }
        };
        let was_checkpointing = checkpoint.is_some() && checkpoint != old_checkpoint;
        let (doing, analysing) = self.describe(analysing, is_copy_in_use, was_checkpointing);
        count(&mut self.report.worker, doing);

        let was_copy_usable = self.is_copy_usable;
        let rebuilt = lustrumd.rebuild_after_crash().map(str::to_owned);
        let is_caught_up = victim == Victim::Worker;
        let rebuild = self.check_after(vec![lustrumd], is_caught_up, false).or(rebuilt);
        if was_copy_usable || analysing.is_some() {
            count(&mut self.report.copies, (doing, rebuild));
        }
        moment == Moment::Any || [writing, analysing].contains(&Some(moment))
    }

    fn restart_at_once(&mut self, latest: Duration) -> bool {
        let folder = self.home.data();
        if !self.is_copy_usable {
            copy::remove(&folder);
        }
        let mut killed = self.start();
        // Without them it would look damaged, and the next worker could replace it before that was seen.
        wait_closely("a worker opens a copy that has its headers", || {
            copy::is_in_use(&folder) && copy::has_headers(&folder)
        });
        thread::sleep(latest.mul_f64(self.random.fraction()));
        killed.kill();
        let had_worker = killed.analysing() != Analysing::NoWorker;
        let mut next = Lustrumd::start(&self.home, self.spec, killed.committed);
        let is_old_worker_running = killed.is_worker_running();
        next.wait_for_new_worker_to_answer();
        assert!(next.stop().success());
        killed.wait_for_workers_to_go();

        self.report.restarts_beside_old_worker += 1;
        self.report.old_workers_still_running += u32::from(is_old_worker_running);
        let is_damaged = next.rebuilds().any(|reason| reason == DAMAGED);
        self.report.rebuilds_beside_old_worker += u32::from(is_damaged);
        self.check_after(vec![killed, next], true, is_old_worker_running);
        had_worker
    }

    fn describe(
        &self,
        analysing: Analysing,
        is_copy_in_use: bool,
        was_checkpointing: bool,
    ) -> (&'static str, Option<Moment>) {
        match analysing {
            Analysing::NoWorker => ("nothing, because none had started", None),
            _ if was_checkpointing => ("checkpointing the copy", Some(Moment::CheckpointingTheCopy)),
            Analysing::Opening if !is_copy_in_use => ("starting", None),
            Analysing::Opening if self.is_copy_usable => ("opening the copy", Some(Moment::OpeningTheCopy)),
            Analysing::Opening => ("building the copy", Some(Moment::BuildingTheCopy)),
            Analysing::CatchingUp => ("catching up", Some(Moment::CatchingUp)),
            Analysing::Idle => ("idle", None),
        }
    }

    fn prepare_copy_for(&mut self, moment: Moment) {
        match moment {
            Moment::BuildingTheCopy => {
                copy::remove(&self.home.data());
                self.is_copy_usable = false;
            }
            Moment::OpeningTheCopy | Moment::CheckpointingTheCopy if !self.is_copy_usable => self.run_without_a_kill(),
            _ => {}
        }
        if moment == Moment::CheckpointingTheCopy {
            copy::fill_log(&self.home.data());
        }
    }

    fn wait_for(&mut self, moment: Moment, lustrumd: &mut Lustrumd, old_log_length: Option<u64>) {
        let folder = self.home.data();
        match moment {
            Moment::OpeningTheDatabase => lustrumd.wait_for(|_, event| matches!(event, Event::Opening)),
            Moment::Applying => {
                let first = self.committed + 1 + self.random.below(20);
                lustrumd.wait_for(|_, event| matches!(event, Event::Applying(number) if *number >= first));
            }
            Moment::CatchingUp => {
                let answers = 1 + self.random.below(5) as u32;
                lustrumd.wait_for(|lustrumd, event| lustrumd.answers >= answers && matches!(event, Event::Asking));
            }
            Moment::BuildingTheCopy | Moment::OpeningTheCopy => {
                wait_closely("a worker opens the copy", || copy::is_in_use(&folder));
                lustrumd.wait_for_worker();
            }
            Moment::CheckpointingTheCopy => {
                lustrumd.wait_for_worker();
                wait_closely("a checkpoint begins", || {
                    copy::has_begun_checkpoint(&folder, old_log_length)
                });
            }
            Moment::ShuttingDown => {
                lustrumd.wait_for(|_, event| matches!(event, Event::Answered { .. }));
                lustrumd.close_input();
                lustrumd.wait_for(|_, event| matches!(event, Event::Stopping));
            }
            Moment::RestartingAtOnce | Moment::Any => {}
        }
    }

    fn kill_lustrumd(&mut self, lustrumd: &mut Lustrumd) -> Option<Moment> {
        let killed_at = Instant::now();
        let was_running = lustrumd.kill();
        lustrumd.wait_for_workers_to_go();
        self.report.longest_outlived = self.report.longest_outlived.max(killed_at.elapsed());
        let is_checkpoint_unfinished = sqlite::has_unfinished_checkpoint(&self.home.data(), self.last_checkpointed);
        self.report.unfinished_sqlite_checkpoints += u32::from(is_checkpoint_unfinished);
        let (doing, moment) = match lustrumd.writing {
            _ if !was_running => ("nothing, because it had finished", None),
            Writing::Loading => ("starting", None),
            Writing::Opening => ("opening the database", Some(Moment::OpeningTheDatabase)),
            Writing::Applying => ("applying a batch", Some(Moment::Applying)),
            Writing::BetweenBatches => ("between batches", None),
            Writing::Stopping => ("shutting down", Some(Moment::ShuttingDown)),
        };
        count(&mut self.report.lustrumd, doing);
        moment
    }

    /// Takes every `lustrumd` of the round, all of them gone by now. Returns why the next worker will have to rebuild
    /// the copy, if it will.
    fn check_after(&mut self, round: Vec<Lustrumd>, is_caught_up: bool, met_old_worker: bool) -> Option<String> {
        self.committed = round.last().unwrap().committed;
        let mut is_usable = self.is_copy_usable;
        for (index, lustrumd) in round.iter().enumerate() {
            // Elsewhere, DuckDB's own lock can't be told from damage.
            let may_find_copy_in_use = !cfg!(windows) && met_old_worker && index > 0;
            for reason in lustrumd.rebuilds() {
                assert!(
                    self.is_expected(reason, is_usable) || (may_find_copy_in_use && reason == DAMAGED),
                    "a usable copy was rebuilt: {reason}"
                );
                // A worker only logs a rebuild once it is committed.
                is_usable = true;
            }
            is_usable |= lustrumd.answers > 0;
        }
        drop(round);
        let found = check(&self.home, &mut self.reference, self.committed, is_caught_up);
        self.committed += u64::from(found.has_unreported_batch);
        self.report.unreported_batches += u32::from(found.has_unreported_batch);
        assert!(
            !is_caught_up || found.rebuild_reason.is_none(),
            "{:?}",
            found.rebuild_reason
        );

        if let Some(reason) = &found.rebuild_reason {
            assert!(
                self.is_expected(reason, is_usable),
                "a usable copy must be rebuilt: {reason}"
            );
        }
        self.is_copy_usable = found.rebuild_reason.is_none();
        found.rebuild_reason
    }

    fn is_expected(&self, rebuild_reason: &str, was_copy_usable: bool) -> bool {
        let was_cut_short = match rebuild_reason {
            "missing" | "unfinished" => true,
            DAMAGED => self.has_lacked_headers,
            _ => false,
        };
        was_cut_short && !was_copy_usable
    }

    fn run_without_a_kill(&mut self) {
        let mut lustrumd = self.start();
        let first = lustrumd.committed;
        lustrumd.wait_for(|lustrumd, _| lustrumd.answers > 2 && lustrumd.committed > first);
        assert!(lustrumd.stop().success());
        self.check_after(vec![lustrumd], true, false);
    }

    fn finish(mut self) {
        self.run_without_a_kill();
        eventually("every process has gone", || processes_using(&self.home) == 0);
        self.report.batches = self.committed;
        println!("{}", self.report);
    }
}

impl Drop for Rounds {
    fn drop(&mut self) {
        if thread::panicking() {
            let Campaign { rounds, seed, events } = self.campaign;
            eprintln!(
                "Failed with seed {seed} in round {}, {:?}. To repeat the same plan: just kills {rounds} {seed} {events}",
                self.report.rounds, self.latest_kill
            );
            eprintln!("The moment of each kill will differ, so it may take several tries.");
            eprintln!("What it left is in {}", self.home.keep().display());
        }
    }
}
