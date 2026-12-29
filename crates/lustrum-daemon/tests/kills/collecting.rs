use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Display, Formatter},
    fs::{self, File},
    mem,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use lustrum_daemon::DataFolder;
use lustrum_model::{DateRange, ReindexRequest, Timestamp};
use lustrum_protocol::{Client, stop_service};
use rusqlite::{Connection, OpenFlags};
use tempfile::TempDir;

use crate::{
    answers,
    answers::{Answers, State},
    campaign,
    checks::{assert_sound, duplicate},
    clients::{Clients, Said, now},
    facts::Facts,
    lustrumd::{PATIENCE, rebuild_reason, wait_closely},
    platform::Process,
    programs::{Programs, Upgrade},
    random::Random,
    report::{add_all, count},
    running,
    running::Running,
    sessions::Sessions,
    settings::{Edit, Settings},
    support::{Claude, Home, eventually, lustrumd},
};

/// Kills in each database, after the one during its first import.
const LATER_KILLS: u32 = 5;
const FOLDERS: u32 = 3;
const MOST_TIME_BETWEEN_CHANGES: Duration = Duration::from_millis(15);
const LONGEST_LIFE: Duration = Duration::from_millis(600);
/// Long enough for clients to be told of whatever was collected last.
const QUIET: Duration = Duration::from_millis(200);
/// How soon a `lustrumd` is killed again that has just replaced one.
const LATEST_AFTER_A_START: Duration = Duration::from_millis(150);
/// Until it is noticed that a file can't be understood takes seconds, so not every database waits for it.
const DATABASES_FOR_AN_UNFINISHED_FILE: u32 = 3;
/// How many more databases are tried for something that hasn't happened yet.
const EXTRA_DATABASES: u32 = 10;

/// How much of what the clients said is told after a failure.
const LAST_WORDS: usize = 10;

const TAKES_UP: &str = "config.toml has changed, and is taken up";
const HAS_TAKEN_UP: &str = "the changed configuration is in use";
const STAYS_AS_BEFORE: &str = "the configuration from before stays in use";
const NOT_UNDERSTOOD: &str = "config.toml can't be understood";
const HAS_READ_AGAIN: &str = "what the source still has was read again";

/// Kills `lustrumd` over and over while it collects from sessions that change, and while clients ask it and start it
/// again. Checks what it ends up with.
#[derive(Debug, Clone, Copy)]
pub struct Campaign {
    rounds: u32,
    seed: u64,
    sessions: u32,
}

impl From<campaign::Campaign> for Campaign {
    fn from(campaign: campaign::Campaign) -> Self {
        Self {
            rounds: campaign.rounds,
            seed: campaign.seed,
            sessions: 90,
        }
    }
}

/// What `lustrumd` was doing when it was killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Doing {
    FirstImport,
    Following,
    Reindexing,
    StartingAfterReindex,
    TakingUpConfiguration,
}

impl Doing {
    const ALL: [Self; 5] = [
        Self::FirstImport,
        Self::Following,
        Self::Reindexing,
        Self::StartingAfterReindex,
        Self::TakingUpConfiguration,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::FirstImport => "importing for the first time",
            Self::Following => "following changes",
            Self::Reindexing => "in the middle of a reindex",
            Self::StartingAfterReindex => "starting after a reindex was cut off",
            Self::TakingUpConfiguration => "taking up a changed configuration",
        }
    }
}

#[derive(Default)]
pub struct Tally {
    databases: u32,
    /// After each of these, everything was looked at.
    checked_kills: u32,
    kills: BTreeMap<Doing, u32>,
    missed: BTreeMap<Doing, u32>,
    unchecked_kills: u32,
    edits: BTreeMap<Edit, u32>,
    unfinished_files_noticed: u32,
    starts_with_an_unfinished_file: u32,
    changes: u32,
    vanished: usize,
    left_behind: usize,
    skipped_records: usize,
    clients: answers::Tally,
    running: running::Tally,
}

impl Tally {
    fn add(&mut self, of_database: Self) {
        self.databases += 1;
        self.checked_kills += of_database.checked_kills;
        add_all(&mut self.kills, of_database.kills);
        add_all(&mut self.missed, of_database.missed);
        self.unchecked_kills += of_database.unchecked_kills;
        add_all(&mut self.edits, of_database.edits);
        self.unfinished_files_noticed += of_database.unfinished_files_noticed;
        self.starts_with_an_unfinished_file += of_database.starts_with_an_unfinished_file;
        self.changes += of_database.changes;
        self.vanished += of_database.vanished;
        self.left_behind += of_database.left_behind;
        self.skipped_records += of_database.skipped_records;
        self.clients.add(of_database.clients);
        self.running.add(of_database.running);
    }

    /// Without this, a run in which something never happened would look like a success.
    fn has_everything(&self) -> bool {
        Doing::ALL.iter().all(|doing| self.kills.contains_key(doing))
            && Edit::ALL.iter().all(|edit| self.edits.contains_key(edit))
            && self.unfinished_files_noticed > 0
            && self.starts_with_an_unfinished_file > 0
            && self.left_behind > 0
            && self.skipped_records > 0
            && self.clients.has_everything()
            && self.running.has_everything()
    }
}

impl Display for Tally {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        writeln!(
            formatter,
            "{} databases, {} changes to sessions, {} transcripts that vanished or were replaced, {} facts about \
             sessions that were deleted, {} rows about skipped records",
            self.databases, self.changes, self.vanished, self.left_behind, self.skipped_records
        )?;
        writeln!(formatter, "lustrumd killed while")?;
        for doing in Doing::ALL {
            let [times, missed] = [&self.kills, &self.missed].map(|tally| tally.get(&doing).copied().unwrap_or(0));
            writeln!(
                formatter,
                "  {:<38} {times:>6}  and {missed} tries that came too early or too late",
                doing.name()
            )?;
        }
        writeln!(
            formatter,
            "  {:<38} {:>6}  without looking at what was left\nstopped by a client {:>26}",
            "a client had just started it", self.unchecked_kills, self.clients.stops
        )?;
        writeln!(formatter, "changes to the configuration")?;
        for edit in Edit::ALL {
            writeln!(
                formatter,
                "  {:<38} {:>6}",
                edit.name(),
                self.edits.get(&edit).copied().unwrap_or(0)
            )?;
        }
        for (name, times) in [
            ("unfinished file, noticed while it ran", self.unfinished_files_noticed),
            ("unfinished file, found by a start", self.starts_with_an_unfinished_file),
        ] {
            writeln!(formatter, "  {name:<38} {times:>6}")?;
        }
        write!(formatter, "{}\n{}", self.clients, self.running)
    }
}

/// How long after the start of something its kill may come. They adapt to how long it lasts on this machine.
struct Latest {
    first_import: Duration,
    reindex: Duration,
    taking_up: Duration,
}

impl Campaign {
    pub fn short() -> Self {
        Self {
            rounds: 1 + LATER_KILLS,
            seed: 1,
            sessions: 40,
        }
    }

    pub fn run(self) {
        let started = Instant::now();
        let mut programs = Programs::new();
        let mut latest = Latest {
            first_import: Duration::from_millis(200),
            reindex: Duration::from_millis(100),
            taking_up: Duration::from_millis(20),
        };
        let mut tally = Tally::default();
        while tally.checked_kills < self.rounds || !tally.has_everything() {
            assert!(
                tally.databases < self.rounds.div_ceil(1 + LATER_KILLS) + EXTRA_DATABASES,
                "something never happened\n{tally}"
            );
            Collection::new(self, tally.databases, &mut programs).play(&mut latest, &mut tally);
        }
        println!(
            "{} kills while collecting in {:.0?}\n{tally}",
            tally.checked_kills,
            started.elapsed()
        );
    }
}

/// One database, and the sessions that it is collected from.
struct Collection<'a> {
    campaign: Campaign,
    /// How many databases came before.
    number: u32,
    seed: u64,
    /// The same for each seed, whatever happens and however long it takes.
    plan: Random,
    /// For whatever happens as often as there is time for it.
    random: Random,
    folder: TempDir,
    sessions: Vec<Sessions>,
    running: Running,
    settings: Settings,
    // Whoever can start a `lustrumd` goes before the folder that it uses.
    clients: Option<Clients>,
    programs: &'a mut Programs,
    home: Home,
    log: Log,
    answers: Answers,
    /// Every message that was ever found in the database after a kill.
    messages: BTreeSet<String>,
    /// What was found about sessions that no longer exist.
    left_behind: BTreeSet<String>,
    /// Whether the copy that the last checked kill left was complete. Then nobody has to build it again.
    is_copy_usable: bool,
    /// Whether a `lustrumd` can have started beside the worker of the one before since the last checked kill.
    may_meet_old_worker: bool,
    /// What was left by the last kill that was to be checked.
    looking: Option<JoinHandle<Option<Found>>>,
    tally: Tally,
}

impl<'a> Collection<'a> {
    fn new(campaign: Campaign, number: u32, programs: &'a mut Programs) -> Self {
        let seed = campaign.seed.wrapping_mul(1_000_003).wrapping_add(number.into());
        let folder = tempfile::tempdir().unwrap();
        let folders = (0..FOLDERS).map(|number| Claude::new(folder.path().join(number.to_string())));
        let folders: Vec<_> = folders.collect();
        let sessions = folders.iter().zip(0..).map(|(claude, number)| {
            let random = Random::new(!seed.wrapping_add(u64::from(number) << 32));
            Sessions::new(claude.clone(), number, random, campaign.sessions / FOLDERS, 25)
        });
        let mut sessions: Vec<_> = sessions.collect();
        let running = Running::new(&mut sessions, Random::new(seed.rotate_left(32)));
        let settings = Settings::new(folders);
        let home = home_for(&settings);
        Self {
            campaign,
            number,
            seed,
            plan: Random::new(seed),
            random: Random::new(!seed),
            sessions,
            running,
            settings,
            clients: Some(Clients::start(programs.client_of(&home), seed)),
            programs,
            log: Log::new(&home),
            home,
            answers: Answers::default(),
            folder,
            messages: BTreeSet::new(),
            left_behind: BTreeSet::new(),
            is_copy_usable: false,
            may_meet_old_worker: false,
            looking: None,
            tally: Tally::default(),
        }
    }

    fn play(mut self, latest: &mut Latest, tally: &mut Tally) {
        self.answers.costs.insert(self.settings.cost_of_a_call());
        while !self.cut_first_import_short(&mut latest.first_import) {
            self.start_over();
        }
        self.plan_step(1);
        self.follow(false);
        self.plan_step(2);
        while !self.reindex(&mut latest.reindex) {}
        self.plan_step(3);
        self.start_after_reindex();
        let saves_unfinished_file = self.number.is_multiple_of(DATABASES_FOR_AN_UNFINISHED_FILE);
        self.take_up_configuration(&mut latest.taking_up, saves_unfinished_file);
        self.follow(true);
        self.assert_nothing_lost_or_repeated();
        self.tally.clients = mem::take(&mut self.answers.tally);
        self.tally.running = mem::take(&mut self.running.tally);
        tally.add(mem::take(&mut self.tally));
    }

    /// So that it makes no difference how often the step before had to be tried.
    fn plan_step(&mut self, step: u64) {
        self.plan = Random::new(self.seed.wrapping_add(step << 32));
    }

    /// With a new and empty database.
    fn start_over(&mut self) {
        self.finish_clients();
        self.home = home_for(&self.settings);
        self.clients = Some(Clients::start(self.programs.client_of(&self.home), self.seed));
        self.log = Log::new(&self.home);
        self.answers.start_over();
        self.messages.clear();
        self.is_copy_usable = false;
    }

    /// They stop the service that runs.
    fn finish_clients(&mut self) {
        let began = now();
        let last_words = self.clients.take().map(Clients::finish);
        let state = state_of(&self.home);
        // One that was still starting when they gave it up can't have been stopped by them.
        wait_closely("no lustrumd runs any more", || {
            let is_gone = self.programs.service().is_none();
            if !is_gone {
                let _ = stop_service(&state);
            }
            is_gone
        });
        self.answers.ends.push((began, now()));
        self.answers.hear(last_words.into_iter().flatten());
        self.hear_of_running();
    }

    fn hear_clients(&mut self) {
        if let Some(clients) = &self.clients {
            self.answers.hear(clients.said_so_far());
        }
        self.hear_of_running();
    }

    fn hear_of_running(&mut self) {
        let told = mem::take(&mut self.answers.told_of_running);
        self.running.hear(told, &self.answers.ends);
    }

    fn change_running(&mut self, lustrumd_gone_since: Option<Timestamp>) {
        let followed: Vec<_> = self.settings.followed().collect();
        self.running.change(&mut self.sessions, &followed, lustrumd_gone_since);
    }

    /// Nothing changes until the client that follows the running sessions has them right, and the others get answers. The
    /// configuration must be in use since the start.
    fn check_running(&mut self) {
        let client = self.connect();
        let (began, started) = (now(), Instant::now());
        loop {
            self.hear_clients();
            let last_end = self.answers.ends.last().map_or(0, |(_, ended)| *ended);
            let settings = &self.settings;
            let answered = self.answers.have_come_since(began);
            let compared = answered.and_then(|()| {
                let source_of = |folder| settings.source_of(folder);
                self.running.compare(&client, last_end, source_of)
            });
            let Err(difference) = compared else { break };
            assert!(started.elapsed() < PATIENCE, "{difference}");
            thread::sleep(QUIET);
        }
        self.running.note_wait(started.elapsed());
    }

    fn check_running_while_they_change(&mut self, time: Duration) {
        self.check_running();
        self.change_running(None);
        self.running.go_on(&mut self.sessions);
        self.change_for(time);
        self.check_running();
    }

    fn cut_first_import_short(&mut self, latest: &mut Duration) -> bool {
        let files: usize = self
            .settings
            .followed()
            .map(|folder| self.sessions[folder].files())
            .sum();
        let life = latest.mul_f64(self.plan.fraction());
        let _ = self.programs.wait_for_service();
        self.change_for(life);
        self.kill_and_check();
        let stored = self.finish_check();
        let is_cut_short = stored > 0 && stored < files;
        if is_cut_short {
            self.count_kill(Doing::FirstImport);
        } else {
            *latest = latest.mul_f64(if stored == 0 { 1.3 } else { 0.7 });
            self.miss(Doing::FirstImport);
        }
        is_cut_short
    }

    /// The last time, an unfinished file is left for the next start to find, until it is finished.
    fn follow(&mut self, is_last_time: bool) {
        self.connect();
        let life = LONGEST_LIFE.mul_f64(self.plan.fraction());
        let before_edit = life.mul_f64(self.plan.fraction());
        if is_last_time {
            self.check_running_while_they_change(before_edit);
        } else {
            self.change_for(before_edit);
        }
        self.edit_sources();
        self.change_for(life - before_edit);
        if is_last_time {
            self.stop();
        } else {
            self.kill_without_a_look();
        }
        let _ = self.programs.wait_for_service();
        let life = LATEST_AFTER_A_START.mul_f64(self.plan.fraction());
        self.change_for(life);
        if self.plan.below(2) == 0 {
            thread::sleep(QUIET);
        }
        if is_last_time {
            self.answers.unfinished_files.push((now(), i64::MAX));
            self.settings.save_unfinished(&self.home);
        }
        self.kill_and_check();
        self.count_kill(Doing::Following);
        if is_last_time {
            self.finish_file_after_a_failed_start();
        }
    }

    /// The clients start the next one at once, while the old worker may still have the copy open.
    fn kill_without_a_look(&mut self) {
        let service = self.programs.wait_for_service();
        assert!(self.kill(&service), "lustrumd stopped by itself");
        self.tally.unchecked_kills += 1;
        self.may_meet_old_worker = true;
    }

    fn stop(&mut self) {
        let began = now();
        stop_service(&state_of(&self.home)).unwrap();
        self.answers.ends.push((began, now()));
        self.answers.tally.stops += 1;
    }

    fn finish_file_after_a_failed_start(&mut self) {
        let failed_before = self.answers.tally.failed_starts;
        wait_closely("a client is told that lustrumd can't start", || {
            self.hear_clients();
            self.answers.tally.failed_starts > failed_before
        });
        self.settings.save(&self.home);
        self.answers.unfinished_files.last_mut().unwrap().1 = now();
        self.tally.starts_with_an_unfinished_file += 1;
    }

    /// Returns whether it was killed while it read everything again.
    fn reindex(&mut self, latest: &mut Duration) -> bool {
        let client = self.connect();
        let status = || client.status().unwrap().wait().unwrap().value;
        if self.plan.below(2) == 0 {
            eventually("everything is stored before the reindex", || {
                status().sources.iter().all(|source| source.up_to_date_since.is_some())
            });
            self.check_running();
        }
        // More than have changed since the last time, so whoever reads as many reads everything again.
        let files = self.sessions.iter().map(Sessions::files).min().unwrap();
        let many_files = files as u64 / 2;
        let sources: Vec<_> = status().sources.into_iter().map(|source| source.name).collect();
        let only = self.plan.below(2 * sources.len() as u64) as usize;
        let source = sources.get(only).cloned();
        let asked = if source.is_some() { 1 } else { sources.len() };
        let ended_before = self.log.count(HAS_READ_AGAIN);
        client
            .reindex(ReindexRequest {
                source,
                dates: DateRange::default(),
                time_zone: "UTC".to_owned(),
            })
            .unwrap()
            .wait()
            .unwrap();
        let has_begun = loop {
            // It can take 2 seconds until it begins.
            self.change_for(MOST_TIME_BETWEEN_CHANGES);
            let mut sources = status().sources;
            sources.retain(|source| source.reindexing_since.is_some());
            if sources.is_empty() {
                break false;
            }
            if sources
                .iter()
                .any(|source| source.remaining.is_some_and(|remaining| remaining.files >= many_files))
            {
                break true;
            }
        };
        let life = latest.mul_f64(self.plan.fraction());
        self.change_for(life);
        let held = self.kill_and_hold();
        let is_cut_off = has_begun && self.log.count(HAS_READ_AGAIN) - ended_before < asked;
        self.check();
        drop(held);
        *latest = latest.mul_f64(if is_cut_off { 1.1 } else { 0.7 });
        if is_cut_off {
            self.count_kill(Doing::Reindexing);
        } else {
            self.miss(Doing::Reindexing);
        }
        is_cut_off
    }

    fn start_after_reindex(&mut self) {
        let _ = self.programs.wait_for_service();
        self.edit_sources();
        let life = LATEST_AFTER_A_START.mul_f64(self.plan.fraction());
        self.change_for(life);
        self.kill_and_check();
        self.count_kill(Doing::StartingAfterReindex);
    }

    fn take_up_configuration(&mut self, latest: &mut Duration, saves_unfinished_file: bool) {
        self.connect();
        self.check_running();
        if saves_unfinished_file {
            let began = now();
            self.settings.save_unfinished(&self.home);
            self.change_until_logged(STAYS_AS_BEFORE);
            self.answers.unfinished_files.push((began, now()));
            self.tally.unfinished_files_noticed += 1;
        }
        // Looking for it takes longer than most changes.
        let service = self.programs.wait_for_service();
        self.edit_sources_and_price();
        let ended_before = self.log.count(HAS_TAKEN_UP);
        self.change_until_logged(TAKES_UP);
        thread::sleep(latest.mul_f64(self.plan.fraction()));
        let held = self.kill_known_and_hold(&service);
        let is_cut_short = self.log.count(HAS_TAKEN_UP) == ended_before;
        self.check();
        drop(held);
        *latest = latest.mul_f64(if is_cut_short { 1.1 } else { 0.7 });
        if is_cut_short {
            self.count_kill(Doing::TakingUpConfiguration);
        } else {
            self.tally.checked_kills += 1;
            self.miss(Doing::TakingUpConfiguration);
        }
    }

    fn count_kill(&mut self, doing: Doing) {
        self.tally.checked_kills += 1;
        count(&mut self.tally.kills, doing);
    }

    fn miss(&mut self, doing: Doing) {
        count(&mut self.tally.missed, doing);
        assert!(self.tally.missed[&doing] < 50, "no kill comes while {}", doing.name());
    }

    /// Waits until a client has started the service and it listens.
    fn connect(&self) -> Client {
        let state = state_of(&self.home);
        let mut client = None;
        wait_closely("the service listens", || {
            client = Client::connect(&state).ok();
            client.is_some()
        });
        client.unwrap()
    }

    fn change(&mut self) {
        let which = self.random.below(self.sessions.len() as u64) as usize;
        self.sessions[which].change();
    }

    fn change_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.change();
            let pause = MOST_TIME_BETWEEN_CHANGES.mul_f64(self.random.fraction());
            thread::sleep(pause.min(end.saturating_duration_since(Instant::now())));
        }
    }

    fn change_until_logged(&mut self, text: &str) {
        let before = self.log.count(text);
        let started = Instant::now();
        let mut next_change = started;
        while self.log.count(text) == before {
            assert!(started.elapsed() < PATIENCE, "never logged: {text}");
            if next_change <= Instant::now() {
                self.change();
                next_change = Instant::now() + 4 * MOST_TIME_BETWEEN_CHANGES;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn edit_sources(&mut self) {
        let edit = self.settings.make_next(&mut self.plan);
        self.settings.save(&self.home);
        count(&mut self.tally.edits, edit);
    }

    fn edit_sources_and_price(&mut self) {
        let edit = self.settings.change_price(&mut self.plan);
        self.answers.costs.insert(self.settings.cost_of_a_call());
        count(&mut self.tally.edits, edit);
        self.edit_sources();
    }

    /// Returns whether it was still running.
    fn kill(&mut self, service: &Process) -> bool {
        let began = now();
        let was_running = service.kill();
        assert!(service.has_gone_within(PATIENCE));
        self.answers.ends.push((began, now()));
        was_running
    }

    /// Then no other one can use the database until what this returns is dropped, and clients wait.
    fn kill_and_hold(&mut self) -> (File, Upgrade) {
        let service = self.programs.wait_for_service();
        self.kill_known_and_hold(&service)
    }

    fn kill_known_and_hold(&mut self, service: &Process) -> (File, Upgrade) {
        assert!(self.kill(service), "lustrumd stopped by itself");
        let upgrade = self.programs.upgrade();
        let lock = File::create(state_of(&self.home).join("lustrumd.lock")).unwrap();
        let started = Instant::now();
        while lock.try_lock().is_err() {
            assert!(started.elapsed() < PATIENCE, "nobody lets go of the lock");
            // A client was quicker than the marker.
            if let Some(service) = self.programs.service()
                && self.kill(&service)
            {
                self.tally.unchecked_kills += 1;
                self.may_meet_old_worker = true;
            }
        }
        let gone_since = self.answers.ends.last().map(|(began, _)| *began);
        self.change_running(gone_since);
        (lock, upgrade)
    }

    fn kill_and_check(&mut self) {
        let held = self.kill_and_hold();
        self.check();
        // Clients can go on while the duplicate is looked at.
        drop(held);
    }

    /// Looks at a duplicate of what the last `lustrumd` left, but only judges it before the next one is looked at.
    fn check(&mut self) {
        self.finish_check();
        let duplicate = duplicate(&self.home);
        // Except on Windows, a copy that the old worker still has open can't be told from a damaged one.
        let may_look_damaged = mem::take(&mut self.may_meet_old_worker) && !cfg!(windows);
        let may_be_rebuilt = !self.is_copy_usable || may_look_damaged;
        self.log.assert_rebuilds(may_be_rebuilt);
        let left = Left {
            may_be_rebuilt,
            duplicate,
            at: now(),
            deleted: self
                .sessions
                .iter()
                .flat_map(|sessions| sessions.deleted.iter().cloned())
                .collect(),
        };
        self.looking = Some(thread::spawn(|| left.look()));
    }

    /// Returns how many files are stored that are still looked for.
    fn finish_check(&mut self) -> usize {
        let Some(looking) = self.looking.take() else {
            return 0;
        };
        let found = looking.join().unwrap();
        self.log
            .assert_without_errors(!self.answers.unfinished_files.is_empty());
        self.hear_clients();
        let Some(found) = found else {
            assert!(self.messages.is_empty());
            return 0;
        };
        let lost: Vec<_> = self.messages.difference(&found.messages).take(3).collect();
        assert!(lost.is_empty(), "stored before, but gone now: {lost:?}");
        self.messages = found.messages;
        if let Err(lost) = found.facts.have_all_of(&self.left_behind) {
            panic!("of sessions that no longer exist, {lost}");
        }
        self.left_behind = found.left_behind;
        assert!(
            found.may_be_rebuilt || !found.state.needed_rebuild,
            "a usable copy must be built again"
        );
        self.is_copy_usable = !found.state.needed_rebuild;
        self.answers.add_state(found.state);
        self.answers.check();
        found.files
    }

    fn assert_nothing_lost_or_repeated(&mut self) {
        for sessions in &mut self.sessions {
            sessions.settle();
        }
        let once = home_for(&self.settings);
        let mut importing = Collecting::start(&once);
        let files = self
            .settings
            .followed()
            .map(|folder| self.sessions[folder].files())
            .sum();
        // Each file is stored whole, so everything is there once every file is.
        eventually("the files are imported once", || {
            count_items(&once.data()) == Some(files)
        });
        importing.kill();
        let expected = Facts::in_database(&once.data().database());
        self.tally.skipped_records += expected.count_in("skipped");

        let followed: BTreeSet<_> = self.settings.followed().collect();
        let has_gone = |mark: &str| {
            let mut sessions = self.sessions.iter().enumerate();
            sessions.any(|(folder, sessions)| {
                sessions.vanished.contains(mark) || sessions.has_given(mark) && !followed.contains(&folder)
            })
        };
        self.connect();
        let started = Instant::now();
        while let Err(difference) = Facts::in_database(&self.home.data().database()).compare(&expected, has_gone) {
            assert!(started.elapsed() < PATIENCE, "{difference}");
            thread::sleep(Duration::from_millis(50));
        }
        self.assert_configuration_in_use();
        self.check_running();
        thread::sleep(QUIET);
        self.finish_clients();
        self.check();
        self.finish_check();
        self.tally.changes += self.sessions.iter().map(|sessions| sessions.changes).sum::<u32>();
        let vanished = self.sessions.iter().map(|sessions| sessions.vanished.len());
        self.tally.vanished += vanished.sum::<usize>();
        self.tally.left_behind += self.left_behind.len();
    }

    fn assert_configuration_in_use(&self) {
        let status = self.connect().status().unwrap().wait().unwrap().value;
        let sources: Vec<_> = status.sources.iter().map(|source| source.name.as_str()).collect();
        assert_eq!(sources, self.settings.names());
        assert_eq!(
            (status.configuration.problem, status.configuration.waiting),
            (None, None)
        );
    }
}

impl Drop for Collection<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            let Campaign { rounds, seed, .. } = self.campaign;
            self.folder.disable_cleanup(true);
            eprintln!(
                "Failed while collecting with seed {seed}, after {} kills in database {} and {:?} of all kinds. To repeat \
                 the same plan: just kills {rounds} {seed}\nThe sessions are in {}, and what it left is in {}",
                self.tally.checked_kills,
                self.number + 1,
                self.tally.kills,
                self.folder.path().display(),
                self.home.keep().display()
            );
            let said = self.clients.iter().flat_map(Clients::said_so_far);
            let connections: Vec<_> = said
                .filter(|said| matches!(said, Said::Connected(_) | Said::Failed { .. } | Said::Stopped))
                .collect();
            let latest = connections.len().saturating_sub(LAST_WORDS);
            eprintln!(
                "The last that its clients said about their connections: {:#?}",
                &connections[latest..]
            );
        }
    }
}

/// Everything in the data folder at a moment when no `lustrumd` was running.
struct Left {
    may_be_rebuilt: bool,
    duplicate: Home,
    at: Timestamp,
    /// The sessions that had been deleted by then, as in [`Sessions::deleted`].
    deleted: Vec<Vec<String>>,
}

struct Found {
    may_be_rebuilt: bool,
    files: usize,
    messages: BTreeSet<String>,
    facts: Facts,
    left_behind: BTreeSet<String>,
    state: State,
}

impl Left {
    /// `None` if `lustrumd` was killed before it had made a database.
    fn look(self) -> Option<Found> {
        let Self {
            may_be_rebuilt,
            duplicate,
            at,
            deleted,
        } = self;
        let database = duplicate.data().database();
        if !database.exists() {
            return None;
        }
        let files = count_items(&duplicate.data())?;
        assert_sound(&database);
        let facts = Facts::in_database(&database);
        Some(Found {
            may_be_rebuilt,
            files,
            messages: messages_in(&database),
            left_behind: facts.left_behind(deleted.iter()),
            facts,
            state: State::of(duplicate, at),
        })
    }
}

fn messages_in(database: &Path) -> BTreeSet<String> {
    let connection = Connection::open(database).unwrap();
    let mut statement = connection.prepare("SELECT external_id FROM message").unwrap();
    let messages = statement.query_map([], |row| row.get(0)).unwrap();
    messages.map(Result::unwrap).collect()
}

fn home_for(settings: &Settings) -> Home {
    let home = Home::new();
    // For the lock that is taken there after each kill.
    fs::create_dir(state_of(&home)).unwrap();
    settings.save(&home);
    home
}

fn state_of(home: &Home) -> PathBuf {
    home.path().join("state")
}

/// `None` if there is no database yet, or nothing in it.
fn count_items(folder: &DataFolder) -> Option<usize> {
    let connection = Connection::open_with_flags(folder.database(), OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let count: i64 = connection
        .query_row("SELECT count(*) FROM source_item WHERE NOT expired", [], |row| {
            row.get(0)
        })
        .ok()?;
    Some(count as usize)
}

/// What every process of a home has logged to its files.
struct Log {
    folder: PathBuf,
    /// How much of each file has been checked for errors.
    checked: BTreeMap<PathBuf, usize>,
    /// How many times the copy had been built again when that was last looked at.
    rebuilds: usize,
}

impl Log {
    fn new(home: &Home) -> Self {
        Self {
            folder: home.data().logs(),
            checked: BTreeMap::new(),
            rebuilds: 0,
        }
    }

    fn files(&self) -> Vec<(PathBuf, String)> {
        let Ok(files) = self.folder.read_dir() else {
            return Vec::new();
        };
        let mut files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
        // So that the file of a new day comes after those before it.
        files.sort();
        files
            .into_iter()
            .map(|path| (path.clone(), fs::read_to_string(path).unwrap()))
            .collect()
    }

    fn count(&self, text: &str) -> usize {
        self.files().iter().map(|(_, log)| log.matches(text).count()).sum()
    }

    fn assert_rebuilds(&mut self, may_be_rebuilt: bool) {
        let files = self.files();
        let reasons = files.iter().flat_map(|(_, log)| log.lines().filter_map(rebuild_reason));
        let reasons: Vec<_> = reasons.collect();
        for reason in &reasons[self.rebuilds..] {
            let is_expected = may_be_rebuilt && ["missing", "unfinished", "damaged"].contains(reason);
            assert!(is_expected, "a usable copy was built again: {reason}");
        }
        self.rebuilds = reasons.len();
    }

    fn assert_without_errors(&mut self, had_unfinished_file: bool) {
        for (path, log) in self.files() {
            let checked = self.checked.entry(path).or_default();
            let is_expected = |line: &str| had_unfinished_file && line.contains(NOT_UNDERSTOOD);
            let error = log[*checked..]
                .lines()
                .find(|line| line.contains("ERROR") && !is_expected(line));
            assert!(error.is_none(), "{error:?} in\n{log}");
            *checked = log.len();
        }
    }
}

/// The installed `lustrumd`, which says nothing but its log.
struct Collecting {
    process: Child,
    log: PathBuf,
}

impl Collecting {
    fn start(home: &Home) -> Self {
        let log = home.path().join("log.txt");
        let process = lustrumd()
            .env("LUSTRUM_HOME", home.path())
            .stdin(Stdio::null())
            .stderr(File::create(&log).unwrap())
            .spawn()
            .unwrap();
        Self { process, log }
    }

    fn kill(&mut self) {
        let status = self.process.try_wait().unwrap();
        self.process.kill().unwrap();
        self.process.wait().unwrap();
        let log = fs::read_to_string(&self.log).unwrap();
        assert!(status.is_none(), "lustrumd stopped by itself: {log}");
        assert!(!log.contains("ERROR"), "{log}");
    }
}

impl Drop for Collecting {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
