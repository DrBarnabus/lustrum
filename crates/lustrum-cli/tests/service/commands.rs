use std::{
    env, fs,
    io::{Read, Write},
    process::{Output, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::Value;

use crate::{
    assert_does_not_run, failure_of, fake,
    installation::{Installation, SERVICE},
    success_of,
};

const PATIENCE: Duration = Duration::from_secs(60);
const SESSION: &str = "projects/C--dev-orchard/5e550000-0000-4000-8000-000000000001.jsonl";

/// A source with a session file that holds no record and a file that isn't known, and a source that isn't there.
pub fn installation_with_sources() -> Installation {
    let installation = Installation::collecting();
    let claude = installation.folder("claude");
    let session = claude.join(SESSION);
    fs::create_dir_all(session.parent().unwrap()).unwrap();
    fs::write(&session, "not a record\n").unwrap();
    let beside_it = session.with_extension("");
    fs::create_dir(&beside_it).unwrap();
    fs::write(beside_it.join("notes.txt"), "made up\n").unwrap();
    let config = format!(
        "[[source]]\nname = 'home'\npath = '{}'\n[[source]]\nname = 'shed'\npath = '{}'\n",
        claude.display(),
        installation.folder("missing").display()
    );
    fs::write(installation.folder("config.toml"), config).unwrap();
    installation
}

pub fn run(installation: &Installation, arguments: &[&str]) -> Output {
    installation.lustrum(arguments).output().unwrap()
}

/// What `status` prints once both sources have been looked at.
#[track_caller]
fn settled_status(installation: &Installation, arguments: &[&str]) -> String {
    let started = Instant::now();
    loop {
        let json = success_of(&run(installation, &["status", "--json"]));
        let is_settled = json.contains(r#""state":"offline""#)
            && json.contains(r#""up_to_date_since":""#)
            && json.contains(r#""defects":{"#);
        if is_settled {
            return success_of(&run(installation, arguments));
        }
        assert!(started.elapsed() < PATIENCE, "{json}");
        thread::sleep(Duration::from_millis(50));
    }
}

pub fn status_is_compact_text_when_it_is_piped() {
    let installation = installation_with_sources();

    let status = settled_status(&installation, &["status"]);

    assert!(!status.contains('\u{1b}') && !status.contains("  "), "{status}");
    for line in [
        "- shed is out of reach.",
        "malformed lines in source home:\nlines\tfiles\terror\n1\t1\t",
        "path\nprojects/C--dev-orchard/5e550000-0000-4000-8000-000000000001/notes.txt",
        "home\tonline\t",
        "shed\toffline\t-\t-\t",
    ] {
        assert!(status.contains(line), "{line}\n{status}");
    }
}

pub fn status_is_one_object_as_json() {
    let installation = installation_with_sources();

    let status = settled_status(&installation, &["status", "--json"]);

    assert_eq!(status.lines().count(), 1, "{status}");
    let object: Value = serde_json::from_str(&status).unwrap();
    assert_eq!(object.as_object().unwrap().len(), 2, "{status}");
    for (place, value) in [
        ("/schema_version", Value::from(2)),
        ("/status/sources/0/name", Value::from("home")),
        ("/status/sources/0/unrecognised_files/total", Value::from(1)),
        ("/status/sources/1/state", Value::from("offline")),
    ] {
        assert_eq!(object.pointer(place), Some(&value), "{place} of {status}");
    }
}

pub fn status_is_a_table_with_colour_in_a_terminal() {
    let installation = installation_with_sources();
    settled_status(&installation, &["status"]);

    let shown = shown_in_a_terminal(&installation, &["status"], "default source folder");

    assert!(
        shown.contains("\u{1b}[31m") || shown.contains("\u{1b}[38;5;1m"),
        "{shown:?}"
    );
    assert!(shown.contains("followed by") && !shown.contains('\t'), "{shown:?}");
}

/// Everything that the terminal is sent, until it has been sent `last`.
pub fn shown_in_a_terminal(installation: &Installation, arguments: &[&str], last: &str) -> String {
    const CURSOR_POSITION: &[u8] = b"\x1b[1;1R";

    let size = PtySize {
        rows: 100,
        cols: 400,
        ..PtySize::default()
    };
    let terminal = native_pty_system().openpty(size).unwrap();
    let mut input = terminal.master.take_writer().unwrap();
    // Windows starts nothing in a new terminal until that has said where its cursor is.
    if cfg!(windows) {
        input.write_all(CURSOR_POSITION).unwrap();
    }
    let mut output = terminal.master.try_clone_reader().unwrap();
    let shown = Arc::new(Mutex::new(Vec::new()));
    let reading = Arc::clone(&shown);
    thread::spawn(move || {
        let mut part = [0; 1024];
        while let Ok(count @ 1..) = output.read(&mut part) {
            reading.lock().unwrap().extend(part.iter().take(count));
        }
    });

    let lustrum = installation.lustrum(arguments);
    let mut command = CommandBuilder::new(lustrum.get_program());
    command.args(lustrum.get_args());
    command.cwd(env::temp_dir());
    for (name, value) in lustrum.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        }
    }
    for variable in ["NO_COLOR", "CLICOLOR", "CLICOLOR_FORCE", fake::VERSIONS] {
        command.env_remove(variable);
    }
    command.env("TERM", "xterm-256color");
    let mut client = terminal.slave.spawn_command(command).unwrap();
    drop(terminal.slave);

    let started = Instant::now();
    loop {
        let text = String::from_utf8_lossy(&shown.lock().unwrap()).into_owned();
        if text.contains(last) {
            assert!(client.wait().unwrap().success(), "{text:?}");
            return text;
        }
        assert!(started.elapsed() < PATIENCE, "{text:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn a_reindex_is_accepted_and_says_how_to_follow_it() {
    let installation = installation_with_sources();
    let how_to_follow = "again. `lustrum status` shows when it has ended.\n";

    let all = success_of(&run(&installation, &["reindex"]));
    assert_eq!(all, format!("Reading the files of all sources {how_to_follow}"));

    let one = success_of(&run(
        &installation,
        &["reindex", "--source", "home", "--since", "2026-01-31"],
    ));
    assert_eq!(
        one,
        format!("Reading the files of source home since 2026-01-31 {how_to_follow}")
    );

    let json = success_of(&run(&installation, &["reindex", "--since", "all", "--json"]));
    assert_eq!(
        json,
        "{\"schema_version\":2,\"reindex\":{\"source\":null,\"since\":null}}\n"
    );

    let mut today = installation.lustrum(&["reindex", "--since", "today", "--json"]);
    let today = success_of(&today.env("TZ", "Europe/London").output().unwrap());
    assert!(today.contains(r#""since":"2"#), "{today}");

    let shown = shown_in_a_terminal(&installation, &["reindex"], "has ended.");
    assert!(shown.contains("Reading the files of all sources"), "{shown:?}");
}

pub fn an_unknown_source_is_not_found() {
    let installation = installation_with_sources();

    for arguments in [
        ["reindex", "--source", "barn"].as_slice(),
        &["reindex", "--source", "barn", "--json"],
    ] {
        let error = failure_of(&run(&installation, arguments), 4);

        assert_eq!(
            error,
            "error: there is no source named barn\nThe sources are: home, shed\n"
        );
    }
}

pub fn arguments_that_make_no_sense_are_refused() {
    let installation = Installation::collecting();

    for arguments in [
        ["reindex", "--since", "14d"].as_slice(),
        &["reindex", "--since", "2026-02-30"],
        &["status", "--limit", "0"],
        &["status", "--since", "7d"],
    ] {
        let output = run(&installation, arguments);

        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(!output.stderr.is_empty() && output.stdout.is_empty());
    }
    assert_does_not_run(&installation);
}

pub fn a_service_that_cannot_be_reached_may_be_kept_out_by_a_sandbox() {
    let installation = Installation::new().with_own_programs();
    let program = installation.program(SERVICE);
    // It is a link to this test, so it must not be written to.
    fs::remove_file(&program).unwrap();
    fs::write(&program, "not a program").unwrap();

    let error = failure_of(&run(&installation, &["status"]), 3);

    assert!(
        error.contains("can't be started") && error.contains("sandbox"),
        "{error}"
    );
}

pub fn a_time_zone_without_a_name_is_taken_as_utc_with_a_warning() {
    let installation = installation_with_sources();
    let run_there = |arguments: &[&str]| {
        let mut command = installation.lustrum(arguments);
        let output = command.env("TZ", "GMT0BST,M3.5.0/1,M10.5.0").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).unwrap()
    };

    for arguments in [["reindex", "--since", "7d"].as_slice(), &["status"]] {
        let warning = run_there(arguments);

        assert!(
            warning.starts_with("warning: ") && warning.contains("Set TZ"),
            "{warning}"
        );
        assert_eq!(warning.lines().count(), 1, "{warning}");
    }
    assert_eq!(run_there(&["status", "--json"]), "");
}

#[cfg(any(windows, target_os = "linux"))]
pub fn an_output_that_cannot_be_written_is_a_failure() {
    let installation = installation_with_sources();
    let file = installation.folder("output");
    fs::write(&file, "").unwrap();

    for arguments in [["status"].as_slice(), &["status", "--json"], &["reindex"]] {
        // Linux has a device that is always full. Windows refuses to write to what was opened for reading.
        let output = if cfg!(windows) {
            fs::File::open(&file).unwrap()
        } else {
            fs::File::options().write(true).open("/dev/full").unwrap()
        };
        let mut command = installation.lustrum(arguments);

        let error = failure_of(&command.stdout(output).output().unwrap(), 1);

        assert!(error.contains("the output can't be written"), "{error}");
    }
}

pub fn a_closed_output_is_no_failure() {
    let installation = installation_with_sources();
    success_of(&run(&installation, &["status"]));

    for arguments in [["status"].as_slice(), &["status", "--json"], &["reindex"]] {
        let mut command = installation.lustrum(arguments);
        let mut client = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        drop(client.stdout.take());

        let output = client.wait_with_output().unwrap();

        assert_eq!(success_of(&output), "");
    }
}

pub fn the_guide_is_printed_without_the_service() {
    let installation = Installation::new();

    let guide = success_of(&run(&installation, &["guide"]));

    assert_eq!(guide, lustrum_guide::GUIDE);
    assert_eq!(installation.starts(), 0);
}
