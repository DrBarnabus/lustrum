#![allow(
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod client;
mod fake;
mod installation;
mod platform;
#[path = "../support/mod.rs"]
mod support;

use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    sync::Barrier,
    thread,
    time::{Duration, SystemTime},
};

use libtest_mimic::{Arguments, Trial};

#[cfg(windows)]
use lustrum_protocol::connection::{ConnectError, Listener, Stream};
use lustrum_protocol::stop_service;

#[cfg(unix)]
use installation::output_of;
use installation::{Installation, Staying, failure_of, success_of};
use support::{claim, eventually, kill, with_process};

/// This program is also the client that its tests run, and a `lustrumd` of any version, depending on its file name.
fn main() {
    let program = env::current_exe().unwrap();
    match program.file_stem().and_then(|name| name.to_str()) {
        Some(installation::CLIENT) => client::run(),
        Some(installation::SERVICE) => fake::run(),
        _ => libtest_mimic::run(&Arguments::from_args(), tests()).exit(),
    }
}

macro_rules! tests {
    ($($(#[$attribute:meta])* $name:ident),* $(,)?) => {
        fn tests() -> Vec<Trial> {
            vec![$($(#[$attribute])* Trial::test(stringify!($name), || {
                $name();
                Ok(())
            })),*]
        }
    };
}

tests![
    a_client_starts_the_service_and_is_answered,
    #[cfg(debug_assertions)]
    a_development_build_of_a_client_needs_a_home,
    clients_that_start_it_at_the_same_moment_share_one,
    a_client_waits_until_the_last_service_has_finished,
    locks_that_are_never_released_do_not_hang_a_client,
    a_service_that_takes_long_to_start_is_reported_as_starting,
    #[cfg(windows)]
    a_pipe_that_stays_busy_leads_to_a_start,
    #[cfg(windows)]
    a_pipe_name_that_somebody_else_has_taken_leads_to_a_start,
    closing_the_terminal_of_a_client_does_not_stop_the_service,
    a_service_that_is_run_in_a_terminal_logs_there_and_stops_with_ctrl_c,
    #[cfg(windows)]
    ending_the_job_of_a_client_only_stops_the_service_if_it_must,
    a_client_whose_output_is_captured_ends_at_once,
    the_service_does_not_keep_the_folder_that_a_client_ran_in,
    a_relative_home_is_the_same_for_both,
    a_client_that_is_started_by_another_path_finds_the_same_program,
    a_client_that_stays_leaves_no_dead_process_behind,
    an_older_service_is_replaced,
    an_older_service_is_kept_if_there_is_nothing_newer_to_start,
    a_newer_service_is_left_alone,
    clients_with_different_programs_agree_on_the_newer_one,
    a_service_that_cannot_start_is_reported_with_its_log,
    a_missing_program_is_reported,
    a_client_that_is_kept_from_the_service_is_told_so,
    a_client_waits_for_an_upgrade,
    a_client_waits_for_the_upgrade_of_an_older_service,
    a_service_that_is_not_older_is_used_during_an_upgrade,
    a_marker_that_was_left_behind_is_ignored,
    a_restart_replaces_the_service_and_starts_one_that_does_not_run,
];

fn a_client_starts_the_service_and_is_answered() {
    let installation = Installation::new();

    let output = success_of(installation.client("ask"));

    assert_eq!(
        output,
        format!("version {} with protocol 8\n", env!("CARGO_PKG_VERSION"))
    );
    let service = installation.only_service();
    success_of(installation.client("ask"));
    assert_eq!(installation.only_service(), service);
}

#[cfg(debug_assertions)]
fn a_development_build_of_a_client_needs_a_home() {
    let installation = Installation::new();

    let error = failure_of(installation.client("connect").env_remove("LUSTRUM_HOME"));

    assert!(error.contains("LUSTRUM_HOME must be set"), "{error}");
}

fn clients_that_start_it_at_the_same_moment_share_one() {
    const CLIENTS: usize = 8;
    let installation = Installation::new();
    let start = Barrier::new(CLIENTS);

    let clients: Vec<_> = thread::scope(|scope| {
        let clients = [(); CLIENTS].map(|()| {
            scope.spawn(|| {
                start.wait();
                Staying::start(installation.client("stay"))
            })
        });
        clients.into_iter().map(|client| client.join().unwrap()).collect()
    });

    installation.only_service();
    drop(clients);
}

fn a_client_waits_until_the_last_service_has_finished() {
    let installation = Installation::new();
    let finishing = claim(&installation.home.path());

    thread::scope(|scope| {
        let client = scope.spawn(|| success_of(installation.client("connect")));
        thread::sleep(Duration::from_secs(1));
        assert!(!client.is_finished());
        drop(finishing);
    });

    installation.only_service();
}

fn locks_that_are_never_released_do_not_hang_a_client() {
    let installation = Installation::new();
    let _claim = claim(&installation.home.path());

    thread::scope(|scope| {
        for action in ["connect", "restart"] {
            let client = installation.client(action);
            scope.spawn(move || {
                let error = failure_of(client);
                assert!(error.contains("another lustrumd is running"), "{error}");
            });
        }
    });
}

fn a_service_that_takes_long_to_start_is_reported_as_starting() {
    let installation = Installation::of_fake(fake::NEVER_READY);

    let error = failure_of(installation.client("connect"));

    assert!(error.contains("isn't ready yet"), "{error}");
}

#[cfg(windows)]
fn a_pipe_that_stays_busy_leads_to_a_start() {
    let installation = Installation::new();
    let state = installation.home.path().join("state");
    fs::create_dir(&state).unwrap();
    let listener = Listener::open(&state).unwrap();
    let _last_client = Stream::connect(&state).unwrap();
    let _last_service = listener.accept().unwrap();
    drop(listener);
    assert!(matches!(Stream::connect(&state), Err(ConnectError::Busy)));

    success_of(installation.client("connect"));

    installation.only_service();
}

#[cfg(windows)]
fn a_pipe_name_that_somebody_else_has_taken_leads_to_a_start() {
    let installation = Installation::new();
    let state = installation.home.path().join("state");
    success_of(installation.client("connect"));
    let last = installation.only_service();
    kill(last);
    eventually("the last service has gone", || installation.services().is_empty());
    let _taken = platform::take_pipe_name(&state);
    assert!(matches!(Stream::connect(&state), Err(ConnectError::Denied)));

    success_of(installation.client("connect"));

    assert_ne!(installation.only_service(), last);
}

fn closing_the_terminal_of_a_client_does_not_stop_the_service() {
    use portable_pty::{PtySize, native_pty_system};

    let installation = Installation::new();
    let terminal = native_pty_system().openpty(PtySize::default()).unwrap();
    #[cfg(windows)]
    platform::serve(&*terminal.master);
    let client = installation::in_terminal(installation.client("stay"));
    let mut client = terminal.slave.spawn_command(client).unwrap();
    drop(terminal.slave);
    eventually("the service answers", || {
        client.try_wait().unwrap().is_none() && installation.is_connected_to()
    });
    let service = installation.only_service();

    drop(terminal.master);

    client.wait().unwrap();
    success_of(installation.client("connect"));
    assert_eq!(installation.only_service(), service);
}

fn a_service_that_is_run_in_a_terminal_logs_there_and_stops_with_ctrl_c() {
    use portable_pty::{PtySize, native_pty_system};

    #[cfg(windows)]
    platform::let_children_receive_ctrl_c();
    let installation = Installation::new();
    let shell = |program: PathBuf, arguments: &[&str]| {
        let mut shell = support::isolated(if cfg!(windows) { "cmd" } else { "sh" });
        shell.args(if cfg!(windows) {
            ["/d", "/c"].as_slice()
        } else {
            &["-c", r#"exec "$0" "$@""#]
        });
        shell.arg(program).args(arguments);
        shell.env("LUSTRUM_HOME", installation.home.path());
        shell
    };

    let commands = [
        shell(installation.program(installation::SERVICE), &[]),
        // As Cargo does. Elsewhere, there is no difference.
        #[cfg(windows)]
        shell(installation.program(installation::CLIENT), &["run-service"]),
    ];
    for command in commands {
        let terminal = native_pty_system().openpty(PtySize::default()).unwrap();
        let mut input = terminal.master.take_writer().unwrap();
        let shown = platform::read(&*terminal.master, &mut input);
        let mut process = terminal
            .slave
            .spawn_command(installation::in_terminal(command))
            .unwrap();
        drop(terminal.slave);
        let shows = |text: &str| String::from_utf8_lossy(&shown.lock().unwrap()).contains(text);
        eventually("the terminal shows that the service is ready", || shows("ready"));
        installation.only_service();

        input.write_all(b"\x03").unwrap();

        eventually("the terminal shows that the service has stopped", || shows("stopped"));
        eventually("the service has ended", || installation.services().is_empty());
        process.wait().unwrap();
    }
}

#[cfg(windows)]
fn ending_the_job_of_a_client_only_stops_the_service_if_it_must() {
    use platform::Job;

    for allows_breakaway in [true, false] {
        let installation = Installation::new();
        let job = Job::new(allows_breakaway);
        let mut client = installation.client("stay-when-told");
        let client = Staying::start_with(&mut client, |process| job.add(process));
        let service = installation.only_service();

        drop(job);

        eventually("the client has ended", || client.has_ended());
        if allows_breakaway {
            assert_eq!(installation.services(), [service]);
        } else {
            eventually("the service has ended", || installation.services().is_empty());
        }
    }
}

fn a_client_whose_output_is_captured_ends_at_once() {
    let installation = Installation::new();
    success_of(installation.client("connect"));
    installation.only_service();

    #[cfg(unix)]
    {
        let installation = Installation::new();
        let client = installation.client("connect");
        let mut shell = support::isolated("sh");
        shell
            .args(["-c", r#""$0" connect 3>&1 >/dev/null"#])
            .arg(client.get_program());
        shell.env("LUSTRUM_HOME", installation.home.path());
        assert!(output_of(shell).status.success());
        installation.only_service();
    }
}

fn the_service_does_not_keep_the_folder_that_a_client_ran_in() {
    let installation = Installation::new();
    let folder = tempfile::tempdir().unwrap();
    let mut client = installation.client("connect");
    client.current_dir(folder.path());

    success_of(client);

    let service = installation.only_service();
    assert_eq!(installation::working_folder_of(service).parent(), None);
    fs::remove_dir(folder.path()).unwrap();
}

fn a_relative_home_is_the_same_for_both() {
    let installation = Installation::new();
    let home = installation.home.path();
    let mut client = installation.client("connect");
    client.current_dir(home.parent().unwrap());
    client.env("LUSTRUM_HOME", home.file_name().unwrap());

    success_of(client);

    installation.only_service();
}

fn a_client_that_is_started_by_another_path_finds_the_same_program() {
    let installation = Installation::new();
    let program = installation.program(installation::CLIENT);
    #[cfg(windows)]
    let path = fs::canonicalize(program).unwrap();
    #[cfg(unix)]
    let path = {
        // On macOS, a program that was started through a link is only told the path of the link, and this one goes by
        // the name in it.
        let link = installation.home.path().join(installation::CLIENT);
        std::os::unix::fs::symlink(program, &link).unwrap();
        link
    };
    let mut client = support::isolated(path);
    client.arg("connect").env("LUSTRUM_HOME", installation.home.path());

    success_of(client);

    let service = installation.only_service();
    assert_eq!(installation::working_folder_of(service).parent(), None);
}

fn a_client_that_stays_leaves_no_dead_process_behind() {
    let installation = Installation::new();
    let _client = Staying::start(installation.client("stay"));
    let service = installation.only_service();

    kill(service);

    eventually("it has gone", || with_process(service, |_| ()).is_none());
}

fn an_older_service_is_replaced() {
    for version in ["0.0.9 8", "0.0.9 1", "0.1.0 1"] {
        let installation = Installation::new();
        let older = installation.run_fake(version);

        let output = success_of(installation.client("connect"));

        assert!(output.contains(env!("CARGO_PKG_VERSION")), "{output}");
        assert!(older.has_ended());
        installation.only_service();
    }
}

fn an_older_service_is_kept_if_there_is_nothing_newer_to_start() {
    let installation = Installation::of_fake("0.0.9 8");
    let _older = installation.run_fake("0.0.9 8");
    let service = installation.only_service();

    let output = success_of(installation.client("connect"));

    assert!(output.contains("0.0.9"), "{output}");
    assert_eq!(installation.only_service(), service);

    let installation = Installation::of_fake("0.0.9 1");

    let error = failure_of(installation.client("connect"));

    assert!(error.contains("version 0.0.9 with protocol 1"), "{error}");
    assert!(error.contains(env!("CARGO_PKG_VERSION")), "{error}");
    installation.only_service();
}

fn a_newer_service_is_left_alone() {
    let installation = Installation::new();
    let _newer = installation.run_fake("99.0.0 8");
    let service = installation.only_service();

    let output = success_of(installation.client("connect"));

    assert!(output.contains("99.0.0"), "{output}");
    let error = failure_of(installation.client("restart"));
    assert!(error.contains("version 99.0.0 with protocol 8"), "{error}");
    assert_eq!(installation.only_service(), service);

    let installation = Installation::new();
    let _newer = installation.run_fake("99.0.0 9");
    let service = installation.only_service();

    let error = failure_of(installation.client("connect"));

    assert!(error.contains("version 99.0.0 with protocol 9"), "{error}");
    assert!(error.contains(env!("CARGO_PKG_VERSION")), "{error}");
    assert_eq!(installation.only_service(), service);
}

/// All clients have the same version, but half of them have an older `lustrumd` beside them.
fn clients_with_different_programs_agree_on_the_newer_one() {
    let newer = Installation::new();
    let older = Installation::of_fake("0.0.9 8").with_home_of(&newer);
    let start = Barrier::new(6);

    thread::scope(|scope| {
        for number in 0..6 {
            let installation = if number % 2 == 0 { &newer } else { &older };
            let start = &start;
            scope.spawn(move || {
                start.wait();
                success_of(installation.client("connect"));
            });
        }
    });

    let output = success_of(older.client("connect"));
    assert!(output.contains(env!("CARGO_PKG_VERSION")), "{output}");
    newer.only_service();
}

fn a_service_that_cannot_start_is_reported_with_its_log() {
    let installation = Installation::new();
    let state = installation.home.path().join("state");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("folders.toml"), "damaged").unwrap();

    let error = failure_of(installation.client("connect"));

    let logs = state.join("logs");
    assert!(error.contains("stopped as soon as it was started"), "{error}");
    assert!(error.contains(logs.to_str().unwrap()), "{error}");
    assert!(support::logged_in(&logs, "lustrumd").contains("folders.toml"));
    assert!(installation.services().is_empty());
}

fn a_missing_program_is_reported() {
    let installation = Installation::new().with_own_programs();
    fs::remove_file(installation.program(installation::SERVICE)).unwrap();

    let error = failure_of(installation.client("connect"));

    assert!(error.contains("isn't beside this program"), "{error}");
}

fn a_client_that_is_kept_from_the_service_is_told_so() {
    let installation = Installation::new();
    success_of(installation.client("connect"));
    let service = installation.only_service();
    platform::keep_clients_from(&installation.home.path().join("state"));

    let error = failure_of(installation.client("connect"));

    assert!(error.contains("isn't allowed to connect"), "{error}");
    assert_eq!(installation.services(), [service]);
}

fn a_client_waits_for_an_upgrade() {
    let installation = Installation::new().with_own_programs();
    let marker = installation.program("lustrumd.upgrading");
    fs::write(&marker, "").unwrap();

    thread::scope(|scope| {
        let client = scope.spawn(|| success_of(installation.client("connect")));
        thread::sleep(Duration::from_secs(1));
        assert!(!client.is_finished());
        assert!(installation.services().is_empty());
        fs::remove_file(&marker).unwrap();
    });

    installation.only_service();
}

/// The upgrade may stop the service itself, and may fail to bring a newer program.
fn a_client_waits_for_the_upgrade_of_an_older_service() {
    let own = env!("CARGO_PKG_VERSION");
    for (installation, stops_service, expected) in [
        (Installation::new(), true, own),
        (Installation::new(), false, own),
        (Installation::of_fake("0.0.9 8"), true, "0.0.9"),
    ] {
        let installation = installation.with_own_programs();
        let older = installation.run_fake("0.0.9 8");
        let marker = installation.program("lustrumd.upgrading");
        fs::write(&marker, "").unwrap();

        thread::scope(|scope| {
            let client = scope.spawn(|| success_of(installation.client("connect")));
            thread::sleep(Duration::from_secs(1));
            assert!(!client.is_finished() && !older.has_ended());
            if stops_service {
                stop_service(&installation.home.path().join("state")).unwrap();
            }
            fs::remove_file(&marker).unwrap();
            let output = client.join().unwrap();
            assert!(output.contains(expected), "{output}");
        });

        eventually("the older service has ended", || older.has_ended());
        installation.only_service();
    }
}

fn a_service_that_is_not_older_is_used_during_an_upgrade() {
    let installation = Installation::new().with_own_programs();
    success_of(installation.client("connect"));
    let service = installation.only_service();
    fs::write(installation.program("lustrumd.upgrading"), "").unwrap();

    success_of(installation.client("connect"));

    assert_eq!(installation.only_service(), service);
}

fn a_marker_that_was_left_behind_is_ignored() {
    let installation = Installation::new().with_own_programs();
    let marker = fs::File::create(installation.program("lustrumd.upgrading")).unwrap();
    marker.set_modified(SystemTime::now() - Duration::from_mins(6)).unwrap();

    success_of(installation.client("connect"));

    installation.only_service();
}

fn a_restart_replaces_the_service_and_starts_one_that_does_not_run() {
    let installation = Installation::new();
    success_of(installation.client("restart"));
    let first = installation.only_service();

    success_of(installation.client("restart"));

    assert_ne!(installation.only_service(), first);
}
