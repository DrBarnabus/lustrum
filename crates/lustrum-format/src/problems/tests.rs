use lustrum_model::{
    ConfigurationProblem, ConfigurationWarning, FirstOf, Measure, Place, PriceCheckProblem, PricesProblem, SessionKey,
    Unreadable, WaitingConfiguration,
};

use super::{
    healthy::{AT, healthy},
    *,
};

fn said(status: &ServiceStatus) -> Vec<(ProblemKind, String)> {
    let problems = problems(
        status,
        |_| true,
        2,
        |at| if at == AT { "16:20" } else { "16:21" }.to_owned(),
    );
    problems
        .into_iter()
        .map(|Problem { kind, what, next_step }| (kind, format!("{what} | {next_step}")))
        .collect()
}

#[track_caller]
fn assert_says(change: impl FnOnce(&mut ServiceStatus), kind: ProblemKind, text: &str) {
    let mut status = healthy();
    change(&mut status);
    assert_eq!(said(&status), [(kind, text.to_owned())]);
}

fn first_of<T>(items: Vec<T>) -> FirstOf<T> {
    FirstOf::new(items.into_iter())
}

fn defect(session: &str, measure: Measure) -> Defect {
    Defect {
        session: SessionKey {
            agent_type: "claude-code".to_owned(),
            id: session.to_owned(),
        },
        model: None,
        measure,
        computed: 12,
        recorded: 10,
    }
}

fn unreadable_files(errors: &[UnreadableError]) -> FirstOf<Unreadable> {
    let files = errors.iter().enumerate().map(|(number, &error)| Unreadable {
        path: format!("projects/orchard/{number}.jsonl"),
        error,
    });
    first_of(files.collect())
}

fn mistake(kind: ConfigurationProblemKind, message: &str) -> ConfigurationProblem {
    ConfigurationProblem {
        since: AT,
        kind,
        place: Some(Place { line: 14, column: 7 }),
        message: message.to_owned(),
    }
}

#[test]
fn nothing_is_wrong_with_a_healthy_service() {
    assert_eq!(said(&healthy()), []);
}

#[test]
fn what_keeps_anything_from_being_stored_says_what_to_do() {
    for (reason, text) in [
        (
            StoringFailureReason::DiskFull,
            "Nothing can be stored since 16:20, because the disk is full | Free some space. It is tried again.",
        ),
        (
            StoringFailureReason::DatabaseLocked,
            "Nothing can be stored since 16:20, because another program is using the database | Close it. It is tried \
             again.",
        ),
        (
            StoringFailureReason::Other,
            "Nothing can be stored since 16:20 | The logs, beside the database, say why. It is tried again.",
        ),
    ] {
        let failure = StoringFailure { since: AT, reason };
        assert_says(
            |status| status.storing_failure = Some(failure),
            ProblemKind::NotStored,
            text,
        );
    }
}

#[test]
fn a_source_is_named_with_what_is_wrong_with_it() {
    assert_says(
        |status| status.sources[0].state = Some(SourceState::Offline),
        ProblemKind::SourceOffline,
        "default is out of reach | Check that its folder can be reached. Lustrum tries again every minute, and keeps \
         what it has read.",
    );
    assert_says(
        |status| status.sources[0].has_sessions_folder = Some(false),
        ProblemKind::SourceWithoutSessions,
        "default has no sessions yet | If it isn't new, check its path.",
    );
}

#[test]
fn files_that_cannot_be_read_say_why_if_they_all_have_the_same_reason() {
    use UnreadableError::{Busy, PermissionDenied};

    for (errors, text) in [
        (
            &[Busy, Busy, Busy][..],
            "3 files of default can't be read | Another program is using them. They are tried again.",
        ),
        (
            &[PermissionDenied],
            "1 file of default can't be read | Check that you may read it. It is tried again.",
        ),
        (
            &[Busy, PermissionDenied],
            "2 files of default can't be read | `lustrum status` says why. They are tried again.",
        ),
    ] {
        assert_says(
            |status| status.sources[0].unreadable = unreadable_files(errors),
            ProblemKind::UnreadableFiles,
            text,
        );
    }
}

#[test]
fn a_mistake_in_the_configuration_says_where_and_what_it_is() {
    for (kind, message, text) in [
        (
            ConfigurationProblemKind::Syntax,
            "config.toml can't be understood at line 14, column 7: extra `=`, expected nothing",
            "config.toml has a mistake in line 14 | At column 7: extra `=`, expected nothing. Since 16:20, the last \
             version without one is in use.",
        ),
        (
            ConfigurationProblemKind::InvalidSource,
            "the path of the source \"shed\" must be absolute, or start with ~/",
            "The path of the source \"shed\" must be absolute, or start with ~/ | Correct it. Since 16:20, the last \
             version without a mistake is in use.",
        ),
    ] {
        assert_says(
            |status| status.configuration.problem = Some(mistake(kind, message)),
            ProblemKind::Configuration,
            text,
        );
    }
}

#[test]
fn a_configuration_that_is_not_in_use_yet_says_when_it_will_be() {
    let waiting = |reason, takes_effect_at| {
        Some(WaitingConfiguration {
            since: AT,
            reason,
            takes_effect_at,
            message: "not shown".to_owned(),
        })
    };
    assert_says(
        |status| status.configuration.waiting = waiting(WaitingReason::NamesNoSource, Some(AT + 60_000)),
        ProblemKind::Configuration,
        "config.toml names no source any more | The sources from before are followed until 16:21. Then your own Claude \
         Code folder is collected instead.",
    );
    assert_says(
        |status| status.configuration.waiting = waiting(WaitingReason::TakingUp, None),
        ProblemKind::ConfigurationTakenUp,
        "The changed configuration is being taken up | That takes a few seconds.",
    );
}

fn warnings(kinds: &[ConfigurationWarningKind]) -> FirstOf<ConfigurationWarning> {
    let warnings = kinds.iter().enumerate().map(|(number, &kind)| ConfigurationWarning {
        kind,
        place: None,
        message: format!("warning {number}"),
    });
    first_of(warnings.collect())
}

#[test]
fn warnings_about_the_configuration_beyond_the_limit_are_counted() {
    use ConfigurationWarningKind::UnknownKey;

    let mut status = healthy();
    for (count, expected) in [
        (2, None),
        (3, Some("There is 1 more warning about config.toml")),
        (4, Some("There are 2 more warnings about config.toml")),
    ] {
        status.configuration.warnings = warnings(&vec![UnknownKey; count]);
        let mut texts = said(&status).into_iter().map(|(_, text)| text);
        assert_eq!(texts.next().unwrap(), "Warning 0 | Correct it or take it out.");
        assert_eq!(texts.next().unwrap(), "Warning 1 | Correct it or take it out.");
        let expected = expected.map(|what| format!("{what} | `lustrum status --limit 100` shows up to 100."));
        assert_eq!(texts.next(), expected);
    }

    status.configuration.warnings = warnings(&[UnknownKey; 130]);
    let all = problems(&status, |_| true, 200, |_| String::new());
    let last = all.last().unwrap();
    assert_eq!(all.len(), FirstOf::<()>::MOST + 1);
    assert_eq!(last.what, "There are 30 more warnings about config.toml");
    assert!(!last.next_step.contains("--limit"), "{last:?}");
}

#[test]
fn what_is_not_wanted_is_not_counted_either() {
    use ConfigurationWarningKind::{HiddenPrices, UnknownKey, UnknownRates};

    let wanted = |status: &ServiceStatus| {
        let problems = problems(status, |kind| kind != ProblemKind::PriceOverride, 2, |_| String::new());
        problems.into_iter().map(|problem| problem.what).collect::<Vec<_>>()
    };
    let mut status = healthy();

    status.configuration.warnings = warnings(&[HiddenPrices; 130]);
    assert_eq!(wanted(&status), Vec::<String>::new());

    status.configuration.warnings = warnings(&[HiddenPrices, UnknownRates, UnknownRates, UnknownKey]);
    assert_eq!(wanted(&status), ["Warning 3"]);
}

#[test]
fn prices_that_could_not_be_updated_need_nothing_to_be_done() {
    let failed = PricesProblem {
        at: AT,
        kind: PriceCheckProblem::TimedOut,
        message: "the download of LiteLLM's price list took too long".to_owned(),
    };
    assert_says(
        |status| status.prices.problem = Some(failed),
        ProblemKind::NewPrices,
        "New prices couldn't be downloaded | The download of LiteLLM's price list took too long. The last attempt was \
         at 16:20. The earlier ones stay in use. Nothing to do.",
    );
    assert_says(
        |status| status.prices.skipped_models = first_of(vec!["claude-a".to_owned()]),
        ProblemKind::NewPrices,
        "The new price of 1 model can't be right | It keeps the earlier one: claude-a. Nothing to do.",
    );
    let many = ["claude-a", "claude-b", "claude-c", "claude-d"].map(str::to_owned);
    assert_says(
        |status| status.prices.skipped_models = first_of(many.to_vec()),
        ProblemKind::NewPrices,
        "The new price of 4 models can't be right | They keep the earlier one: claude-a, claude-b and 2 more. Nothing \
         to do.",
    );
}

#[test]
fn a_session_that_counts_too_much_of_several_things_is_one_session() {
    for (defects, text) in [
        (
            vec![defect("one", Measure::Input), defect("one", Measure::Output)],
            "1 session counts more than it recorded | Please report it, with what `lustrum status` prints.",
        ),
        (
            vec![defect("one", Measure::Input), defect("two", Measure::Input)],
            "2 sessions count more than they recorded | Please report it, with what `lustrum status` prints.",
        ),
    ] {
        assert_says(
            |status| status.defects = Some(first_of(defects)),
            ProblemKind::CountsTooMuch,
            text,
        );
    }
}

#[test]
fn what_matters_most_comes_first() {
    let mut status = healthy();
    status.prices.is_paused = true;
    status.sources[0].state = Some(SourceState::Offline);
    status.storing_failure = Some(StoringFailure {
        since: AT,
        reason: StoringFailureReason::DiskFull,
    });

    let kinds: Vec<_> = said(&status).into_iter().map(|(kind, _)| kind).collect();

    assert_eq!(
        kinds,
        [
            ProblemKind::NotStored,
            ProblemKind::SourceOffline,
            ProblemKind::PricesPaused
        ]
    );
}
