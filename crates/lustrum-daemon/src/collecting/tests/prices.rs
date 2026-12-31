use std::collections::BTreeMap;

use lustrum_model::{FirstOf, LiveSession, Measure, PriceCheck, PriceCheckProblem, PricesStatus, TokenRates};

use super::*;
use crate::{prices::Downloaded, schedule::LONGEST_WAIT};

const DAY: i64 = 24 * 60 * 60 * 1_000;
/// Has no bundled price.
const ALDER: &str = "claude-alder-9";

fn flat_price(model: &str, starts_at: i64, dollars: u64) -> Price {
    let rate = dollars * 1_000_000_000;
    Price {
        model: model.to_owned(),
        starts_at,
        rates: TokenRates {
            input: rate,
            output: rate,
            cache_read: Some(rate),
            cache_write_5m: Some(rate),
            cache_write_1h: Some(rate),
        },
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

/// Stands in for the host of LiteLLM's list. Whoever downloads it waits for the next answer.
struct Host {
    answers: Sender<Downloaded>,
    waiting: Arc<Mutex<Receiver<Downloaded>>>,
    downloads: Arc<AtomicU64>,
}

impl Host {
    fn new() -> Self {
        let (answers, waiting) = mpsc::channel();
        Self {
            answers,
            waiting: Arc::new(Mutex::new(waiting)),
            downloads: Arc::default(),
        }
    }

    fn price_list(&self) -> PriceList {
        let (waiting, downloads) = (Arc::clone(&self.waiting), Arc::clone(&self.downloads));
        PriceList::made_up(move || {
            downloads.fetch_add(1, SeqCst);
            let answer = waiting.lock().unwrap().recv();
            answer.unwrap_or(Err(DownloadError::Unreachable))
        })
    }

    fn answer(&self, answer: Downloaded) {
        self.answers.send(answer).unwrap();
    }

    fn downloads(&self) -> u64 {
        self.downloads.load(SeqCst)
    }
}

/// At so many dollars per million input tokens, with the other rates as usual.
fn usual_rates(dollars: u64) -> TokenRates {
    let input = dollars * 1_000_000_000;
    TokenRates {
        input,
        output: input * 5,
        cache_read: Some(input / 10),
        cache_write_5m: Some(input / 4 * 5),
        cache_write_1h: Some(input * 2),
    }
}

/// As LiteLLM writes it.
fn entry(model: &str, rates: &TokenRates) -> String {
    let costs = [
        ("input_cost_per_token", Some(rates.input)),
        ("output_cost_per_token", Some(rates.output)),
        ("cache_read_input_token_cost", rates.cache_read),
        ("cache_creation_input_token_cost", rates.cache_write_5m),
        ("cache_creation_input_token_cost_above_1hr", rates.cache_write_1h),
    ];
    let costs = costs
        .into_iter()
        .filter_map(|(name, rate)| Some((name, rate? as f64 / 1e15)));
    let costs: String = costs
        .map(|(name, dollars)| format!(r#","{name}":{dollars:e}"#))
        .collect();
    format!(r#""{model}":{{"litellm_provider":"anthropic","max_input_tokens":200000,"mode":"chat"{costs}}}"#)
}

/// These entries, and the bundled models without long context rates at the price that they were compared with.
fn list(others: &[String]) -> Vec<u8> {
    let bundled = PriceFile::bundled().unwrap();
    let mut compared: BTreeMap<_, _> = bundled.prices.iter().map(|price| (&price.model, price)).collect();
    let unlike = bundled.unlike_litellm.iter();
    compared.extend(unlike.map(|(model, unlike)| (model, &unlike.price)));
    compared.retain(|_, price| price.long_context.is_none());
    let entries = compared.iter().map(|(model, price)| entry(model, &price.rates));
    let entries: Vec<_> = entries.chain(others.iter().cloned()).collect();
    format!("{{{}}}", entries.join(",")).into_bytes()
}

fn store_in(folder: &TempDir) -> Store {
    Store::open(folder.path().join("data").join("lustrum.db")).unwrap()
}

#[test]
fn a_start_drops_the_downloaded_prices_that_the_bundled_ones_have_judged() {
    let bundled = PriceFile::bundled().unwrap();
    let price = bundled.prices.last().unwrap();
    let day_after = Timestamp::from_millisecond(bundled.compared_at + DAY).unwrap();
    let of_bundled_model = reply(1, "msg_bundled")
        .replace(ALDER, &price.model)
        .replace("2026-03-02", &day_after.strftime("%Y-%m-%d").to_string());
    let service = Service::start(new_folder("source = []"));
    service.write("home", MAIN, &(of_bundled_model + &reply(2, "msg_other")));
    service.configure(&service.entry("home", "home"));
    service.wait_for(MESSAGES, &"msg_bundled msg_other".to_owned());
    let costs: String = service.find(COSTS);
    let (cost, other_cost) = costs.split_once(' ').unwrap();
    assert_eq!(other_cost, "none");
    let folder = service.stop();

    let judged = flat_price(&price.model, bundled.compared_at, 1);
    let kept = flat_price(ALDER, bundled.compared_at - DAY, 1);
    let mut store = store_in(&folder);
    store
        .replace_prices(PriceOrigin::Downloaded, &[judged, kept.clone()])
        .unwrap();
    drop(store);
    let service = Service::start(folder);

    // At a dollar for a million tokens.
    service.wait_for(COSTS, &format!("{cost} 6930000"));
    let folder = service.stop();
    assert_eq!(store_in(&folder).prices(PriceOrigin::Downloaded).unwrap(), [kept]);
}

/// One call of a model without a bundled price.
fn unpriced(host: &Host) -> Service {
    let folder = new_folder("source = []");
    let service = Service::start_with(folder, host.price_list());
    let lines = reply(1, "msg_1") + &cost_state().replace("1.5000000004", "0.01") + "\n";
    service.write("home", MAIN, &lines);
    service.configure(&service.entry("home", "home"));
    service.wait_for(COSTS, &"none".to_owned());
    service
}

impl Service {
    #[track_caller]
    fn wait_until_checked(&self) -> PricesStatus {
        let status = self.wait_until("nobody looks for newer prices any more", |status| {
            status.prices.checking_since.is_none()
        });
        status.prices
    }
}

#[test]
fn nothing_is_downloaded_until_a_client_asks_for_it() {
    let host = Host::new();
    let service = unpriced(&host);
    service.wait_until("defects are looked for", |status| status.defects.is_some());
    service.configure(&(service.entry("home", "home") + &override_with(5)));
    service.wait_for(COSTS, &"20847500".to_owned());
    let service = Service::start_with(service.stop(), host.price_list());
    service.wait_until("it is imported", |status| status.sources.iter().all(is_complete));

    assert_eq!(host.downloads(), 0);
    let prices = service.status.describe().prices;
    assert_eq!(
        (prices.checking_since, prices.checked_at, prices.problem),
        (None, None, None)
    );

    service.client().update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[])));
    let prices = service.wait_until_checked();
    assert!(prices.checked_at.is_some());
    assert_eq!((host.downloads(), prices.changed_at, prices.problem), (1, None, None));
    service.stop();
}

#[test]
fn a_newer_price_changes_stored_costs_and_the_defects_in_them() {
    let host = Host::new();
    let service = unpriced(&host);
    let status = service.wait_until("defects are looked for", |status| status.defects.is_some());
    assert_eq!(status.defects.unwrap().total, 0);
    let client = service.client();
    let changes = client.subscribe_to_changes().unwrap();
    changes.next().unwrap();

    client.update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));

    service.wait_for(COSTS, &"20847500".to_owned());
    changes.next().unwrap();
    let prices = service.wait_until_checked();
    assert!(prices.checked_at.is_some());
    assert_eq!((prices.changed_at, &prices.problem), (prices.checked_at, &None));
    let status = service.wait_until("the defect is found", |status| {
        status.defects.as_ref().is_some_and(|defects| defects.total == 1)
    });
    assert_eq!(status.defects.unwrap().first[0].measure, Measure::CostNanodollars);
    let folder = service.stop();

    let service = Service::start_with(folder, host.price_list());
    assert_eq!(service.status.describe().prices, prices);
    let folder = service.stop();
    let [price] = &store_in(&folder).prices(PriceOrigin::Downloaded).unwrap()[..] else {
        panic!("only one model has a new price");
    };
    assert_eq!((price.model.as_str(), price.rates), (ALDER, usual_rates(5)));
    assert_eq!(host.downloads(), 1);
}

#[test]
fn a_newer_price_changes_what_a_running_session_costs() {
    let host = Host::new();
    let service = unpriced(&host);
    // This very process, which is sure to be running.
    let open = OpenSession {
        process: std::process::id(),
        session: SESSION,
        status: "busy",
        started_at: Timestamp::now().as_millisecond(),
        domain: "",
    };
    service.write("home", &open.path(), &open.json());
    let client = service.client();
    let live = client.subscribe_to_live().unwrap();
    let wait_for_cost = |expected: Option<u64>| {
        let is_expected = |session: &LiveSession| {
            let cost = session.cost.as_ref();
            cost.is_some_and(|cost| cost.nanodollars == expected)
        };
        while !live
            .next()
            .unwrap()
            .sessions
            .iter()
            .any(|session| is_expected(&session.summary))
        {}
    };
    wait_for_cost(None);

    client.update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));

    wait_for_cost(Some(20_847_500));
    service.stop();
}

#[test]
fn a_model_that_was_skipped_is_named_until_the_next_download() {
    let host = Host::new();
    let service = unpriced(&host);
    let client = service.client();
    let model = "claude-3-haiku-20240307";
    let skipped = |models: &[&str]| FirstOf::new(models.iter().map(|&model| model.to_owned()));

    client.update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[
        entry(model, &usual_rates(1_000)),
        entry(ALDER, &usual_rates(5)),
    ])));
    let prices = service.wait_until_checked();
    let log = service.log.text();
    assert!(
        log.contains(&format!("can't be right total=1 models=\"{model}\"")),
        "{log}"
    );
    assert_eq!(
        (prices.skipped_models.clone(), prices.problem.clone()),
        (skipped(&[model]), None)
    );
    service.wait_for(COSTS, &"20847500".to_owned());

    let service = Service::start_with(service.stop(), host.price_list());
    assert_eq!(service.status.describe().prices, prices);
    service.client().update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[])));
    assert_eq!(service.wait_until_checked().skipped_models, skipped(&[]));
    // LiteLLM doesn't list it any more.
    assert_eq!(service.find::<String>(COSTS), "20847500");
    service.stop();
}

#[test]
fn a_download_that_fails_or_makes_no_sense_changes_nothing() {
    use PriceCheckProblem::*;

    let host = Host::new();
    let mut service = unpriced(&host);
    service.client().update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));
    let before = service.wait_until_checked();
    let last_change = "SELECT value FROM meta WHERE key = 'change_number'";
    let stored: i64 = service.find(last_change);
    let too_few = format!("{{{}}}", entry(ALDER, &usual_rates(6))).into_bytes();

    for (answer, kind) in [
        (Err(DownloadError::Unreachable), Unreachable),
        (Err(DownloadError::NotSecure), NotSecure),
        (Err(DownloadError::Refused(503)), Refused),
        (Err(DownloadError::TimedOut), TimedOut),
        (Err(DownloadError::TooLarge), NotAList),
        (Err(DownloadError::InvalidAnswer), NotAList),
        (Ok(b"<html>secret</html>".to_vec()), NotAList),
        (Ok(too_few), TooFewModels),
    ] {
        service.client().update_prices().unwrap().wait().unwrap();
        host.answer(answer);
        let prices = service.wait_until_checked();
        let problem = prices.problem.clone().unwrap();
        assert_eq!(problem.kind, kind);
        assert!(problem.at >= before.checked_at.unwrap());
        assert!(!problem.message.contains("secret"), "{}", problem.message);
        assert_eq!(
            (prices.checked_at, prices.changed_at),
            (before.checked_at, before.changed_at)
        );
        assert_eq!(service.find::<i64>(last_change), stored);
        service = Service::start_with(service.stop(), host.price_list());
        assert_eq!(service.status.describe().prices, prices);
    }

    service.client().update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[])));
    assert_eq!(service.wait_until_checked().problem, None);
    service.stop();
}

#[test]
fn newer_prices_that_cannot_be_stored_are_a_problem_like_any_other() {
    let host = Host::new();
    let service = unpriced(&host);
    service.client().update_prices().unwrap().wait().unwrap();
    service.wait_until("it is downloaded", |_| host.downloads() == 1);
    let other = service.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();

    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));

    let problem = service.wait_until_checked().problem.unwrap();
    assert_eq!(problem.kind, PriceCheckProblem::NotStored);
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    assert_eq!(service.find::<String>(COSTS), "none");
    service.client().update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));
    service.wait_for(COSTS, &"20847500".to_owned());
    service.stop();
}

#[test]
fn a_second_request_joins_the_download_that_has_begun() {
    let host = Host::new();
    let service = unpriced(&host);
    let clients = [(); 3].map(|()| service.client());

    thread::scope(|scope| {
        for client in &clients {
            scope.spawn(|| client.update_prices().unwrap().wait().unwrap());
        }
    });
    let since = service.status.describe().prices.checking_since;
    assert!(since.is_some());
    clients[0].update_prices().unwrap().wait().unwrap();
    assert_eq!(service.status.describe().prices.checking_since, since);
    // Everything else goes on meanwhile.
    service.append("home", MAIN, &reply(2, "msg_2"));
    service.wait_for(MESSAGES, &"msg_1 msg_2".to_owned());
    host.answer(Ok(list(&[])));
    host.answer(Ok(list(&[])));

    service.wait_until_checked();
    assert_eq!(host.downloads(), 1);
    clients[1].update_prices().unwrap().wait().unwrap();
    service.wait_until_checked();
    assert_eq!(host.downloads(), 2);
    service.stop();
}

#[test]
fn a_stop_does_not_wait_for_a_download() {
    let host = Host::new();
    let service = unpriced(&host);
    service.client().update_prices().unwrap().wait().unwrap();
    service.wait_until("it has begun", |_| host.downloads() == 1);

    let folder = service.stop();

    let service = Service::start_with(folder, host.price_list());
    let prices = service.wait_until_checked();
    assert_eq!(prices.checked_at, None);
    assert_eq!(prices.problem.unwrap().kind, PriceCheckProblem::Interrupted);
    service.client().update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[])));
    host.answer(Ok(list(&[])));
    assert_eq!(service.wait_until_checked().problem, None);
    service.stop();
}

#[test]
fn an_override_that_changes_during_a_download_comes_first() {
    let host = Host::new();
    let service = unpriced(&host);
    service.client().update_prices().unwrap().wait().unwrap();
    service.wait_until("it has begun", |_| host.downloads() == 1);
    let entry_of_home = service.entry("home", "home");

    service.configure(&(entry_of_home.clone() + &override_with(6)));
    service.wait_for(COSTS, &"20859500".to_owned());
    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));
    assert!(service.wait_until_checked().changed_at.is_some());

    assert_eq!(service.find::<String>(COSTS), "20859500");
    service.configure(&entry_of_home);
    service.wait_for(COSTS, &"20847500".to_owned());
    service.stop();
}

#[test]
fn nothing_is_downloaded_if_that_cannot_be_noted_first() {
    let host = Host::new();
    let service = unpriced(&host);
    let other = service.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();

    service.client().update_prices().unwrap().wait().unwrap();

    let problem = service.wait_until_checked().problem.unwrap();
    assert_eq!(problem.kind, PriceCheckProblem::NotStored);
    assert_eq!(host.downloads(), 0);
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    service.stop();
}

#[test]
fn newer_prices_are_in_use_even_if_the_database_fails_right_afterwards() {
    let host = Host::new();
    let service = unpriced(&host);
    service.wait_until("defects are looked for", |status| status.defects.is_some());
    let number: i64 = service.find("SELECT value FROM meta WHERE key = 'change_number'");
    let other = service.database();
    // Whatever is committed next is the last that can be read.
    other
        .execute_batch(
            "CREATE TRIGGER fail AFTER UPDATE ON meta WHEN typeof(new.value) = 'integer'
             BEGIN UPDATE meta SET value = 'broken' WHERE key = new.key; END",
        )
        .unwrap();

    service.client().update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));

    let prices = service.wait_until_checked();
    assert_eq!((prices.changed_at, prices.problem), (prices.checked_at, None));
    service.wait_until("that failure is logged", |_| {
        let log = service.log.text();
        log.contains("the time of the latest change could not be read")
    });
    other
        .execute_batch(&format!(
            "DROP TRIGGER fail; UPDATE meta SET value = {} WHERE key = 'change_number'",
            number + 1_000
        ))
        .unwrap();
    drop(other);
    service.wait_until("the defect is found", |status| {
        status.defects.as_ref().is_some_and(|defects| defects.total == 1)
    });
    service.stop();
}

#[test]
fn a_failure_that_cannot_be_noted_stops_nothing() {
    let host = Host::new();
    let service = unpriced(&host);
    service.client().update_prices().unwrap().wait().unwrap();
    service.wait_until("it has begun", |_| host.downloads() == 1);
    let other = service.database();
    other
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON price_check
             BEGIN SELECT RAISE(ABORT, 'broken'); END",
        )
        .unwrap();

    host.answer(Err(DownloadError::TimedOut));

    let problem = service.wait_until_checked().problem.unwrap();
    assert_eq!(problem.kind, PriceCheckProblem::TimedOut);
    service.append("home", MAIN, &reply(2, "msg_2"));
    service.wait_for(MESSAGES, &"msg_1 msg_2".to_owned());
    assert_eq!(service.log.count("newer prices went could not be stored"), 1);
    drop(other);
    service.stop();
}

/// Has the table begin where an index does, so that only what needs this table finds the damage.
fn damage(database: &Connection, table: &str) {
    let version: i64 = database
        .query_row("PRAGMA schema_version", [], |row| row.get(0))
        .unwrap();
    database
        .execute_batch(&format!(
            "PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET rootpage = (
                 SELECT rootpage FROM sqlite_schema WHERE name = 'session_by_change'
             ) WHERE name = '{table}';
             PRAGMA schema_version = {};",
            version + 1
        ))
        .unwrap();
}

fn is_damaged(database: &Connection, table: &str) -> bool {
    let read = database.query_row(&format!("SELECT max(id) FROM {table}"), [], |row| {
        row.get::<_, Option<i64>>(0)
    });
    read.is_err()
}

#[test]
fn damage_that_only_shows_when_newer_prices_are_stored_stops_it() {
    let newer = Ok(list(&[entry(ALDER, &usual_rates(5))]));
    for (table, answer) in [("price", newer), ("price_check", Err(DownloadError::TimedOut))] {
        let host = Host::new();
        let mut service = unpriced(&host);
        service.client().update_prices().unwrap().wait().unwrap();
        service.wait_until("it has begun", |_| host.downloads() == 1);
        damage(&service.database(), table);
        let tables = ["price", "price_check"];
        assert_eq!(
            tables.map(|other| is_damaged(&service.database(), other)),
            tables.map(|other| other == table)
        );

        host.answer(answer);

        let collecting = service.collecting.take().unwrap();
        service.wait_until("it has stopped", |_| collecting.is_finished());
        let error = collecting.join().unwrap().unwrap_err();
        assert!(matches!(error, CollectError::Damaged(_)), "{table}: {error}");
    }
}

const AUTO_UPDATE: &str = "[prices]\nauto_update = true\n";
const HOUR: i64 = 60 * 60 * 1_000;

fn now() -> i64 {
    Timestamp::now().as_millisecond()
}

/// As if this was how newer prices were last looked for, and nothing was new.
fn note_check(folder: &TempDir, outcome: Result<(), PriceCheckProblem>, at: i64) {
    let mut store = store_in(folder);
    match outcome {
        Ok(()) => assert!(!store.update_downloaded_prices(&[], &[], at).unwrap()),
        Err(problem) => store
            .note_failed_price_check(PriceCheckFailure { at, problem })
            .unwrap(),
    }
}

#[test]
fn newer_prices_are_looked_for_as_soon_as_that_is_turned_on() {
    let host = Host::new();
    let service = unpriced(&host);
    let entry_of_home = service.entry("home", "home");
    assert!(!service.status.describe().prices.auto_update);

    service.configure(&format!("{entry_of_home}{AUTO_UPDATE}"));
    service.wait_until("it is turned on", |status| status.prices.auto_update);
    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));
    service.wait_for(COSTS, &"20847500".to_owned());
    service.wait_until_checked();

    // Neither turning it off nor turning it on again makes the next one due.
    for (config, auto_update) in [("", false), (AUTO_UPDATE, true), ("", false)] {
        service.configure(&format!("{entry_of_home}{config}"));
        service.wait_until("the setting is taken up", |status| {
            status.prices.auto_update == auto_update && status.configuration.waiting.is_none()
        });
    }
    assert_eq!(host.downloads(), 1);
    // What was downloaded stays in use.
    assert_eq!(service.find::<String>(COSTS), "20847500");
    service.stop();
}

#[test]
fn a_restart_does_not_make_the_next_look_for_newer_prices_due() {
    let host = Host::new();
    let service = unpriced(&host);
    let on = service.entry("home", "home") + AUTO_UPDATE;
    let off = service.entry("home", "home");
    let mut folder = service.stop();
    let earlier = [
        (Ok(()), 23 * HOUR, false),
        (Ok(()), 25 * HOUR, true),
        (Err(PriceCheckProblem::TimedOut), HOUR / 2, false),
        (Err(PriceCheckProblem::TimedOut), 2 * HOUR, true),
        // The clock was set back.
        (Ok(()), -HOUR, true),
    ];

    for (second, (outcome, age, is_due)) in (10..).zip(earlier) {
        for (config, is_expected) in [(&off, false), (&on, is_due)] {
            note_check(&folder, outcome, now() - age);
            fs::write(folder.path().join("config.toml"), config).unwrap();
            let before = host.downloads();
            let service = Service::start_with(folder, host.price_list());
            if is_expected {
                host.answer(Err(DownloadError::TimedOut));
                service.wait_until("it is downloaded", |_| host.downloads() == before + 1);
                service.wait_until_checked();
            }
            let message = format!("msg_{second}_{is_expected}_{}", config.len());
            service.append("home", MAIN, &reply(second, &message));
            let stored = format!("SELECT count(*) FROM message WHERE external_id = '{message}'");
            service.wait_for(&stored, &1);
            assert_eq!(host.downloads(), before + u64::from(is_expected), "{second}");
            folder = service.stop();
        }
    }
}

#[test]
fn newer_prices_are_looked_for_again_when_the_time_has_come() {
    let host = Host::new();
    let service = unpriced(&host);
    let on = service.entry("home", "home") + AUTO_UPDATE;
    let folder = service.stop();
    fs::write(folder.path().join("config.toml"), on).unwrap();
    let soon = 1_500;

    let checked_at = now() - DAY + soon;
    store_in(&folder)
        .update_downloaded_prices(&[], &[], checked_at)
        .unwrap();
    let service = Service::start_with(folder, host.price_list());
    service.wait_until("it has begun", |_| host.downloads() == 1);
    assert!(service.status.describe().prices.checking_since.unwrap() >= checked_at + DAY);
    host.answer(Err(DownloadError::TimedOut));
    assert!(service.wait_until_checked().problem.is_some());
    let folder = service.stop();

    let failed_at = now() - HOUR + soon;
    note_check(&folder, Err(PriceCheckProblem::TimedOut), failed_at);
    let service = Service::start_with(folder, host.price_list());
    service.wait_until("it is tried again", |_| host.downloads() == 2);
    assert!(service.status.describe().prices.checking_since.unwrap() >= failed_at + HOUR);
    service.stop();
}

/// It has looked for newer prices once, and does so every day.
fn updating(host: &Host) -> Service {
    let service = unpriced(host);
    service.configure(&(service.entry("home", "home") + AUTO_UPDATE));
    host.answer(Ok(list(&[])));
    service.wait_until("it is turned on", |status| {
        status.prices.checked_at.is_some() && !status.prices.is_paused
    });
    service
}

impl Service {
    /// As if a day had gone by.
    fn make_check_due(&self) {
        self.status.note_last_price_check(PriceCheck {
            checked_at: Some(now() - DAY),
            ..PriceCheck::default()
        });
    }
}

#[test]
fn turning_it_off_counts_even_if_the_configuration_cannot_be_stored() {
    let host = Host::new();
    let service = updating(&host);
    let other = service.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();

    service.configure(&(service.entry("home", "home") + &override_with(5)));
    service.wait_until("storing fails", |status| status.storing_failure.is_some());
    service.make_check_due();
    thread::sleep(LONGEST_WAIT * 5);

    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    service.wait_for(COSTS, &"20847500".to_owned());
    service.wait_until("it is in use", |status| status.configuration.waiting.is_none());
    assert!(!service.status.describe().prices.auto_update);
    service.stop();
    assert_eq!(host.downloads(), 1);
}

#[test]
fn turning_it_off_counts_even_if_the_next_check_becomes_due_before_it_is_taken_up() {
    let host = Host::new();
    let service = updating(&host);
    let other = service.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    // Storing it has to wait, and so does everything after it.
    service.append("home", MAIN, &reply(2, "msg_2"));
    thread::sleep(Duration::from_millis(500));

    service.configure(&service.entry("home", "home"));
    service.wait_until("it is understood", |status| status.configuration.waiting.is_some());
    service.make_check_due();
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);

    let status = service.wait_until("it is in use", |status| status.configuration.waiting.is_none());
    assert!(!status.prices.auto_update);
    service.wait_for(MESSAGES, &"msg_1 msg_2".to_owned());
    service.stop();
    assert_eq!(host.downloads(), 1);
}

#[test]
fn turning_it_off_during_a_download_ends_only_the_ones_after_it() {
    let host = Host::new();
    let service = updating(&host);
    service.make_check_due();
    service.wait_until("it has begun", |_| host.downloads() == 2);

    service.configure(&service.entry("home", "home"));
    service.wait_until("it is turned off", |status| !status.prices.auto_update);
    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));

    service.wait_for(COSTS, &"20847500".to_owned());
    service.wait_until_checked();
    service.make_check_due();
    thread::sleep(LONGEST_WAIT * 5);
    service.stop();
    assert_eq!(host.downloads(), 2);
}

#[test]
fn nothing_is_downloaded_by_itself_while_the_file_cannot_be_understood() {
    let host = Host::new();
    let service = updating(&host);
    let entry_of_home = service.entry("home", "home");

    service.configure(&format!("{entry_of_home}[prices]\nauto_update = off\n"));
    let status = service.wait_until("it has a problem", |status| status.configuration.problem.is_some());
    assert!(status.prices.auto_update && status.prices.is_paused);
    service.make_check_due();
    thread::sleep(LONGEST_WAIT * 5);
    assert_eq!(host.downloads(), 1);
    service.client().update_prices().unwrap().wait().unwrap();
    host.answer(Ok(list(&[])));
    service.wait_until_checked();
    assert_eq!(host.downloads(), 2);

    service.make_check_due();
    service.configure(&(entry_of_home + AUTO_UPDATE));
    service.wait_until("it goes on", |_| host.downloads() == 3);
    assert!(!service.status.describe().prices.is_paused);
    service.stop();
}

#[test]
fn a_request_counts_like_a_check_that_was_due() {
    let host = Host::new();
    let service = updating(&host);
    let time_until_check = || service.status.time_until_price_check(now()).unwrap();
    let hours = |hours| Duration::from_hours(hours);

    for (answer, longest) in [(Ok(list(&[])), hours(24)), (Err(DownloadError::TimedOut), hours(1))] {
        // Not due yet, but sooner than after the request.
        service.status.note_last_price_check(PriceCheck {
            checked_at: Some(now() - DAY + HOUR / 2),
            ..PriceCheck::default()
        });
        service.client().update_prices().unwrap().wait().unwrap();
        host.answer(answer);
        service.wait_until_checked();
        let time = time_until_check();
        assert!(time <= longest && time > longest - hours(1) / 4, "{time:?}");
    }
    assert_eq!(host.downloads(), 3);
    service.stop();
}
