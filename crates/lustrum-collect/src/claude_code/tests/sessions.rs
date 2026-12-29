use lustrum_model::{Compaction, RecordedTotal, RecordedUsage, Session};

use super::{fixtures::*, *};

fn only_session(writer: Writer, lines: &[String]) -> Session {
    let parsed = parse(writer, lines);
    assert_eq!(parsed.batch.sessions.len(), 1);
    parsed.batch.sessions.into_iter().next().unwrap()
}

#[test]
fn a_session_keeps_its_first_directory_and_its_last_title_and_version() {
    let moved = Main
        .reply(3, "msg_1", &text())
        .but(r"C:\\dev\\orchard", r"C:\\dev\\orchard\\south")
        .but(r#""entrypoint":"cli""#, r#""entrypoint":"sdk-cli""#)
        .but("9.1.4", "9.1.5");
    let lines = [
        title("Pears"),
        Main.prompt(5, "p1"),
        title("Pruning pears"),
        moved,
        cost_state(),
    ];

    assert_eq!(
        only_session(Main, &lines),
        Session {
            id: SESSION.to_owned(),
            holds_main_thread: true,
            last_position: position(&lines, 4),
            first_event_at: Some(milliseconds(3)),
            last_event_at: Some(milliseconds(5)),
            project: None,
            guessed_project: None,
            start_directory: Some(r"C:\dev\orchard".to_owned()),
            entrypoint: Some("cli".to_owned()),
            title: Some("Pruning pears".to_owned()),
            client_version: Some("9.1.5".to_owned()),
        }
    );
}

#[test]
fn a_subagent_does_not_know_where_its_session_started() {
    let session = only_session(Subagent, &[Subagent.user(1, "p1", "")]);

    assert_eq!(session.start_directory, None);
    assert!(!session.holds_main_thread);
    assert_eq!(session.last_event_at, Some(milliseconds(1)));
}

#[test]
fn a_transcript_without_records_describes_no_session() {
    assert!(parse(Main, &[]).batch.sessions.is_empty());
}

#[test]
fn a_compaction_is_kept_with_its_tokens_and_duration() {
    for writer in [Main, Subagent] {
        let parsed = parse(writer, &[writer.compaction(8)]);

        assert_eq!(
            parsed.batch.compactions,
            [Compaction {
                thread: thread(writer),
                id: uuid(8),
                occurred_at: milliseconds(8),
                triggered_by: Some("auto".to_owned()),
                tokens_before: Some(160_000),
                tokens_after: Some(9_000),
                duration_ms: Some(42_000),
            }]
        );
    }
}

#[test]
fn recorded_totals_are_kept_for_each_model() {
    let lines = [
        cost_state(),
        Main.reply(9, "msg_1", &text()),
        Main.reply(4, "msg_2", &text()),
        cost_state(),
    ];

    let totals = parse(Main, &lines).batch.recorded_totals;

    let alder = RecordedUsage {
        model: Some("claude-alder-9".to_owned()),
        web_searches: 0,
        input_tokens: 42,
        output_tokens: 740,
        thinking_tokens: Some(300),
        cache_read_tokens: 16_300,
        cache_write_tokens: 1_718,
        cache_write_5m_tokens: None,
        cache_write_1h_tokens: None,
        cost_nanodollars: Some(1_500_000_000),
    };
    let larch = RecordedUsage {
        model: Some("claude-larch-9".to_owned()),
        web_searches: 2,
        input_tokens: 6_000,
        output_tokens: 900,
        thinking_tokens: Some(0),
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cache_write_5m_tokens: Some(0),
        cache_write_1h_tokens: Some(0),
        cost_nanodollars: Some(250_000_000),
    };
    let total = |index, latest_message_at| RecordedTotal {
        session: SESSION.to_owned(),
        position: position(&lines, index),
        latest_message_at,
        starts_at: Some(1_772_445_600_000),
        usage: vec![alder.clone(), larch.clone()],
    };
    assert_eq!(totals, [total(0, None), total(3, Some(milliseconds(9)))]);
}

#[test]
fn a_recorded_total_can_name_no_model() {
    let totals = parse(Main, &[empty_cost_state()]).batch.recorded_totals;

    assert_eq!(totals[0].usage.len(), 1);
    assert_eq!(totals[0].usage[0].model, None);
    assert_eq!(totals[0].usage[0].cost_nanodollars, Some(0));
}

#[test]
fn a_recorded_total_starts_when_it_says_if_that_is_possible() {
    let start = r#""startTime":1772445600000"#;
    let starts_at = |line: String| parse(Main, &[line]).batch.recorded_totals.remove(0).starts_at;
    let with = |value: &str| cost_state().but(start, &format!(r#""startTime":{value}"#));

    assert_eq!(starts_at(with("1772445615250")), Some(milliseconds(15)));
    assert_eq!(starts_at(cost_state().but(&format!("{start},"), "")), None);
    for unknown in ["null", "0", "-1", "9000000000000000000"] {
        assert_eq!(starts_at(with(unknown)), None, "{unknown}");
    }
    for unexpected in [r#""2026-03-02T10:00:00.250Z""#, "1772445600000.5", "[]"] {
        assert_eq!(
            only_error(Main, &with(unexpected)),
            RecordError::UnexpectedValue,
            "{unexpected}"
        );
    }
}

#[test]
fn a_recorded_cost_that_lacks_a_model_counts_as_not_recorded() {
    let usage_in = |line: String| parse(Main, &[line]).batch.recorded_totals.remove(0).usage;
    let incomplete = |line: String| line.but(r#""hasUnknownModelCost":false"#, r#""hasUnknownModelCost":true"#);

    for line in [cost_state(), empty_cost_state()] {
        let mut expected = usage_in(line.clone());
        assert!(expected.iter().all(|usage| usage.cost_nanodollars.is_some()));
        for usage in &mut expected {
            usage.cost_nanodollars = None;
        }
        assert_eq!(usage_in(incomplete(line)), expected);
    }
}

#[test]
fn a_recorded_cost_must_be_one_that_can_be_stored() {
    for (cost, error) in [
        ("-0.5", RecordError::UnexpectedValue),
        ("1e10", RecordError::UnexpectedValue),
        ("\"0\"", RecordError::UnexpectedValue),
    ] {
        let line = empty_cost_state().but(r#""totalCostUSD":0"#, &format!(r#""totalCostUSD":{cost}"#));
        assert_eq!(only_error(Main, &line), error, "{cost}");
    }
    let without_totals = empty_cost_state()
        .but(r#""totalCostUSD":0,"#, "")
        .but(r#""modelUsage":{},"#, "");
    assert_eq!(only_error(Main, &without_totals), RecordError::MissingValue);
}

#[test]
fn a_count_must_be_one_that_can_be_stored() {
    let largest = i64::MAX as u64;
    for (line, field) in [
        (Main.compaction(8), r#""preTokens":160000"#),
        (Main.compaction(8), r#""durationMs":42000"#),
        (turn_duration(8, 2_000), r#""durationMs":2000"#),
        (cost_state(), r#""inputTokens":42"#),
        (cost_state(), r#""thinkingTokens":300"#),
    ] {
        let (name, _) = field.split_once(':').unwrap();
        let with = |count: u64| line.but(field, &format!("{name}:{count}"));

        parse(Main, &[Main.prompt(1, "p1"), with(largest)]);
        assert_eq!(
            only_error(Main, &with(largest + 1)),
            RecordError::UnexpectedValue,
            "{field}"
        );
    }
}

#[test]
fn a_record_without_a_usable_time_takes_that_of_the_nearest_earlier_one() {
    for time in ["", "yesterday", "1970-01-01T00:00:00.000Z", "2031-03-02T10:00:00.000Z"] {
        let lines = [
            Main.prompt(9, "p1"),
            Main.prompt(5, "p1"),
            Main.reply(7, "msg_1", &text()).but(&at(7), time),
        ];

        let message = only_message(Main, &lines);

        assert_eq!(message.occurred_at, milliseconds(5), "{time}");
        assert_eq!(only_session(Main, &lines).last_event_at, Some(milliseconds(9)));
    }
}

#[test]
fn a_time_may_be_a_little_ahead_of_this_clock() {
    let time = |hours: i64| {
        let time = jiff::Timestamp::from_millisecond(NOW + hours * 3_600_000).unwrap();
        let line = Main.reply(7, "msg_1", &text()).but(&at(7), &time.to_string());
        only_message(Main, &[Main.prompt(1, "p1"), line]).occurred_at
    };

    assert_eq!(time(24), NOW + 24 * 3_600_000);
    assert_eq!(time(25), milliseconds(1));
}

#[test]
fn a_record_that_no_time_is_known_for_is_malformed() {
    let line = Main.reply(1, "msg_1", &text()).but(&at(1), "");

    assert_eq!(only_error(Main, &line), RecordError::UnknownTime);
}
