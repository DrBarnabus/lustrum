use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::Command,
    sync::mpsc,
    thread,
};

use jiff::civil::date;
use lustrum_model::{LongContext, Price, TokenRates};
use lustrum_prices::{PriceFile, UnlikeLitellm};

use crate::{history::Version, report::Report, whats_new};

const LIST: &str = "model_prices_and_context_window.json";
const FIRST: &str = "0123456789abcdef0123456789abcdef01234567";
const SECOND: &str = "89abcdef0123456789abcdef0123456789abcdef";
/// 1 May 2026, the date of the first version.
const COMPARED_AT: i64 = 1_777_593_600_000;

fn entry(fields: &str) -> String {
    format!(
        r#"{{"cache_creation_input_token_cost":3.75e-06,"cache_creation_input_token_cost_above_1hr":6e-06,"cache_read_input_token_cost":3e-07,"input_cost_per_token":3e-06,"input_cost_per_token_batches":1.5e-06,"litellm_provider":"anthropic","max_input_tokens":1000000,"mode":"chat","output_cost_per_token":1.5e-05,"provider_specific_entry":{{"us":1.1}},"search_context_cost_per_query":{{"search_context_size_high":0.01,"search_context_size_low":0.01,"search_context_size_medium":0.01}},"source":"https://example.com/pears","supports_vision":true{fields}}}"#
    )
}

fn list(models: &[(&str, String)]) -> String {
    let models: Vec<_> = models
        .iter()
        .map(|(name, entry)| format!("{}:{entry}", serde_json::to_string(name).unwrap()))
        .collect();
    format!("{{{}}}", models.join(","))
}

/// The same price as in `entry`.
fn pear(starts_at: i64) -> Price {
    Price {
        model: "claude-pear-1".to_owned(),
        starts_at,
        rates: TokenRates {
            input: 3_000_000_000,
            output: 15_000_000_000,
            cache_read: Some(300_000_000),
            cache_write_5m: Some(3_750_000_000),
            cache_write_1h: Some(6_000_000_000),
        },
        long_context: None,
        web_search_nanodollars: Some(10_000_000),
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: [("us".to_owned(), 1_100_000)].into(),
    }
}

fn file(litellm_commit: &str, prices: Vec<Price>) -> PriceFile {
    PriceFile {
        litellm_commit: litellm_commit.to_owned(),
        compared_at: COMPARED_AT,
        unlike_litellm: BTreeMap::new(),
        prices,
    }
}

fn report(versions: &[String]) -> String {
    report_with(&file(FIRST, vec![pear(0)]), versions)
}

fn report_with(file: &PriceFile, versions: &[String]) -> String {
    let mut report = Report::new(file);
    for (index, text) in versions.iter().enumerate() {
        let version = Version {
            commit: if index == 0 { FIRST } else { SECOND }.to_owned(),
            date: date(2026, 5, i8::try_from(index).unwrap() + 1),
        };
        report.add(&version, text.as_bytes());
    }
    report.finish(SECOND, date(2026, 5, 20))
}

#[test]
fn new_changed_and_removed_models_are_shown_with_their_dates() {
    let dear = entry("").replace(r#""input_cost_per_token":3e-06"#, r#""input_cost_per_token":4e-06"#);
    let long = entry(concat!(
        r#","input_cost_per_token_above_200k_tokens":6e-06,"output_cost_per_token_above_200k_tokens":2.25e-05"#,
        r#","cache_read_input_token_cost_above_200k_tokens":6e-07"#,
        r#","cache_creation_input_token_cost_above_1hr_above_200k_tokens":1.2e-05"#,
    ));
    let versions = [
        list(&[("claude-pear-1", entry("")), ("claude-quince-2", entry(""))]),
        list(&[("claude-pear-1", dear), ("claude-quince-2", entry(""))]),
        list(&[("claude-pear-1", entry("")), ("claude-plum-3", long)]),
    ];

    assert_eq!(
        report(&versions),
        "\
claude-pear-1
  2026-05-02 89abcdef0123 changed: input 3 -> 4 (unusual: output, cache_read, cache_write_5m, cache_write_1h)
  2026-05-03 89abcdef0123 changed: input 4 -> 3

claude-plum-3
  2026-05-03 89abcdef0123 added: cache_read 0.3, cache_read over 200k 0.6, cache_write_1h 6, \
cache_write_1h over 200k 12, cache_write_5m 3.75, input 3, input over 200k 6, output 15, output over 200k 22.5, \
us multiplier 1.1, web_search 0.01 (unusual: output over 200k)

claude-quince-2
  2026-05-03 89abcdef0123 removed from LiteLLM's list

Latest bundled prices that differ from LiteLLM's:
  claude-plum-3: not bundled

Newer versions compared: 2. Latest commit: 89abcdef0123456789abcdef0123456789abcdef, compared on 2026-05-20.
"
    );
}

#[test]
fn only_what_sets_a_price_through_the_anthropic_api_counts() {
    let elsewhere = entry("").replace(r#""litellm_provider":"anthropic""#, r#""litellm_provider":"bedrock""#);
    let same_price = entry("")
        .replace("1.5e-06", "1e-06")
        .replace(r#""supports_vision":true"#, r#""supports_vision":false"#);
    let versions = [
        list(&[("claude-pear-1", entry(""))]),
        list(&[
            ("claude-pear-1", same_price),
            ("anthropic.claude-pear-1", elsewhere),
            ("pear-1", entry("")),
        ]),
    ];

    assert_eq!(
        report(&versions),
        format!("Nothing new. Newer versions compared: 1. Latest commit: {SECOND}, compared on 2026-05-20.\n")
    );
}

#[test]
fn latest_prices_are_compared_with_litellms_even_when_nothing_is_new() {
    let fast = entry("").replace(r#"{"us":1.1}"#, r#"{"us":1.1,"fast":2.0}"#);
    let versions = [list(&[("claude-pear-1", fast)])];
    let differences = |file: &PriceFile| {
        let report = report_with(file, &versions);
        let rest = report.strip_prefix("Latest bundled prices that differ from LiteLLM's:\n  claude-pear-1: ");
        rest.map(|rest| rest.lines().next().unwrap().to_owned())
    };
    let mut same = pear(5);
    same.speed_multipliers.insert("fast".to_owned(), 2_000_000);
    let mut dear = same.clone();
    dear.rates.input *= 10;
    dear.long_context = Some(LongContext {
        threshold_tokens: 200_000,
        rates: pear(0).rates,
    });

    assert_eq!(differences(&file(FIRST, vec![same.clone(), pear(0)])), None);
    let mut wrong = file(FIRST, vec![pear(0), dear]);
    let expected = "cache_read over 200k 0.3, not none; cache_write_1h over 200k 6, not none; \
                    cache_write_5m over 200k 3.75, not none; input 30, not 3; input over 200k 3, not none; \
                    output over 200k 15, not none";
    assert_eq!(differences(&wrong).as_deref(), Some(expected));

    let unlike = UnlikeLitellm {
        reason: "pears are dear".to_owned(),
        price: same.clone(),
    };
    let unlike: BTreeMap<_, _> = [("claude-pear-1".to_owned(), unlike)].into();
    wrong.unlike_litellm = unlike.clone();
    assert_eq!(differences(&wrong), Some(format!("{expected} (meant: pears are dear)")));
    let mut stale = file(FIRST, vec![same]);
    stale.unlike_litellm = unlike;
    assert_eq!(
        differences(&stale).as_deref(),
        Some("the same, though it is meant to differ")
    );
}

/// What the report says is wrong in the bundled file.
fn mistakes(file: &PriceFile, versions: &[String]) -> Vec<String> {
    let report = report_with(file, versions);
    let mistakes = report
        .lines()
        .filter_map(|line| line.strip_prefix("Wrong in the bundled file: "));
    mistakes.map(str::to_owned).collect()
}

#[test]
fn every_difference_must_be_recorded_as_it_was_in_the_version_that_was_compared() {
    let versions = [
        list(&[("claude-pear-1", entry("")), ("claude-quince-2", entry(""))]),
        list(&[("claude-pear-1", entry("").replace("1.5e-05", "2e-05"))]),
    ];
    let mut dear = pear(0);
    dear.rates.output += 1_000_000_000;
    let mut unlike = file(FIRST, vec![dear.clone()]);
    let unrecorded = "`unlike_litellm` doesn't say what LiteLLM listed for claude-pear-1: output 16, not 15.";
    assert_eq!(mistakes(&unlike, &versions), [unrecorded]);

    let mut record = |price| {
        let reason = "pears are dear".to_owned();
        unlike.unlike_litellm = [("claude-pear-1".to_owned(), UnlikeLitellm { reason, price })].into();
        mistakes(&unlike, &versions)
    };
    assert_eq!(record(pear(0)), [""; 0]);
    dear.rates.output += 1_000_000_000;
    assert_eq!(record(dear), [unrecorded.replace("16", "17")]);
}

#[test]
fn the_day_of_the_comparison_must_fit_the_versions() {
    let versions = [
        list(&[("claude-pear-1", entry(""))]),
        list(&[]),
        list(&[("claude-pear-1", entry(""))]),
    ];
    let compared_on = |day: i64| {
        let compared_at = COMPARED_AT + (day - 1) * 86_400_000;
        let file = PriceFile {
            compared_at,
            ..file(FIRST, vec![pear(0)])
        };
        mistakes(&file, &versions)
    };

    assert_eq!(compared_on(1), [""; 0]);
    assert_eq!(compared_on(2), [""; 0]);
    assert_eq!(compared_on(0), ["`compared` is before the day of `litellm_commit`."]);
    let too_late = "`compared` is after a version that is newer than `litellm_commit`.";
    assert_eq!(compared_on(3), [too_late]);
    assert_eq!(compared_on(20), [too_late]);
    assert_eq!(compared_on(21), [too_late, "`compared` is in the future."]);
}

#[test]
fn a_price_in_an_unknown_field_is_still_noticed() {
    let versions = [
        list(&[("claude-pear-1", entry(""))]),
        list(&[(
            "claude-pear-1",
            entry(r#","cache_creation_input_token_cost_above_2hr":9e-06,"tool_cost":0.5"#),
        )]),
    ];

    let report = report(&versions);

    assert!(
        report.contains("cache_creation_input_token_cost_above_2hr none -> 0.000009"),
        "{report}"
    );
    assert!(report.contains("tool_cost none -> 0.5"), "{report}");
}

#[test]
fn a_version_that_cannot_be_read_is_skipped() {
    let versions = [
        list(&[("claude-pear-1", entry(""))]),
        "<<<<<<< {".to_owned(),
        "[]".to_owned(),
        list(&[("claude-pear-1", entry(""))]),
    ];

    assert_eq!(
        report(&versions),
        format!(
            "Nothing new. Newer versions compared: 1. Latest commit: {SECOND}, compared on 2026-05-20. Versions that can't be read: 2.\n"
        )
    );
}

#[test]
fn an_entry_that_cannot_be_read_does_not_hide_the_others() {
    let broken = entry("").replace("1.5e-05", "1e400");
    let versions = [
        list(&[("claude-pear-1", entry("")), ("claude-quince-2", entry(""))]),
        list(&[
            ("claude-pear-1", entry("").replace("1.5e-05", "2e-05")),
            ("claude-quince-2", broken),
        ]),
    ];

    let report = report(&versions);

    assert!(report.contains("changed: output 15 -> 20 "), "{report}");
    assert!(report.contains("output 15 -> none"), "{report}");
}

#[test]
fn text_from_the_list_cannot_control_the_terminal() {
    let versions = [
        list(&[]),
        list(&[("claude-\u{1b}[2J\npear\u{202e}", entry(r#","\u001b]0;cost":1"#))]),
    ];

    let report = report(&versions);

    assert!(report.starts_with("claude-\\u{1b}[2J\\u{a}pear\\u{202e}\n"), "{report}");
    assert!(report.contains(r"\u{1b}]0;cost 1"), "{report}");
    assert!(!report.contains(['\u{1b}', '\u{202e}']));
}

fn git(folder: &Path, arguments: &[&str]) -> String {
    let mut command = Command::new("git");
    // Git sets them for a hook, and they lead to the repository of that hook.
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().to_uppercase().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .args([
            "-c",
            "user.name=Sam",
            "-c",
            "user.email=sam@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(arguments)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn the_tests_leave_the_repository_of_a_hook_alone() {
    let folder = tempfile::tempdir().unwrap();
    let of_hook = folder.path().join("of-hook");

    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "tests::versions_come_from_the_main_branch_of_a_repository"])
        .env("GIT_DIR", &of_hook)
        .output()
        .unwrap();

    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success() && said.contains("1 passed"), "{said}");
    assert!(!of_hook.exists());
}

#[test]
fn versions_come_from_the_main_branch_of_a_repository() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let write = |text: &str| fs::write(folder.join(LIST), text).unwrap();
    let commit = || {
        git(folder, &["add", "."]);
        git(folder, &["commit", "--quiet", "--message", "Pears"]);
        git(folder, &["rev-parse", "HEAD"])
    };
    git(folder, &["init", "--quiet", "--initial-branch=main"]);
    for allowed in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
        git(folder, &["config", allowed, "true"]);
    }
    let priced = |dollars: &str| {
        let input = format!(r#""input_cost_per_token":{dollars}e-06"#);
        list(&[(
            "claude-pear-1",
            entry("").replace(r#""input_cost_per_token":3e-06"#, &input),
        )])
    };
    write(&priced("1"));
    commit();
    write(&priced("2"));
    let reviewed = commit();
    git(folder, &["switch", "--quiet", "--create", "side"]);
    write(&priced("3"));
    commit();
    write(&priced("4"));
    commit();
    git(folder, &["switch", "--quiet", "main"]);
    fs::write(folder.join("other"), "pears").unwrap();
    commit();
    git(folder, &["merge", "--quiet", "--no-ff", "--message", "Side", "side"]);
    let latest = git(folder, &["rev-parse", "HEAD"]);
    let path = folder.to_str().unwrap().replace('\\', "/");
    let url = format!("file:///{}", path.trim_start_matches('/'));

    let report = whats_new(&url, &file(&reviewed, vec![pear(0)]), date(2026, 5, 20)).unwrap();

    let changes: Vec<_> = report.lines().filter(|line| line.contains("->")).collect();
    assert_eq!(changes.len(), 1, "{report}");
    assert!(
        changes[0].contains(&format!("{} changed: input 2 -> 4", &latest[..12])),
        "{report}"
    );
    assert!(
        report.ends_with(&format!(
            "Newer versions compared: 1. Latest commit: {latest}, compared on 2026-05-20.\n"
        )),
        "{report}"
    );

    whats_new(&url, &file(FIRST, Vec::new()), date(2026, 5, 20)).unwrap_err();
}

const SERVER: &str = "PRICE_HISTORY_TEST_SERVER";

/// Answers as a Git server does until it is asked for its branches, and passes on everything it was sent.
fn serve(listener: &TcpListener, requests: &mpsc::Sender<String>) {
    const BRANCHES: &str = "001e# service=git-upload-pack\n0000000eversion 2\n0012agent=git/2.0\n000cls-refs\n\
                            0011fetch=filter\n0017object-format=sha1\n0000";
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        let request = read_request(&stream);
        let (status, body) = if request.starts_with("GET ") {
            ("200 OK", BRANCHES)
        } else {
            ("404 Not Found", "")
        };
        requests.send(request).unwrap();
        let length = body.len();
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/x-git-upload-pack-advertisement\r\n\
             Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        )
        .unwrap();
    }
}

fn read_request(stream: &TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    while !request.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut request).unwrap(), 0);
    }
    let length = request
        .lines()
        .find_map(|line| line.to_lowercase().strip_prefix("content-length: ")?.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    request + &String::from_utf8(body).unwrap()
}

/// Runs itself again as someone whose settings all say something about them.
#[test]
fn requests_say_nothing_about_the_user() {
    if let Ok(url) = env::var(SERVER) {
        whats_new(&url, &file(FIRST, Vec::new()), date(2026, 5, 20)).unwrap_err();
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (sender, requests) = mpsc::channel();
    thread::spawn(move || serve(&listener, &sender));
    let home = tempfile::tempdir().unwrap();
    let settings =
        format!("[http]\nextraHeader = \"X-From: sam\"\nuserAgent = sam\n[url \"{url}sam/\"]\ninsteadOf = {url}\n");
    for (name, content) in [
        (".gitconfig", settings.as_str()),
        (".netrc", "default login sam password pears\n"),
        ("_netrc", "default login sam password pears\n"),
    ] {
        fs::write(home.path().join(name), content).unwrap();
    }

    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "tests::requests_say_nothing_about_the_user"])
        .env(SERVER, format!("{url}pears.git"))
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("GIT_CONFIG_SYSTEM", home.path().join(".gitconfig"))
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "http.extraHeader")
        .env("GIT_CONFIG_VALUE_0", "X-Also-From: sam")
        .env("LANGUAGE", "cy:de")
        .env("LC_ALL", "de_DE.UTF-8")
        .env("LANG", "de_DE.UTF-8")
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let requests: Vec<_> = requests.try_iter().collect();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[0].starts_with("GET /pears.git/info/refs?service=git-upload-pack "));
    assert!(requests[1].starts_with("POST /pears.git/git-upload-pack "));
    assert!(requests[1].contains("000dagent=git0"), "{}", requests[1]);
    for request in requests {
        let request = request.to_lowercase();
        assert!(request.contains("\r\nuser-agent: git\r\n"), "{request}");
        for revealing in ["sam", "authorization", "accept-language", "session-id", env::consts::OS] {
            assert!(!request.contains(revealing), "{revealing}: {request}");
        }
    }
}
