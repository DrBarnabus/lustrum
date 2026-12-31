//! `prices list` against a real `lustrumd`. `prices update` too, behind a proxy that never lets the download through, and
//! against a made-up service for what a download can bring, because a test can't give a real one a list.

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read},
    net::TcpStream,
    process::{Command, Output, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use lustrum_model::{
    ConfigurationStatus, FirstOf, ListedPrice, LongContext, Price, PriceCheckProblem, PriceOrigin, PricesProblem,
    PricesStatus, ServiceFolders, ServiceStatus, TokenRates,
};
use lustrum_protocol::{
    Answer, ClientMessage, Freshness, Hello, PROTOCOL_VERSION, Request, RequestError, ServiceMessage,
    connection::{Listener, Stream},
    frame::{self, Frame},
};
use lustrum_store::Store;
use serde_json::{Value, json};

use crate::{commands::shown_in_a_terminal, installation::Installation, success_of};

const PATIENCE: Duration = Duration::from_secs(60);
/// 2030-01-01, 2031-01-01 and 2030-06-01, all at 00:00 UTC.
const IN_2030: i64 = 1_893_456_000_000;
const IN_2031: i64 = 1_924_992_000_000;
const MID_2030: &str = "2030-06-01";
const HAIKU: &str = "claude-3-haiku-20240307";
const FOOTNOTE: &str = "multipliers for speed and region";
const FIRST_PRICE: &str = "a price in use from a day still to come is the model's first";
const DOWNLOADING: &str = "Downloading LiteLLM's price list from raw.githubusercontent.com, which uses the network.\n";

fn rates(input: u64) -> TokenRates {
    let input = input * 1_000_000_000;
    TokenRates {
        input,
        output: input * 5,
        cache_read: Some(input / 10),
        cache_write_5m: Some(input / 4 * 5),
        cache_write_1h: Some(input * 2),
    }
}

fn price(model: &str, starts_at: i64, input: u64) -> Price {
    Price {
        model: model.to_owned(),
        starts_at,
        rates: rates(input),
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

/// With prices of every origin, a price that starts later, unknown rates and an override without a date.
fn installation_with_prices() -> Installation {
    let installation = Installation::collecting();
    let data = installation.folder("data");
    fs::create_dir_all(&data).unwrap();
    let in_use = Price {
        long_context: Some(LongContext {
            threshold_tokens: 200_000,
            rates: rates(6),
        }),
        web_search_nanodollars: Some(10_000_000),
        speed_multipliers: BTreeMap::from([("fast".to_owned(), 6_000_000)]),
        inference_region_multipliers: BTreeMap::from([("us".to_owned(), 1_100_000)]),
        ..price("claude-alder-9", IN_2030, 3)
    };
    let mut store = Store::open(data.join("lustrum.db")).unwrap();
    store
        .replace_prices(PriceOrigin::Downloaded, &[in_use, price("claude-alder-9", IN_2031, 4)])
        .unwrap();
    drop(store);
    let config = format!(
        "[prices.models.\"claude-cedar-1\"]\ninput = 5.0\noutput = 25.0\n\
         [prices.models.\"{HAIKU}\"]\ninput = 1.0\noutput = 2.0\ncache_read = 0.08\nfrom = {MID_2030}\n\
         [prices.models.\"claude-dogwood-2\"]\ninput = 7.0\noutput = 8.0\nfrom = 2020-01-01\n"
    );
    fs::write(installation.folder("config.toml"), config).unwrap();
    installation
}

fn run(installation: &Installation, arguments: &[&str]) -> Output {
    installation.lustrum(arguments).output().unwrap()
}

#[track_caller]
fn item<'a>(prices: &'a Value, list: &str, model: &str) -> &'a Value {
    let items = prices.pointer(&format!("/prices/{list}/items")).unwrap();
    let found = items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item.get("model") == Some(&json!(model)));
    found.unwrap_or_else(|| panic!("{model} isn't in {list} of {prices}"))
}

fn rates_json(input: f64, output: f64, read: f64, write_5m: f64, write_1h: f64) -> Value {
    json!({
        "input_usd_per_million_tokens": input,
        "output_usd_per_million_tokens": output,
        "cache_read_usd_per_million_tokens": read,
        "cache_write_5m_usd_per_million_tokens": write_5m,
        "cache_write_1h_usd_per_million_tokens": write_1h,
    })
}

fn with(mut object: Value, others: Value) -> Value {
    let Value::Object(others) = others else {
        panic!("{others}");
    };
    object.as_object_mut().unwrap().extend(others);
    object
}

pub fn prices_are_listed_as_one_object() {
    let installation = installation_with_prices();

    let text = success_of(&run(&installation, &["prices", "list", "--json", "--limit", "1000"]));

    assert_eq!(text.lines().count(), 1, "{text}");
    let prices: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(prices.as_object().unwrap().len(), 2, "{text}");
    assert_eq!(prices.get("schema_version"), Some(&json!(2)));
    let in_use = with(
        rates_json(3.0, 15.0, 0.3, 3.75, 6.0),
        json!({
            "model": "claude-alder-9",
            "origin": "downloaded",
            "starts_at": "2030-01-01T00:00:00Z",
            "web_search_usd_per_search": 0.01,
            "long_context": with(rates_json(6.0, 30.0, 0.6, 7.5, 12.0), json!({"over_tokens": 200_000})),
            "speed_multipliers": {"fast": 6.0},
            "inference_region_multipliers": {"us": 1.1},
        }),
    );
    assert_eq!(item(&prices, "in_use", "claude-alder-9"), &in_use);
    let later = with(
        rates_json(4.0, 20.0, 0.4, 5.0, 8.0),
        json!({
            "model": "claude-alder-9",
            "origin": "downloaded",
            "starts_at": "2031-01-01T00:00:00Z",
            "web_search_usd_per_search": null,
            "long_context": null,
            "speed_multipliers": {},
            "inference_region_multipliers": {},
        }),
    );
    assert_eq!(item(&prices, "later", "claude-alder-9"), &later);
    let undated = json!({
        "model": "claude-cedar-1",
        "origin": "override",
        "starts_at": null,
        "input_usd_per_million_tokens": 5.0,
        "output_usd_per_million_tokens": 25.0,
        "cache_read_usd_per_million_tokens": null,
        "cache_write_5m_usd_per_million_tokens": null,
        "cache_write_1h_usd_per_million_tokens": null,
        "web_search_usd_per_search": null,
        "long_context": null,
        "speed_multipliers": {},
        "inference_region_multipliers": {},
    });
    assert_eq!(item(&prices, "in_use", "claude-cedar-1"), &undated);
    let bundled = item(&prices, "in_use", HAIKU);
    assert_eq!(
        (bundled.get("origin"), bundled.get("input_usd_per_million_tokens")),
        (Some(&json!("bundled")), Some(&json!(0.25)))
    );
    let overridden_later = item(&prices, "later", HAIKU);
    assert_eq!(
        (overridden_later.get("origin"), overridden_later.get("starts_at")),
        (Some(&json!("override")), Some(&json!("2030-06-01T00:00:00Z")))
    );
}

pub fn prices_are_listed_as_compact_text() {
    let installation = installation_with_prices();

    let text = success_of(&run(&installation, &["prices", "list", "--limit", "1000"]));

    assert!(!text.contains('\u{1b}') && !text.contains("  "), "{text}");
    let header = "model\tinput\toutput\tcache read\tcache write 5m\tcache write 1h\tfrom (UTC)\torigin\n";
    assert!(
        text.starts_with(&format!("prices in use, in dollars per million tokens:\n{header}")),
        "{text}"
    );
    let (in_use, later) = text
        .split_once("prices that start later, in dollars per million tokens:\n")
        .unwrap();
    for line in [
        "claude-alder-9 *\t$3.00\t$15.00\t$0.30\t$3.75\t$6.00\t2030-01-01\tdownloaded\n".to_owned(),
        "claude-cedar-1\t$5.00\t$25.00\tunknown\tunknown\tunknown\tall dates\toverride\n".to_owned(),
        format!("{HAIKU}\t$0.25\t$1.25\t$0.03\t$0.30\t$0.50\t2024-03-04\tbundled\n"),
    ] {
        assert!(in_use.contains(&line), "{line}{text}");
    }
    for line in [
        "claude-alder-9\t$4.00\t$20.00\t$0.40\t$5.00\t$8.00\t2031-01-01\tdownloaded\n".to_owned(),
        format!("{HAIKU}\t$1.00\t$2.00\t$0.08\tunknown\tunknown\t2030-06-01\toverride\n"),
    ] {
        assert!(later.contains(&line), "{line}{text}");
    }
    assert!(in_use.contains(FIRST_PRICE), "{text}");
    assert!(text.contains("\n* costs more with a long context."), "{text}");
    assert!(text.ends_with(&format!("{FOOTNOTE}\n")), "{text}");

    let first = success_of(&run(&installation, &["prices", "list", "--limit", "2"]));
    assert!(first.contains(" more; --limit shows more)\n"), "{first}");
    let (in_use, later) = first
        .split_once("prices that start later, in dollars per million tokens:\n")
        .unwrap();
    let models: Vec<_> = in_use
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|row| row.0)
        .collect();
    assert_eq!(models, ["model", "claude-dogwood-2", "claude-cedar-1"], "{first}");
    assert!(later.contains(HAIKU) && later.contains("claude-alder-9"), "{first}");
}

pub fn prices_are_listed_as_tables_in_a_terminal() {
    let installation = installation_with_prices();
    success_of(&run(&installation, &["prices", "list"]));

    let shown = shown_in_a_terminal(&installation, &["prices", "list", "--limit", "1000"], FOOTNOTE);

    assert!(
        shown.contains("claude-cedar-1") && shown.contains("unknown"),
        "{shown:?}"
    );
    assert!(shown.contains("cache read") && !shown.contains('\t'), "{shown:?}");
}

fn piped(installation: &Installation, arguments: &[&str]) -> Command {
    let mut command = installation.lustrum(arguments);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}

#[track_caller]
fn asked(installation: &Installation) -> TcpStream {
    let (line, stream) = installation.proxy.requests.recv_timeout(PATIENCE).unwrap();
    assert_eq!(line, "CONNECT raw.githubusercontent.com:443 HTTP/1.1\r\n");
    stream
}

#[track_caller]
fn assert_unreachable(output: &Output, notice: &str) {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(
        errors,
        format!(
            "{notice}error: no newer prices could be got: the host of LiteLLM's price list, or the proxy, can't be \
             reached. The prices from before stay in use\nCheck the network, and HTTPS_PROXY if you go through a \
             proxy.\n"
        )
    );
}

pub fn an_update_that_fails_says_why_and_what_to_do() {
    let installation = Installation::collecting();

    for arguments in [["prices", "update"].as_slice(), &["prices", "update", "--json"]] {
        let client = piped(&installation, arguments).spawn().unwrap();
        drop(asked(&installation));

        assert_unreachable(&client.wait_with_output().unwrap(), DOWNLOADING);
    }
}

pub fn an_update_waits_for_a_download_that_is_under_way() {
    const UNDER_WAY: &str = "Waiting for the download of LiteLLM's price list from raw.githubusercontent.com, which \
                             is already under way.\n";
    let installation = Installation::collecting();
    let first = piped(&installation, &["prices", "update"]).spawn().unwrap();
    let download = asked(&installation);

    let mut second = piped(&installation, &["prices", "update"]).spawn().unwrap();
    let mut errors = BufReader::new(second.stderr.take().unwrap());
    let mut notice = String::new();
    errors.read_line(&mut notice).unwrap();
    assert_eq!(notice, UNDER_WAY);
    drop(download);

    assert_unreachable(&first.wait_with_output().unwrap(), DOWNLOADING);
    let mut error = String::new();
    errors.read_to_string(&mut error).unwrap();
    assert!(error.starts_with("error: no newer prices could be got"), "{error}");
    assert_eq!(second.wait().unwrap().code(), Some(1));
    assert!(installation.proxy.requests.try_recv().is_err());
}

/// What a made-up service says before and after it has looked for newer prices.
#[derive(Default)]
struct Script {
    before: Vec<ListedPrice>,
    /// `None` if the prices can't be read once it has looked.
    after: Option<Vec<ListedPrice>>,
    earlier: Earlier,
    outcome: Outcome,
    is_under_way: bool,
    preparing_for: Duration,
}

/// What it remembers of looking before, which it still says while it looks.
#[derive(Default)]
struct Earlier {
    checked_at: Option<i64>,
    changed_at: Option<i64>,
    problem: Option<PricesProblem>,
    skipped: Vec<String>,
}

#[derive(Default)]
enum Outcome {
    #[default]
    NothingNew,
    NewPrices,
    Skipped(Vec<String>, u64),
    Failed(PricesProblem),
    /// It ends before it has looked, and another one takes its place.
    Replaced,
}

struct MadeUp {
    script: Script,
    started: Instant,
    is_checking: AtomicBool,
    has_checked: AtomicBool,
    looks: AtomicUsize,
    updates: AtomicUsize,
}

impl MadeUp {
    fn serve(installation: &Installation, script: Script) -> Arc<Self> {
        let state = installation.state();
        fs::create_dir_all(&state).unwrap();
        let listener = Listener::open(&state).unwrap();
        let service = Arc::new(Self {
            is_checking: AtomicBool::new(script.is_under_way),
            script,
            started: Instant::now(),
            has_checked: AtomicBool::new(false),
            looks: AtomicUsize::new(0),
            updates: AtomicUsize::new(0),
        });
        let serving = Arc::clone(&service);
        thread::spawn(move || {
            loop {
                let stream = listener.accept().unwrap();
                let serving = Arc::clone(&serving);
                thread::spawn(move || serving.converse(&stream));
            }
        });
        service
    }

    fn converse(&self, mut stream: &Stream) {
        let is_greeted = Frame::new(&Hello::own()).unwrap().write(&mut stream).is_ok()
            && matches!(frame::read_body(&mut stream, frame::MAX_FRAME_BYTES), Ok(Some(_)));
        if !is_greeted {
            return;
        }
        while let Ok(Some(ClientMessage { id, request, .. })) = frame::read::<ClientMessage>(&mut stream) {
            let is_stop = request == Request::Stop;
            let message = self.answer_to(id, &request);
            if Frame::new(&message).unwrap().write(&mut stream).is_err() || is_stop {
                return;
            }
        }
    }

    fn answer_to(&self, id: u64, request: &Request) -> ServiceMessage {
        let answer = match request {
            Request::Status => Answer::Status(Box::new(self.status())),
            Request::Prices(_) if self.started.elapsed() < self.script.preparing_for => {
                return ServiceMessage::Error {
                    id: Some(id),
                    error: RequestError::Preparing,
                };
            }
            Request::Prices(_) if self.has_checked.load(SeqCst) => match &self.script.after {
                Some(after) => Answer::Prices(after.clone()),
                None => {
                    return ServiceMessage::Error {
                        id: Some(id),
                        error: RequestError::AnswerTooLarge,
                    };
                }
            },
            Request::Prices(_) => Answer::Prices(self.script.before.clone()),
            Request::UpdatePrices => {
                self.updates.fetch_add(1, SeqCst);
                self.is_checking.store(true, SeqCst);
                Answer::UpdatingPrices
            }
            Request::Stop => return ServiceMessage::Stopping { id },
            request => panic!("{request:?}"),
        };
        ServiceMessage::Answer {
            id,
            freshness: Freshness {
                changed_at: None,
                is_importing: false,
            },
            answer,
        }
    }

    /// Once it has been asked to look, it is found looking once, and then done.
    fn status(&self) -> ServiceStatus {
        let is_checking = self.is_checking.load(SeqCst);
        let is_done = is_checking && self.looks.fetch_add(1, SeqCst) > 0;
        if is_done {
            self.has_checked.store(true, SeqCst);
        }
        let folder = String::new;
        ServiceStatus {
            program_version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol_version: PROTOCOL_VERSION,
            database_version: 1,
            folders: ServiceFolders {
                state: folder(),
                config: folder(),
                data: folder(),
                default_source: folder(),
            },
            configuration: ConfigurationStatus {
                problem: None,
                waiting: None,
                warnings: FirstOf::new(Vec::new().into_iter()),
            },
            sources: Vec::new(),
            defects: None,
            prices: self.prices_status((is_checking && !is_done).then_some(1), is_done),
            update: None,
            storing_failure: None,
        }
    }

    fn prices_status(&self, checking_since: Option<i64>, is_done: bool) -> PricesStatus {
        let earlier = &self.script.earlier;
        let mut status = PricesStatus {
            auto_update: false,
            is_paused: false,
            checking_since,
            checked_at: earlier.checked_at,
            changed_at: earlier.changed_at,
            problem: earlier.problem.clone(),
            skipped_models: FirstOf::new(earlier.skipped.clone().into_iter()),
        };
        if !is_done {
            return status;
        }
        let (skipped, in_all) = match &self.script.outcome {
            Outcome::Replaced => return status,
            Outcome::Failed(problem) => {
                status.problem = Some(problem.clone());
                return status;
            }
            Outcome::Skipped(skipped, in_all) => (skipped.clone(), *in_all),
            Outcome::NewPrices => {
                status.changed_at = Some(IN_2030);
                (Vec::new(), 0)
            }
            Outcome::NothingNew => (Vec::new(), 0),
        };
        status.checked_at = Some(IN_2030);
        status.problem = None;
        status.skipped_models = FirstOf::new(skipped.into_iter());
        status.skipped_models.total = in_all;
        status
    }
}

fn listed(origin: PriceOrigin, price: Price) -> ListedPrice {
    ListedPrice {
        origin,
        is_in_use: true,
        price,
    }
}

/// One model gets another price, and one stays as it was.
fn something_new() -> Script {
    let stays = listed(PriceOrigin::Bundled, price("claude-cedar-1", 0, 1));
    Script {
        before: vec![
            listed(PriceOrigin::Bundled, price("claude-alder-9", 0, 3)),
            stays.clone(),
        ],
        after: Some(vec![
            listed(PriceOrigin::Downloaded, price("claude-alder-9", IN_2030, 2)),
            stays,
            // Edited meanwhile, which the download has nothing to do with.
            listed(PriceOrigin::Override, price("claude-elm-3", 0, 9)),
        ]),
        outcome: Outcome::NewPrices,
        ..Script::default()
    }
}

/// What `prices update` printed, after it said that it uses the network.
#[track_caller]
fn updated(installation: &Installation, arguments: &[&str]) -> String {
    let output = run(installation, arguments);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors == DOWNLOADING, "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

pub fn an_update_says_which_models_have_new_prices() {
    let new = "new prices for 1 model: claude-alder-9. `lustrum prices list` shows them\n";
    let json = "{\"schema_version\":2,\"price_update\":{\"has_new_prices\":true,\
                \"updated_models\":{\"total\":1,\"is_complete\":true,\"items\":[\"claude-alder-9\"]},\
                \"skipped_models\":{\"total\":0,\"is_complete\":true,\"items\":[]},\"checked_at\":\"2030-01-01T00:00:00Z\"}}\n";
    for (arguments, printed) in [
        (["prices", "update"].as_slice(), new),
        (&["prices", "update", "--json"], json),
    ] {
        let installation = Installation::new();
        let service = MadeUp::serve(&installation, something_new());

        assert_eq!(updated(&installation, arguments), printed);
        assert_eq!(service.updates.load(SeqCst), 1);
    }

    let installation = Installation::new();
    MadeUp::serve(&installation, something_new());
    let shown = shown_in_a_terminal(&installation, &["prices", "update"], "shows them");
    let (notice, result) = shown.split_once("uses the network.").unwrap();
    assert!(!notice.contains("new prices"), "{shown:?}");
    assert!(result.contains("\u{1b}[32mnew prices for 1 model"), "{shown:?}");
}

pub fn an_update_that_finds_nothing_says_so() {
    let installation = Installation::new();
    MadeUp::serve(&installation, Script::default());

    assert_eq!(
        updated(&installation, &["prices", "update"]),
        "no newer prices were found\n"
    );
}

pub fn an_update_names_the_models_that_kept_their_price() {
    for (skipped, in_all, line) in [
        (
            vec!["claude-alder-9"],
            1,
            "the listed price of 1 model can't be right, so it kept what it had: claude-alder-9\n",
        ),
        (
            vec!["claude-alder-9", "claude-cedar-1"],
            3,
            "the listed price of 3 models can't be right, so they kept what they had: claude-alder-9, claude-cedar-1 \
             and 1 more\n",
        ),
    ] {
        let installation = Installation::new();
        let skipped = skipped.into_iter().map(str::to_owned).collect();
        let script = Script {
            outcome: Outcome::Skipped(skipped, in_all),
            ..Script::default()
        };
        MadeUp::serve(&installation, script);

        let text = updated(&installation, &["prices", "update"]);

        assert_eq!(text, format!("no newer prices were found\n{line}"));
    }
}

pub fn an_update_that_was_under_way_is_not_asked_for_again() {
    let installation = Installation::new();
    let script = Script {
        is_under_way: true,
        ..something_new()
    };
    let service = MadeUp::serve(&installation, script);

    let output = run(&installation, &["prices", "update", "--json"]);

    assert!(output.status.success(), "{output:?}");
    let object: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        object.pointer("/price_update/updated_models/items"),
        Some(&json!(["claude-alder-9"]))
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("already under way"));
    assert_eq!(service.updates.load(SeqCst), 0);
}

pub fn an_update_that_the_service_cannot_store_fails() {
    let installation = Installation::new();
    let script = Script {
        earlier: earlier(),
        outcome: Outcome::Failed(problem(IN_2030, PriceCheckProblem::NotStored)),
        ..Script::default()
    };
    MadeUp::serve(&installation, script);

    let output = run(&installation, &["prices", "update"]);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(
        errors.ends_with("stay in use\nTry again. The logs, beside the database, say more.\n"),
        "{errors}"
    );
}

fn problem(at: i64, kind: PriceCheckProblem) -> PricesProblem {
    PricesProblem {
        at,
        kind,
        message: "the newer prices could not be stored".to_owned(),
    }
}

/// A check that brought new prices, then one that left a model out, and then one that failed.
fn earlier() -> Earlier {
    Earlier {
        checked_at: Some(IN_2030 - 2),
        changed_at: Some(IN_2030 - 2),
        problem: Some(problem(IN_2030 - 1, PriceCheckProblem::TimedOut)),
        skipped: vec!["claude-birch-2".to_owned()],
    }
}

pub fn an_earlier_check_is_not_taken_for_this_one() {
    let installation = Installation::new();
    let script = Script {
        earlier: earlier(),
        ..Script::default()
    };
    MadeUp::serve(&installation, script);

    assert_eq!(
        updated(&installation, &["prices", "update"]),
        "no newer prices were found\n"
    );
}

pub fn an_update_fails_if_the_service_is_replaced_before_it_has_looked() {
    for remembered in [Earlier::default(), earlier()] {
        let installation = Installation::new();
        let script = Script {
            earlier: remembered,
            outcome: Outcome::Replaced,
            ..Script::default()
        };
        MadeUp::serve(&installation, script);

        let output = run(&installation, &["prices", "update", "--json"]);

        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            format!(
                "{DOWNLOADING}error: the service ended before it had looked for newer prices\nRun `lustrum prices \
                 update` again.\n"
            )
        );
    }
}

pub fn an_update_that_cannot_name_the_models_still_succeeded() {
    let installation = Installation::new();
    let script = Script {
        after: None,
        ..something_new()
    };
    MadeUp::serve(&installation, script);

    let output = run(&installation, &["prices", "update"]);

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "the update succeeded, and newer prices were stored. `lustrum prices list` shows the prices\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("warning: the update succeeded"));
}

pub fn prices_are_waited_for_while_the_service_stores_them() {
    let installation = Installation::new();
    let script = Script {
        preparing_for: Duration::from_secs(7),
        before: something_new().before,
        ..Script::default()
    };
    MadeUp::serve(&installation, script);

    let output = run(&installation, &["prices", "list", "--json"]);

    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Waiting for the service, which has just started and is still storing its prices.\n"
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("claude-alder-9"));
}
