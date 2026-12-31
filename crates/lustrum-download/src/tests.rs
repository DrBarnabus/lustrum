use std::{
    env,
    io::{self, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    process::Command,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use ureq::Proxy;

use super::*;

/// `{"pears": 3}`, compressed.
const COMPRESSED: [u8; 32] = [
    0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xff, 0xab, 0x56, 0x2a, 0x48, 0x4d, 0x2c, 0x2a, 0x56, 0xb2,
    0x52, 0x30, 0xae, 0x05, 0x00, 0x48, 0xc0, 0x45, 0x3c, 0x0c, 0x00, 0x00, 0x00,
];

/// Gives the same answer to every request, and passes on what it was sent.
fn serve(answer: impl Into<Vec<u8>>) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let answer = answer.into();
    let (sender, requests) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            if sender.send(read_request(&mut stream)).is_err() || stream.write_all(&answer).is_err() {
                return;
            }
            // Windows takes an answer back if its connection is closed before everything received has been read.
            let _ = stream.shutdown(Shutdown::Write);
            let _ = io::copy(&mut stream, &mut io::sink());
        }
    });
    (address, requests)
}

/// Up to the empty line, or only the first byte of something other than HTTP.
fn read_request(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") && matches!(stream.read(&mut byte), Ok(1)) {
        request.push(byte[0]);
        if !request[0].is_ascii_alphabetic() {
            break;
        }
    }
    String::from_utf8_lossy(&request).into_owned()
}

fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let length = body.len();
    let head = format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {length}\r\nConnection: close\r\n\r\n");
    [head.as_bytes(), body].concat()
}

fn local() -> ConfigBuilder<AgentScope> {
    config().https_only(false).proxy(None)
}

fn get_from(address: &str, largest_bytes: u64) -> Result<Vec<u8>, DownloadError> {
    get(&format!("http://{address}/list.json"), local().build(), largest_bytes)
}

#[track_caller]
fn assert_says_nothing_about_the_user_or_the_machine(request: &str, address: &str) {
    let request = request.to_lowercase();
    let mut lines: Vec<_> = request.trim_end().lines().collect();
    lines[1..].sort_unstable();
    let host = format!("host: {address}");
    assert_eq!(
        lines,
        [
            "get /list.json http/1.1",
            "accept-encoding: gzip",
            "accept: */*",
            &host,
            "user-agent: lustrum",
        ]
    );
}

#[test]
fn a_request_says_nothing_about_the_user_or_the_machine() {
    let (address, requests) = serve(answer("200 OK", "", b"{}"));

    assert_eq!(get_from(&address, 100).unwrap(), b"{}");

    assert_says_nothing_about_the_user_or_the_machine(&requests.recv().unwrap(), &address);
}

#[test]
fn a_redirect_is_followed_and_says_nothing_more() {
    let (new, asked) = serve(answer("200 OK", "", b"{}"));
    let to_new = format!("Location: http://{new}/list.json\r\n");
    let (old, _requests) = serve(answer("301 Moved Permanently", &to_new, b"pears"));

    assert_eq!(get_from(&old, 100).unwrap(), b"{}");

    assert_says_nothing_about_the_user_or_the_machine(&asked.recv().unwrap(), &new);
}

#[test]
fn redirects_that_never_end_are_an_error() {
    let (address, requests) = serve(answer("302 Found", "Location: /list.json\r\n", b""));

    assert_eq!(get_from(&address, 100), Err(DownloadError::InvalidAnswer));

    assert!(requests.try_iter().count() < 20);
}

#[test]
fn the_size_limit_counts_what_was_decompressed() {
    const LIST: &[u8] = br#"{"pears": 3}"#;
    let compressed = answer("200 OK", "Content-Encoding: gzip\r\n", &COMPRESSED);
    for (what, answer) in [("plain", answer("200 OK", "", LIST)), ("compressed", compressed)] {
        let (address, _requests) = serve(answer);

        assert_eq!(get_from(&address, 12).unwrap(), LIST, "{what}");
        let error = get_from(&address, 11).unwrap_err();
        assert_eq!(error, DownloadError::TooLarge, "{what}");
    }
}

#[test]
fn a_large_answer_is_downloaded_if_the_limit_allows_it() {
    const LARGE: u64 = 64 * 1024 * 1024;
    let list = vec![b' '; 11 * 1024 * 1024];
    let (address, _requests) = serve(answer("200 OK", "", &list));

    assert!(get_from(&address, LARGE).unwrap() == list);
}

#[test]
fn an_answer_that_is_not_whole_is_an_error() {
    let cut_off = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"pears\": 3";
    let to_elsewhere = "Location: ftp://pears.example.com/pears\r\n";
    for (answer, expected) in [
        (answer("404 Not Found", "", b"pears"), DownloadError::Refused(404)),
        (
            answer("503 Service Unavailable", "", b"pears"),
            DownloadError::Refused(503),
        ),
        (answer("302 Found", to_elsewhere, b""), DownloadError::InvalidAnswer),
        (
            answer("200 OK", "Content-Encoding: gzip\r\n", b"pears"),
            DownloadError::InvalidAnswer,
        ),
        (cut_off.into(), DownloadError::Unreachable),
        (b"pears".to_vec(), DownloadError::InvalidAnswer),
        (Vec::new(), DownloadError::Unreachable),
    ] {
        let (address, _requests) = serve(answer);

        let error = get_from(&address, 1_000).unwrap_err();

        assert_eq!(error, expected);
        assert!(!format!("{error} {error:?}").contains("pears"), "{error}");
    }
}

#[test]
fn a_host_that_nobody_answers_at_cannot_be_reached() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    drop(listener);

    assert_eq!(get_from(&address, 1_000), Err(DownloadError::Unreachable));
}

#[test]
fn a_server_that_stops_answering_is_given_up_on() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&mut stream);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n")
            .unwrap();
        while stream.write_all(b" ").is_ok() {
            thread::sleep(Duration::from_millis(20));
        }
    });
    let impatient = local().timeout_global(Some(Duration::from_millis(300))).build();
    let start = Instant::now();

    let error = get(&url, impatient, 1_000_000).unwrap_err();

    assert_eq!(error, DownloadError::TimedOut);
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(config().build().timeouts().global, Some(TIME_LIMIT));
}

#[test]
fn a_connection_that_times_out_took_too_long() {
    let timed_out = ureq::Error::Io(ErrorKind::TimedOut.into());

    assert_eq!(DownloadError::from(timed_out), DownloadError::TimedOut);
}

#[test]
fn only_https_is_used_with_the_certificates_of_the_operating_system() {
    let (address, requests) = serve("pears");
    let config = || config().proxy(None).build();

    let error = get(&format!("http://{address}/"), config(), 1_000).unwrap_err();
    assert_eq!(error, DownloadError::NotSecure);
    assert!(requests.try_recv().is_err());

    let error = get(&format!("https://{address}/"), config(), 1_000).unwrap_err();
    assert_eq!(error, DownloadError::NotSecure);
    let handshake = requests.recv().unwrap();
    assert!(handshake.starts_with('\u{16}'), "{handshake:?}");
    let tls = config();
    assert!(matches!(tls.tls_config().root_certs(), RootCerts::PlatformVerifier));
    assert!(!tls.tls_config().disable_verification());
}

const PROXIED: &str = "DOWNLOAD_TEST_PROXY";
const REAL: &str = "https://pears.example.com/list.json";

/// Runs itself again as someone who has a proxy, so that the real address is only ever asked of that proxy.
fn requests_through_proxy(test: &str, scheme: &str) -> Vec<String> {
    let (address, requests) = serve(answer("403 Forbidden", "", b""));
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", &format!("tests::{test}")])
        .env(PROXIED, "1")
        .env("ALL_PROXY", format!("{scheme}://{address}"))
        .env("NO_PROXY", "")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    requests.try_iter().collect()
}

#[test]
fn everything_is_fetched_through_the_users_proxy() {
    if env::var_os(PROXIED).is_some() {
        download(REAL, 1_000).unwrap_err();
        return;
    }

    let requests = requests_through_proxy("everything_is_fetched_through_the_users_proxy", "http");

    let expected = "CONNECT pears.example.com:443 HTTP/1.1\r\nHost: pears.example.com:443\r\n\
                    User-Agent: lustrum\r\nProxy-Connection: Keep-Alive\r\n\r\n";
    assert_eq!(requests, [expected]);
}

/// Only with the kind that leaves it to the proxy to look up the address.
#[test]
fn everything_is_fetched_through_the_users_socks_proxy() {
    if env::var_os(PROXIED).is_some() {
        download(REAL, 1_000).unwrap_err();
        return;
    }

    let requests = requests_through_proxy("everything_is_fetched_through_the_users_socks_proxy", "socks5h");

    assert_eq!(requests, ["\u{5}"]);
}

#[test]
fn no_kind_of_socks_proxy_is_bypassed() {
    for (scheme, version) in [
        ("socks4", "\u{4}"),
        ("socks4a", "\u{4}"),
        ("socks5", "\u{5}"),
        ("socks5h", "\u{5}"),
    ] {
        let (proxy, proxied) = serve("");
        let (address, direct) = serve(answer("200 OK", "", b"{}"));
        let proxy = Proxy::new(&format!("{scheme}://{proxy}")).unwrap();
        let config = local().proxy(Some(proxy)).build();

        get(&format!("http://{address}/"), config, 1_000).unwrap_err();

        assert_eq!(proxied.recv().unwrap(), version, "{scheme}");
        assert!(direct.try_recv().is_err(), "{scheme}");
    }
}
