use std::{
    env,
    process::Command,
    thread,
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(30);

/// Anywhere else, this would change what somebody's computer starts.
pub fn assert_is_a_ci_machine() {
    let is = |name: &str, value: &str| env::var(name).is_ok_and(|found| found == value);
    assert!(
        is("GITHUB_ACTIONS", "true") && is("RUNNER_ENVIRONMENT", "github-hosted"),
        "this changes the real login start, so it only runs on a machine that GitHub hosts"
    );
}

#[track_caller]
pub fn eventually(what: &str, happens: impl Fn() -> bool) {
    let started = Instant::now();
    while !happens() {
        assert!(started.elapsed() < PATIENCE, "still waiting: {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[track_caller]
pub fn output_of(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}
