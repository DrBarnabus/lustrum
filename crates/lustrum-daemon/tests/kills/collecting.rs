use std::{
    collections::BTreeSet,
    fs::{self, File},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

use lustrum_daemon::DataFolder;
use rusqlite::{Connection, OpenFlags};
use tempfile::TempDir;

use crate::{
    campaign,
    checks::{assert_sound, duplicate},
    database::facts,
    lustrumd::PATIENCE,
    random::Random,
    sessions::Sessions,
    support::{Claude, Home, eventually, lustrumd},
};

/// Kills in each database, after the one during its first import.
const LATER_KILLS: u32 = 5;
const MOST_TIME_BETWEEN_CHANGES: Duration = Duration::from_millis(15);
const LONGEST_LIFE: Duration = Duration::from_millis(600);

const PRICES: &str = "[prices.models.claude-alder-9]\ninput = 5\noutput = 25\ncache_read = 0.5\ncache_write_5m = 6.25\n\
                      cache_write_1h = 10\nweb_search = 0.01\n";

/// Kills `lustrumd` over and over while it collects from sessions that change, and checks what it ends up with.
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
        let mut tally = Tally::default();
        // How long after its start a first import may be cut short. It adapts to this machine.
        let mut first_import = Duration::from_millis(200);
        let mut number = 0;
        while tally.kills < self.rounds {
            let seed = self.seed.wrapping_mul(1_000_003).wrapping_add(number);
            let mut collection = Collection::new(self, seed);
            while !collection.cut_first_import_short(&mut first_import, &mut tally) {
                assert!(tally.missed < 20 + self.rounds, "no kill comes during a first import");
            }
            for _ in 0..LATER_KILLS {
                collection.kill_while_following(&mut tally);
            }
            collection.assert_nothing_lost_or_repeated();
            tally.changes += collection.sessions.changes;
            tally.vanished += collection.sessions.vanished.len();
            number += 1;
        }
        println!(
            "{} kills while collecting in {:.0?}: {} during a first import and {} later. {} databases, {} changes to \
             sessions, {} files that vanished or were replaced. {} more kills missed the first import.",
            tally.kills,
            started.elapsed(),
            number,
            tally.kills - number as u32,
            number,
            tally.changes,
            tally.vanished,
            tally.missed
        );
    }
}

#[derive(Default)]
struct Tally {
    kills: u32,
    missed: u32,
    changes: u32,
    vanished: usize,
}

/// One database, and the sessions that it is collected from.
struct Collection {
    campaign: Campaign,
    random: Random,
    folder: TempDir,
    sessions: Sessions,
    home: Home,
    /// Every message that was ever found in the database after a kill.
    messages: BTreeSet<String>,
}

impl Collection {
    fn new(campaign: Campaign, seed: u64) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let claude = Claude::new(folder.path().join("claude"));
        Self {
            campaign,
            random: Random::new(seed),
            home: home_for(&claude),
            sessions: Sessions::new(claude, Random::new(!seed), campaign.sessions, 25),
            folder,
            messages: BTreeSet::new(),
        }
    }

    /// Returns whether it came in time. If it didn't, the next try is with a new database.
    fn cut_first_import_short(&mut self, latest: &mut Duration, tally: &mut Tally) -> bool {
        self.home = home_for(&self.sessions.claude);
        self.messages.clear();
        let files = self.sessions.files();
        let life = latest.mul_f64(self.random.fraction());
        self.kill_after(life);
        let stored = self.check();
        if stored == 0 || stored >= files {
            *latest = latest.mul_f64(if stored == 0 { 1.3 } else { 0.7 });
            tally.missed += 1;
            return false;
        }
        tally.kills += 1;
        true
    }

    fn kill_while_following(&mut self, tally: &mut Tally) {
        let life = LONGEST_LIFE.mul_f64(self.random.fraction());
        self.kill_after(life);
        self.check();
        tally.kills += 1;
    }

    /// Changes the sessions all the while.
    fn kill_after(&mut self, life: Duration) {
        let mut collecting = Collecting::start(&self.home);
        let end = Instant::now() + life;
        while Instant::now() < end {
            self.sessions.change();
            let pause = MOST_TIME_BETWEEN_CHANGES.mul_f64(self.random.fraction());
            thread::sleep(pause.min(end.saturating_duration_since(Instant::now())));
        }
        collecting.kill();
    }

    /// Looks at a duplicate, so that the next `lustrumd` finds everything as it was left. Returns how many files have
    /// been stored.
    fn check(&mut self) -> usize {
        let duplicate = duplicate(&self.home);
        let database = duplicate.data().database();
        // It may have been killed before it had made one.
        if !database.exists() || count_items(&duplicate.data()).is_none() {
            assert!(self.messages.is_empty());
            return 0;
        }
        assert_sound(&database);
        let connection = Connection::open(&database).unwrap();
        let mut statement = connection.prepare("SELECT external_id FROM message").unwrap();
        let messages: BTreeSet<String> = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let lost: Vec<_> = self.messages.difference(&messages).take(3).collect();
        assert!(lost.is_empty(), "stored before, but gone now: {lost:?}");
        self.messages = messages;
        count_items(&duplicate.data()).unwrap()
    }

    fn assert_nothing_lost_or_repeated(&mut self) {
        self.sessions.settle();
        let once = home_for(&self.sessions.claude);
        let mut importing = Collecting::start(&once);
        let mut collecting = Collecting::start(&self.home);
        // Each file is stored whole, so everything is there once every file is.
        eventually("the files are imported once", || {
            count_items(&once.data()) == Some(self.sessions.files())
        });
        importing.kill();
        let expected: BTreeSet<_> = facts_in(&once).into_iter().collect();
        assert!(expected.iter().any(|fact| fact.starts_with("skipped ")));

        let started = Instant::now();
        loop {
            let found: BTreeSet<_> = facts_in(&self.home).into_iter().collect();
            let missing: Vec<_> = expected.difference(&found).collect();
            let is_explained = |fact: &str| self.sessions.vanished.iter().any(|vanished| fact.contains(vanished));
            let unexpected: Vec<_> = found.difference(&expected).filter(|fact| !is_explained(fact)).collect();
            if missing.is_empty() && unexpected.is_empty() {
                break;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "{} facts are missing, such as {:?}. {} are unexpected, such as {:?}.",
                missing.len(),
                missing.iter().take(3).collect::<Vec<_>>(),
                unexpected.len(),
                unexpected.iter().take(3).collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(50));
        }
        collecting.kill();
        self.check();
    }
}

impl Drop for Collection {
    fn drop(&mut self) {
        if thread::panicking() {
            let Campaign { rounds, seed, .. } = self.campaign;
            self.folder.disable_cleanup(true);
            eprintln!(
                "Failed while collecting with seed {seed}. To repeat the same plan: just kills {rounds} {seed}\n\
                 The sessions are in {}, and what it left is in {}",
                self.folder.path().display(),
                self.home.keep().display()
            );
        }
    }
}

fn home_for(claude: &Claude) -> Home {
    let home = Home::new();
    home.configure(&(claude.as_source("home") + PRICES));
    home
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

/// Without the number of each reading, which counts how often a file was replaced while something was looking.
fn facts_in(home: &Home) -> Vec<String> {
    const READING: &str = "reading: Integer(";

    let facts = facts(&home.data().database());
    let without_reading = |fact: String| match fact.split_once(READING) {
        Some((before, after)) => format!("{before}{}", after.split_once(')').unwrap().1),
        None => fact,
    };
    facts.into_iter().map(without_reading).collect()
}

/// The installed `lustrumd`, which says nothing but its log.
struct Collecting {
    process: Child,
    log: std::path::PathBuf,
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
