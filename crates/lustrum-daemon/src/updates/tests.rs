use std::{
    cell::Cell,
    collections::BTreeSet,
    env,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    time::Instant,
};

use super::*;
use crate::{Config, DataFolder, Folders};

/// As GitHub answers for a public repository, with made-up values.
pub fn release(tag: &str) -> Vec<u8> {
    let release = include_str!("latest_release.json");
    let tagged = r#""tag_name": "v0.2.1""#;
    assert!(release.contains(tagged));
    release.replace(tagged, &format!(r#""tag_name": "{tag}""#)).into_bytes()
}

fn newer_than(own: &str, answer: Answer) -> Result<Option<String>, LookError> {
    let newer = Releases::made_up(own, move || answer.clone()).newer()?;
    Ok(newer.map(|version| version.to_string()))
}

#[test]
fn only_a_release_that_comes_later_is_newer() {
    for (own, latest, is_newer) in [
        ("0.2.0", "0.2.1", true),
        ("0.9.0", "0.10.0", true),
        ("0.2.1", "0.2.1", false),
        ("0.2.1+b5bcc5f", "0.2.1", false),
        ("0.2.2", "0.2.1", false),
        ("0.10.0", "0.9.0", false),
        // A preview comes before the release that it leads to, and after the last one.
        ("0.2.1-preview.9+b5bcc5f", "0.2.1", true),
        ("0.2.2-preview.1+b5bcc5f", "0.2.1", false),
    ] {
        let newer = newer_than(own, Ok(release(&format!("v{latest}"))));

        assert_eq!(newer.unwrap(), is_newer.then(|| latest.to_owned()), "{own}, {latest}");
    }
}

#[test]
fn without_any_release_there_is_no_newer_one() {
    assert_eq!(newer_than("0.2.0", Err(DownloadError::Refused(404))).unwrap(), None);
}

#[test]
fn an_answer_that_names_no_release_is_a_problem_and_never_quoted() {
    let long = format!("v0.3.0-{}", "pears".repeat(1_000));
    let tags = [
        "",
        "v",
        "0.3.0",
        "v0.3",
        "v0.3.0.1",
        "V0.3.0",
        "pears",
        "v0.3.0-pears",
        "v0.3.0+pears",
        "vv0.3.0",
        " v0.3.0",
        "v99999999999999999999.0.0",
        "v0.3.0\\u001b[31mpears",
        &long,
    ];
    let of_tags = tags.map(|tag| (release(tag), LookError::NotAVersion.to_string()));
    let others = [
        &b""[..],
        b"pears",
        b"[]",
        b"{}",
        b"null",
        br#"{"tag_name": null}"#,
        br#"{"tag_name": 3}"#,
        br#"{"tag_name": "v0.3.0""#,
        b"<html>pears</html>",
    ];
    let others = others.map(|answer| (answer.to_vec(), LookError::NotARelease.to_string()));

    for (answer, expected) in of_tags.into_iter().chain(others) {
        let shown = String::from_utf8_lossy(&answer).into_owned();
        let error = newer_than("0.2.0", Ok(answer)).unwrap_err();

        assert_eq!(error.to_string(), expected, "{shown}");
        assert_eq!(error.problem(), UpdateCheckProblem::InvalidAnswer);
        assert!(!error.to_string().contains("pears"), "{error}");
    }
}

#[test]
fn a_failed_download_is_a_problem_of_its_own_kind() {
    for (error, problem) in [
        (DownloadError::Unreachable, UpdateCheckProblem::Unreachable),
        (DownloadError::NotSecure, UpdateCheckProblem::NotSecure),
        (DownloadError::Refused(403), UpdateCheckProblem::Refused),
        (DownloadError::Refused(500), UpdateCheckProblem::Refused),
        (DownloadError::TimedOut, UpdateCheckProblem::TimedOut),
        (DownloadError::TooLarge, UpdateCheckProblem::InvalidAnswer),
        (DownloadError::InvalidAnswer, UpdateCheckProblem::InvalidAnswer),
    ] {
        assert_eq!(newer_than("0.2.0", Err(error)).unwrap_err().problem(), problem);
    }
    let messages: BTreeSet<_> = UpdateCheckProblem::ALL.iter().copied().map(message_of).collect();
    assert_eq!(messages.len(), UpdateCheckProblem::ALL.len());
}

#[test]
fn only_an_installed_copy_that_knows_its_version_asks() {
    let asks = |is_installed, own| Releases::for_copy(is_installed, own, || Ok(release("v0.2.1"))).is_some();

    assert!(asks(true, "0.2.0"));
    assert!(!asks(false, "0.2.0"));
    assert!(!asks(true, "0.0.0"));
    assert!(!asks(true, "0.0.0+b5bcc5f"));
    assert!(Releases::of_github(false).is_none());
}

/// Only one more round, so that a laptop which is soon closed again hears of it too.
#[test]
fn after_the_machine_has_slept_github_is_asked_one_round_later() {
    const DAY: i64 = 24 * 60 * 60 * 1_000;
    let patience = Duration::from_secs(60);
    let folders = Folders {
        config: "/config".into(),
        data: DataFolder::new("/data"),
        default_source: "/claude".into(),
    };
    // The clock is read twice before the first round, and then before and after each wait.
    for first_read_awake in [3, 4] {
        let status = StatusBoard::new(Path::new("/state"), &folders, 1);
        status.configure(&Config {
            sources: Vec::new(),
            uses_default_source: false,
            price_overrides: Vec::new(),
            auto_update_prices: false,
            check_updates: true,
            warnings: Vec::new(),
        });
        let (asked, asking) = mpsc::channel();
        let releases = Releases::made_up("0.2.0", move || {
            asked.send(Instant::now()).unwrap();
            Ok(release("v0.2.1"))
        });
        let (woke_up, waking) = mpsc::channel();
        let reads = Cell::new(0);
        let clock = move || {
            reads.set(reads.get() + 1);
            if reads.get() == first_read_awake {
                woke_up.send(Instant::now()).unwrap();
            }
            now() + if reads.get() < first_read_awake { 0 } else { 2 * DAY }
        };
        let (until_dropped, dropped) = mpsc::channel();
        let watching = thread::spawn(move || watch(&releases, &status, &ChangeFeed::default(), &dropped, clock));

        let woke_up = waking.recv_timeout(patience).unwrap();
        let asked = asking.recv_timeout(patience).unwrap();
        assert!(asked - woke_up >= LONGEST_WAIT, "{:?}", asked - woke_up);
        drop(until_dropped);
        watching.join().unwrap();
    }
}

const PROXIED: &str = "UPDATE_TEST_PROXY";

/// Runs itself again behind a proxy that lets nobody through, so that GitHub itself is never asked.
#[test]
fn the_latest_release_is_asked_of_github() {
    const NAME: &str = "updates::tests::the_latest_release_is_asked_of_github";
    if env::var_os(PROXIED).is_some() {
        let error = lustrum_download::download(LATEST_RELEASE, LARGEST_ANSWER_BYTES).unwrap_err();
        assert_eq!(error, DownloadError::Unreachable);
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let asked = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let head = BufReader::new(&stream).lines().map_while(Result::ok);
        let head: Vec<_> = head.take_while(|line| !line.is_empty()).collect();
        stream.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").unwrap();
        head
    });

    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", NAME])
        .env(PROXIED, "1")
        .env("ALL_PROXY", address)
        .env("NO_PROXY", "")
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    assert_eq!(
        asked.join().unwrap(),
        [
            "CONNECT api.github.com:443 HTTP/1.1",
            "Host: api.github.com:443",
            "User-Agent: lustrum",
            "Proxy-Connection: Keep-Alive",
        ]
    );
}
