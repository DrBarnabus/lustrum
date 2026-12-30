use lustrum_model::{StartedBy, Turn, TurnSpan};

use super::{fixtures::*, *};

fn turn(writer: Writer, id: &str, second: u32, started_by: Option<StartedBy>) -> Turn {
    Turn {
        thread: thread(writer),
        id: id.to_owned(),
        started_at: Some(milliseconds(second)),
        started_by,
    }
}

fn turns_of_messages(parsed: &Parsed) -> Vec<(&str, Option<&str>)> {
    let messages = parsed.batch.messages.iter();
    messages
        .map(|message| (message.id.as_str(), message.turn.as_deref()))
        .collect()
}

#[test]
fn a_new_prompt_id_starts_a_turn_in_the_main_thread() {
    let lines = [
        Main.prompt(1, "p1"),
        Main.reply(2, "msg_1", &tool_use("toolu_1", "Bash", "{}")),
        Main.shell_result(3, "p1", "toolu_1"),
        Main.reply(4, "msg_2", &tool_use("toolu_2", "Bash", "{}")),
        Main.shell_result(5, "p2", "toolu_2"),
        Main.reply(6, "msg_3", &text()),
    ];

    let parsed = parse(Main, &lines);

    assert_eq!(
        parsed.batch.turns,
        [turn(Main, "p1", 1, Some(StartedBy::Person)), turn(Main, "p2", 5, None)]
    );
    assert_eq!(
        turns_of_messages(&parsed),
        [("msg_1", Some("p1")), ("msg_2", Some("p1")), ("msg_3", Some("p2"))]
    );
}

#[test]
fn a_record_without_a_prompt_id_changes_nothing_in_the_main_thread() {
    let nameless = Main.prompt(3, "p2").but(r#""promptId":"p2","#, "");
    let lines = [
        nameless.clone(),
        Main.reply(2, "msg_0", &text()),
        Main.user(3, "p1", ""),
        nameless,
        Main.reply(4, "msg_1", &text()),
    ];

    let parsed = parse(Main, &lines);

    assert_eq!(parsed.batch.turns, [turn(Main, "p1", 3, None)]);
    assert_eq!(turns_of_messages(&parsed), [("msg_0", None), ("msg_1", Some("p1"))]);
}

#[test]
fn a_prompt_that_never_gets_a_reply_leaves_no_turn() {
    let lines = [
        Main.prompt(1, "p1"),
        turn_duration(2, 900),
        Main.prompt(3, "p2"),
        Main.reply(4, "msg_1", &text()),
        Main.prompt(5, "p3"),
    ];

    let parsed = parse(Main, &lines);

    assert_eq!(parsed.batch.turns, [turn(Main, "p2", 3, Some(StartedBy::Person))]);
    assert!(parsed.batch.turn_spans.is_empty());
}

#[test]
fn every_duration_belongs_to_the_turn_it_was_recorded_in() {
    let lines = [
        Main.prompt(1, "p1"),
        Main.reply(2, "msg_1", &text()),
        turn_duration(3, 2_000),
        turn_duration(9, 40_000),
    ];

    let parsed = parse(Main, &lines);

    let span = |second, duration_ms| TurnSpan {
        thread: thread(Main),
        turn: "p1".to_owned(),
        id: uuid(second),
        ended_at: milliseconds(second),
        duration_ms,
    };
    assert_eq!(parsed.batch.turn_spans, [span(3, 2_000), span(9, 40_000)]);
}

#[test]
fn a_duration_must_be_a_number_that_can_be_stored() {
    let line = turn_duration(1, 2_000);

    for (value, error) in [
        ("-1", RecordError::UnexpectedValue),
        ("\"2000\"", RecordError::UnexpectedValue),
        ("9223372036854775808", RecordError::UnexpectedValue),
        ("null", RecordError::MissingValue),
    ] {
        let line = line.but(r#""durationMs":2000"#, &format!(r#""durationMs":{value}"#));
        assert_eq!(only_error(Main, &line), error, "{value}");
    }
}

#[test]
fn what_started_a_turn_is_the_first_known_value() {
    let started_by = |fields: &str| {
        let lines = [Main.user(1, "p1", fields), Main.reply(2, "msg_1", &text())];
        parse(Main, &lines).batch.turns[0].started_by
    };
    for (fields, expected) in [
        (
            r#""origin":{"kind":"human"},"promptSource":"sdk","turnOrigin":"human","#,
            Some(StartedBy::Person),
        ),
        (r#""promptSource":"queued","#, Some(StartedBy::Person)),
        (r#""promptSource":"typed","#, Some(StartedBy::Person)),
        (r#""promptSource":"sdk","turnOrigin":"sdk","#, Some(StartedBy::Sdk)),
        (
            r#""origin":{"kind":"task-notification"},"promptSource":"system","turnOrigin":"task_notification","#,
            Some(StartedBy::Task),
        ),
        (
            r#""origin":{"kind":"task-notification"},"promptSource":"system","#,
            Some(StartedBy::Task),
        ),
        (
            r#""origin":{"kind":"peer","name":"x"},"promptSource":"system","turnOrigin":"peer","#,
            Some(StartedBy::Agent),
        ),
        (r#""origin":{"kind":"coordinator"},"#, Some(StartedBy::Agent)),
        (
            r#""promptSource":"system","turnOrigin":"scheduled","#,
            Some(StartedBy::Schedule),
        ),
        (
            r#""promptSource":"system","turnOrigin":"system","#,
            Some(StartedBy::Client),
        ),
        (
            r#""origin":{"kind":"human"},"turnOrigin":"moonlight","#,
            Some(StartedBy::Person),
        ),
        (r#""turnOrigin":"moonlight","#, None),
        ("", None),
    ] {
        assert_eq!(started_by(fields), expected, "{fields}");
    }
}

#[test]
fn a_prompt_is_known_before_its_first_reply_and_nothing_else_is_taken_for_one() {
    let done = [
        Main.prompt(1, "p1"),
        Main.reply(2, "msg_1", &text())
            .but(r#""stop_reason":"tool_use""#, r#""stop_reason":"end_turn""#),
    ];
    let prompted_at = |writer, record: &String| {
        let parsed = parse(writer, &[&done[..], std::slice::from_ref(record)].concat());
        assert_eq!(parsed.finished_at, Some(milliseconds(2)));
        assert_eq!(parsed.batch.turns.len(), 1);
        parsed.prompted_at
    };
    let notice = r#""origin":{"kind":"task-notification"},"promptSource":"system","turnOrigin":"task_notification","#;
    let without_an_origin = Main.user(3, "p1", "");
    for prompt in [
        Main.prompt(3, "p2"),
        Main.user(3, "p2", notice),
        Main.user(3, "p1", notice),
        without_an_origin,
    ] {
        assert_eq!(prompted_at(Main, &prompt), Some(milliseconds(3)), "{prompt}");
    }
    let with = |fields: &str| Main.user(3, "p2", &format!("{fields}{notice}"));
    let others = [
        Main.shell_result(3, "p2", "toolu_1"),
        with(r#""isVisibleInTranscriptOnly":true,"isCompactSummary":true,"#),
        with(r#""isMeta":true,"turnCompanion":true,"#),
        with(r#""isMeta":true,"rowSource":"harness","#),
    ];
    for other in others.into_iter().chain(unused(3)) {
        assert_eq!(prompted_at(Main, &other), Some(milliseconds(1)), "{other}");
    }
    assert_eq!(parse(Subagent, &[Subagent.prompt(1, "p1")]).prompted_at, None);
}

#[test]
fn records_before_the_first_reply_can_name_what_started_the_turn() {
    let from_a_peer = Main.user(4, "p1", r#""origin":{"kind":"peer"},"turnOrigin":"peer","#);
    let unnamed = Main.user(1, "p1", "");

    let named_in_time = [
        unnamed.clone(),
        Main.prompt(2, "p1"),
        from_a_peer.clone(),
        Main.reply(5, "msg_1", &text()),
    ];
    let parsed = parse(Main, &named_in_time);
    assert_eq!(parsed.batch.turns, [turn(Main, "p1", 1, Some(StartedBy::Person))]);

    let named_too_late = [
        unnamed,
        Main.reply(2, "msg_1", &text()),
        from_a_peer,
        Main.reply(5, "msg_2", &text()),
    ];
    let parsed = parse(Main, &named_too_late);
    assert_eq!(parsed.batch.turns, [turn(Main, "p1", 1, None)]);
}

#[test]
fn the_first_record_starts_a_turn_in_a_subagent() {
    let lines = [
        Subagent.user(1, "p1", r#""rowSource":"recorded","#),
        Subagent.user(2, "p1", r#""rowSource":"recorded","#),
        Subagent.reply(3, "msg_1", &text()),
    ];
    let parsed = parse(Subagent, &lines);
    assert_eq!(
        parsed.batch.turns,
        [turn(Subagent, &uuid(1), 1, Some(StartedBy::Agent))]
    );
    assert_eq!(parsed.batch.messages[0].turn, Some(uuid(1)));

    let parsed = parse(Subagent, &lines[2..]);
    assert_eq!(
        parsed.batch.turns,
        [turn(Subagent, &uuid(3), 3, Some(StartedBy::Agent))]
    );
}

#[test]
fn new_work_after_a_reply_starts_a_turn_in_a_subagent() {
    let first = [Subagent.user(1, "p1", ""), Subagent.reply(2, "msg_1", &text())];
    let ids_after = |record: String| {
        let lines = [&first[..], &[record, Subagent.reply(9, "msg_2", &text())]].concat();
        let turns = parse(Subagent, &lines).batch.turns;
        turns.into_iter().map(|turn| turn.id).collect::<Vec<_>>()
    };

    let coordinator = Subagent.user(3, "p1", r#""isMeta":true,"origin":{"kind":"coordinator"},"#);
    assert_eq!(ids_after(coordinator), [uuid(1), uuid(3)]);
    let companion_flag_off = Subagent.user(3, "p1", r#""turnCompanion":false,"rowSource":"recorded","#);
    assert_eq!(ids_after(companion_flag_off), [uuid(1), uuid(3)]);

    for same_work in [
        Subagent.shell_result(3, "p2", "toolu_1"),
        Subagent.user(3, "p2", r#""isVisibleInTranscriptOnly":true,"isCompactSummary":true,"#),
        Subagent.user(3, "p2", r#""isMeta":true,"turnCompanion":true,"#),
        Subagent.user(3, "p2", r#""isMeta":true,"rowSource":"harness","#),
        Subagent.result(3, "p2", "toolu_1", r#""done""#, "").but(
            r#"content":"done"}]"#,
            r#"content":"done"},{"type":"text","text":"x"}]"#,
        ),
    ] {
        assert_eq!(ids_after(same_work.clone()), [uuid(1)], "{same_work}");
    }
}

#[test]
fn a_turn_of_a_subagent_keeps_what_its_records_name() {
    let notified = r#""isMeta":true,"rowSource":"recorded","origin":{"kind":"task-notification"},"#;
    let lines = [
        Subagent.user(1, "p1", ""),
        Subagent.reply(2, "msg_1", &text()),
        Subagent.user(3, "p1", notified),
        Subagent.reply(4, "msg_2", &text()),
    ];

    let parsed = parse(Subagent, &lines);

    assert_eq!(
        parsed.batch.turns,
        [
            turn(Subagent, &uuid(1), 1, Some(StartedBy::Agent)),
            turn(Subagent, &uuid(3), 3, Some(StartedBy::Task)),
        ]
    );
}

#[test]
fn a_record_that_cannot_name_the_turn_it_starts_is_malformed() {
    let without_an_id = format!(r#""uuid":"{}","#, uuid(1));

    let user = Subagent.user(1, "p1", "").but(&without_an_id, "");
    let reply = Subagent.reply(1, "msg_1", &text()).but(&without_an_id, "");

    assert_eq!(only_error(Subagent, &user), RecordError::MissingValue);
    assert_eq!(only_error(Subagent, &reply), RecordError::MissingValue);
}
