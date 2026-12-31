#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod commands;
#[path = "../../../lustrum-daemon/tests/starting/fake.rs"]
mod fake;
mod findings;
#[expect(dead_code, reason = "only some of the records are needed here")]
#[path = "../../../lustrum-collect/src/claude_code/tests/fixtures.rs"]
mod fixtures;
mod installation;
#[path = "../../../lustrum-daemon/tests/support/placing.rs"]
mod placing;
mod prices;
mod registration;
mod report;
mod session;
mod skill;
mod tool;

use std::{
    env,
    ffi::OsString,
    fs,
    process::{ExitCode, Output},
    thread,
    time::Duration,
};

use commands::*;
use findings::*;
use installation::Installation;
use libtest_mimic::{Arguments, Trial};
use lustrum_protocol::{Client, ClientError, connection::ConnectError};
use prices::*;
use report::*;
use session::*;
use skill::*;
use tool::*;

const OWN_VERSION: &str = concat!("version ", env!("CARGO_PKG_VERSION"), " with protocol 8");

/// This program is also the `lustrumd` and the `systemctl` of its tests, depending on its file name.
fn main() -> ExitCode {
    let program = env::current_exe().unwrap();
    match program.file_stem().and_then(|name| name.to_str()) {
        Some(installation::SERVICE) => installation::run_service(),
        Some(registration::SYSTEMCTL) => registration::run_systemctl(),
        _ => libtest_mimic::run(&Arguments::from_args(), tests()).exit_code(),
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
    status_is_compact_text_when_it_is_piped,
    status_is_one_object_as_json,
    status_is_a_table_with_colour_in_a_terminal,
    the_guide_is_printed_without_the_service,
    the_skill_is_printed_without_the_service,
    the_skill_is_installed_updated_and_removed_in_compact_text,
    changes_to_the_skill_as_json_have_these_fields,
    a_source_that_fails_keeps_no_other_from_its_skill,
    the_skill_is_installed_with_colour_in_a_terminal,
    an_edited_skill_is_left_alone_and_that_is_an_error,
    the_skill_of_an_unknown_source_is_not_found,
    prices_are_listed_as_one_object,
    prices_are_listed_as_compact_text,
    prices_are_listed_as_tables_in_a_terminal,
    an_update_that_fails_says_why_and_what_to_do,
    an_update_waits_for_a_download_that_is_under_way,
    an_update_says_which_models_have_new_prices,
    an_update_that_finds_nothing_says_so,
    an_earlier_check_is_not_taken_for_this_one,
    an_update_fails_if_the_service_is_replaced_before_it_has_looked,
    an_update_that_cannot_name_the_models_still_succeeded,
    an_update_names_the_models_that_kept_their_price,
    an_update_that_was_under_way_is_not_asked_for_again,
    an_update_that_the_service_cannot_store_fails,
    prices_are_waited_for_while_the_service_stores_them,
    a_reindex_is_accepted_and_says_how_to_follow_it,
    an_unknown_source_is_not_found,
    arguments_that_make_no_sense_are_refused,
    a_service_that_cannot_be_reached_may_be_kept_out_by_a_sandbox,
    a_time_zone_without_a_name_is_taken_as_utc_with_a_warning,
    a_closed_output_is_no_failure,
    a_report_has_every_dimension_in_all_three_outputs,
    a_report_adds_up_what_was_used,
    a_report_as_json_has_these_fields,
    a_report_by_session_has_the_id_and_the_numbers_of_each,
    a_limit_keeps_the_sessions_with_the_highest_cost,
    a_period_and_a_filter_cut_the_numbers_of_a_session,
    rows_and_total_add_up_while_a_session_is_being_written,
    tool_calls_are_reported_without_a_cost,
    a_filter_chooses_what_is_counted,
    projects_of_one_name_all_count_and_that_is_said,
    a_folder_inside_a_project_means_it_and_that_is_said,
    a_source_that_was_removed_is_found_in_the_periods_that_it_has_data_in,
    an_unknown_project_is_not_found,
    a_report_of_nothing_says_that_nothing_matched,
    a_limit_by_day_keeps_the_latest_days,
    an_unknown_source_is_not_found_unless_something_counted,
    dates_that_cannot_be_and_an_empty_source_are_refused,
    unpriced_usage_in_rows_that_are_cut_off_is_said,
    a_tool_has_every_number_in_all_three_outputs,
    a_tool_as_json_has_these_fields,
    the_calls_of_a_tool_are_chosen_by_what_became_of_them_and_by_descriptor,
    every_tool_of_a_report_is_found_by_its_name,
    a_tool_without_calls_says_so_and_names_the_one_that_was_meant,
    a_session_has_every_number_in_all_three_outputs,
    a_session_as_json_has_these_fields,
    a_session_has_the_numbers_of_the_service,
    a_session_includes_a_call_that_was_made_just_before,
    without_an_id_the_session_is_the_one_that_this_runs_in,
    the_session_of_whoever_runs_the_tests_stays_out,
    an_unknown_session_is_not_found,
    a_limit_cuts_the_subagents_and_the_findings_of_a_session,
    a_session_with_nothing_but_a_prompt_has_no_lists,
    findings_are_listed_under_their_sessions_in_all_three_outputs,
    findings_as_json_have_these_fields,
    findings_have_the_numbers_of_the_service,
    a_session_has_the_same_findings_however_they_are_asked_for,
    a_filter_leaves_findings_out_and_an_empty_result_says_why,
    a_limit_keeps_the_findings_that_rank_first,
    what_findings_cannot_be_asked_for_has_its_exit_code,
    #[cfg(any(windows, target_os = "linux"))]
    an_output_that_cannot_be_written_is_a_failure,
    the_service_is_started_stopped_and_restarted,
    a_service_that_cannot_be_started_is_told_from_other_failures,
    #[cfg(debug_assertions)]
    a_development_build_needs_a_home,
    invalid_arguments_have_their_own_exit_code,
    enabling_registers_the_program_and_saves_the_folders_of_this_shell,
    enabling_leaves_a_service_with_the_same_folders_alone,
    enabling_restarts_a_service_with_other_folders,
    enabling_leaves_a_newer_service_alone,
    enabling_changes_nothing_if_the_entry_is_not_its_own,
    a_failed_save_undoes_a_new_registration_and_keeps_an_older_one,
    disabling_leaves_the_service_running,
    #[cfg(target_os = "linux")]
    enabling_without_systemd_succeeds_and_says_so,
    #[cfg(target_os = "linux")]
    systemd_is_told_of_every_change,
];

#[track_caller]
fn success_of(output: &Output) -> String {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors.is_empty(), "{errors}");
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[track_caller]
fn failure_of(output: &Output, code: i32) -> String {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{errors}");
    assert!(output.stdout.is_empty() && errors.starts_with("error: "), "{errors}");
    errors.into_owned()
}

#[track_caller]
fn assert_does_not_run(installation: &Installation) {
    let connection = Client::connect(&installation.state());
    assert!(matches!(
        connection,
        Err(ClientError::Connect(ConnectError::NotRunning))
    ));
}

fn the_service_is_started_stopped_and_restarted() {
    let installation = Installation::new();
    let running = format!("The service is running, {OWN_VERSION}.\n");

    assert_eq!(success_of(&installation.service("start")), running);
    assert_eq!(success_of(&installation.service("start")), running);
    assert_eq!(installation.starts(), 1);

    assert_eq!(success_of(&installation.service("stop")), "The service has stopped.\n");
    thread::sleep(Duration::from_millis(500));
    assert_does_not_run(&installation);
    assert_eq!(
        success_of(&installation.service("stop")),
        "The service wasn't running.\n"
    );
    assert_eq!(installation.starts(), 1);

    for starts in [2, 3] {
        assert_eq!(
            success_of(&installation.service("restart")),
            format!("The service has restarted, {OWN_VERSION}.\n")
        );
        assert_eq!(installation.starts(), starts);
    }
}

fn a_service_that_cannot_be_started_is_told_from_other_failures() {
    let installation = Installation::new().with_own_programs();
    fs::remove_file(installation.program(installation::SERVICE)).unwrap();

    for command in ["start", "restart", "enable", "disable"] {
        let error = failure_of(&installation.service(command), 3);
        assert!(error.contains("lustrumd isn't beside this program"), "{error}");
    }
}

#[cfg(debug_assertions)]
fn a_development_build_needs_a_home() {
    let installation = Installation::new();

    for command in ["start", "stop", "restart", "enable", "disable"] {
        let mut command = installation.command(command);
        let error = failure_of(&command.env_remove("LUSTRUM_HOME").output().unwrap(), 3);
        assert!(error.contains("LUSTRUM_HOME must be set"), "{error}");
    }

    assert_eq!(installation.registered(), None);
}

fn invalid_arguments_have_their_own_exit_code() {
    let installation = Installation::new();

    let output = installation.service("nonsense");

    assert_eq!(output.status.code(), Some(2));
    assert!(!output.stderr.is_empty() && output.stdout.is_empty());
}

fn enabling_registers_the_program_and_saves_the_folders_of_this_shell() {
    let installation = Installation::new();
    let program = installation.program(installation::SERVICE).display().to_string();

    for claude_folder in ["first", "second", "second"] {
        let claude_folder = installation.folder(claude_folder);
        let message = success_of(&installation.enable_with(&claude_folder));

        assert!(message.starts_with("Lustrum starts when you log in.\n"), "{message}");
        assert!(message.contains(&claude_folder.display().to_string()), "{message}");
        assert!(!message.contains("restarted"), "{message}");
        assert!(
            installation
                .saved_folders()
                .contains(claude_folder.file_name().unwrap().to_str().unwrap())
        );
        let registered = installation.registered().unwrap();
        assert!(registered.contains(&program), "{registered}");
    }

    assert_does_not_run(&installation);
}

fn enabling_leaves_a_service_with_the_same_folders_alone() {
    let installation = Installation::new();
    success_of(&installation.service("start"));

    let message = success_of(&installation.service("enable"));

    assert!(!message.contains("restarted"), "{message}");
    assert_eq!(installation.starts(), 1);
    assert!(installation.registered().is_some());
}

fn enabling_restarts_a_service_with_other_folders() {
    let installation = Installation::new();
    success_of(&installation.service("start"));

    let message = success_of(&installation.enable_with(&installation.folder("other")));

    assert!(message.ends_with("so it has restarted.\n"), "{message}");
    assert!(installation.saved_folders().contains("other"));
    assert_eq!(installation.starts(), 2);
    Client::connect(&installation.state()).unwrap();
}

fn enabling_leaves_a_newer_service_alone() {
    let installation = Installation::of_version("99.0.0 8");
    success_of(&installation.service("start"));
    let saved = installation.saved_folders();

    let error = failure_of(&installation.enable_with(&installation.folder("other")), 3);

    assert!(error.contains("version 99.0.0"), "{error}");
    assert_eq!(installation.saved_folders(), saved);
    assert_eq!(installation.registered(), None);
    assert_eq!(installation.starts(), 1);
    success_of(&installation.service("stop"));
}

fn enabling_changes_nothing_if_the_entry_is_not_its_own() {
    let installation = Installation::new();
    success_of(&installation.service("start"));
    let saved = installation.saved_folders();
    installation.register("orchard");
    let registered = installation.registered();

    for output in [
        installation.enable_with(&installation.folder("other")),
        installation.service("disable"),
    ] {
        let error = failure_of(&output, 1);
        assert!(error.contains("belongs to something other than Lustrum"), "{error}");
        assert_eq!(installation.registered(), registered);
        assert_eq!(installation.saved_folders(), saved);
        Client::connect(&installation.state()).unwrap();
    }
}

/// A folder of this name can't be written to `folders.toml`.
fn not_unicode() -> OsString {
    #[cfg(unix)]
    return std::os::unix::ffi::OsStringExt::from_vec(vec![0xff]);
    #[cfg(windows)]
    return std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
}

fn a_failed_save_undoes_a_new_registration_and_keeps_an_older_one() {
    let installation = Installation::new();
    let unsaveable = installation.folder("").join(not_unicode());

    let error = failure_of(&installation.enable_with(&unsaveable), 1);

    assert!(error.contains("can't be saved"), "{error}");
    assert!(error.contains("isn't registered to start"), "{error}");
    assert_eq!(installation.registered(), None);

    success_of(&installation.service("enable"));
    let (registered, saved) = (installation.registered(), installation.saved_folders());

    let error = failure_of(&installation.enable_with(&unsaveable), 1);

    assert!(error.contains("is still registered to start"), "{error}");
    assert_eq!(installation.registered(), registered);
    assert_eq!(installation.saved_folders(), saved);
}

fn disabling_leaves_the_service_running() {
    let installation = Installation::new();
    success_of(&installation.service("start"));
    success_of(&installation.service("enable"));

    let message = success_of(&installation.service("disable"));

    assert!(message.starts_with("Lustrum no longer starts"), "{message}");
    assert_eq!(installation.registered(), None);
    let message = success_of(&installation.service("disable"));
    assert!(message.contains("so nothing was changed"), "{message}");
    assert_eq!(installation.starts(), 1);
    Client::connect(&installation.state()).unwrap();
}

#[cfg(target_os = "linux")]
fn enabling_without_systemd_succeeds_and_says_so() {
    let installation = Installation::new();
    registration::remove_systemctl(installation.registry());

    let message = success_of(&installation.enable_with(&installation.folder("other")));

    assert!(message.contains("doesn't run systemd"), "{message}");
    assert!(message.contains("only starts when you use it"), "{message}");
    assert_eq!(installation.registered(), None);
    assert!(installation.saved_folders().contains("other"));
}

#[cfg(target_os = "linux")]
fn systemd_is_told_of_every_change() {
    let installation = Installation::new();
    let unit = installation.registry().join("lustrumd.service");

    success_of(&installation.service("enable"));
    success_of(&installation.service("disable"));

    let enable = format!("--user enable {}", unit.display());
    let expected = [
        enable.as_str(),
        "--user show --property=LoadState lustrumd.service",
        "--user disable --no-reload lustrumd.service",
        "--user daemon-reload",
    ];
    let told = registration::told_to_systemctl(installation.registry());
    assert_eq!(told.lines().collect::<Vec<_>>(), expected);
}
