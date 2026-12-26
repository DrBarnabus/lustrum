use std::collections::BTreeMap;

use lustrum_model::{FirstOf, LiveSession, Measure, PriceCheckProblem, PricesStatus, TokenRates};

use super::*;
use crate::prices::Downloaded;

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

    service.client().update_prices().unwrap();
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

    client.update_prices().unwrap();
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

    client.update_prices().unwrap();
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

    client.update_prices().unwrap();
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
    service.client().update_prices().unwrap();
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
    service.client().update_prices().unwrap();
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
        service.client().update_prices().unwrap();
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

    service.client().update_prices().unwrap();
    host.answer(Ok(list(&[])));
    assert_eq!(service.wait_until_checked().problem, None);
    service.stop();
}

#[test]
fn newer_prices_that_cannot_be_stored_are_a_problem_like_any_other() {
    let host = Host::new();
    let service = unpriced(&host);
    service.client().update_prices().unwrap();
    service.wait_until("it is downloaded", |_| host.downloads() == 1);
    let other = service.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();

    host.answer(Ok(list(&[entry(ALDER, &usual_rates(5))])));

    let problem = service.wait_until_checked().problem.unwrap();
    assert_eq!(problem.kind, PriceCheckProblem::NotStored);
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    assert_eq!(service.find::<String>(COSTS), "none");
    service.client().update_prices().unwrap();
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
            scope.spawn(|| client.update_prices().unwrap());
        }
    });
    let since = service.status.describe().prices.checking_since;
    assert!(since.is_some());
    clients[0].update_prices().unwrap();
    assert_eq!(service.status.describe().prices.checking_since, since);
    // Everything else goes on meanwhile.
    service.append("home", MAIN, &reply(2, "msg_2"));
    service.wait_for(MESSAGES, &"msg_1 msg_2".to_owned());
    host.answer(Ok(list(&[])));
    host.answer(Ok(list(&[])));

    service.wait_until_checked();
    assert_eq!(host.downloads(), 1);
    clients[1].update_prices().unwrap();
    service.wait_until_checked();
    assert_eq!(host.downloads(), 2);
    service.stop();
}

#[test]
fn a_stop_does_not_wait_for_a_download() {
    let host = Host::new();
    let service = unpriced(&host);
    service.client().update_prices().unwrap();
    service.wait_until("it has begun", |_| host.downloads() == 1);

    let folder = service.stop();

    let service = Service::start_with(folder, host.price_list());
    let prices = service.wait_until_checked();
    assert_eq!(prices.checked_at, None);
    assert_eq!(prices.problem.unwrap().kind, PriceCheckProblem::Interrupted);
    service.client().update_prices().unwrap();
    host.answer(Ok(list(&[])));
    host.answer(Ok(list(&[])));
    assert_eq!(service.wait_until_checked().problem, None);
    service.stop();
}

#[test]
fn an_override_that_changes_during_a_download_comes_first() {
    let host = Host::new();
    let service = unpriced(&host);
    service.client().update_prices().unwrap();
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

    service.client().update_prices().unwrap();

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

    service.client().update_prices().unwrap();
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
