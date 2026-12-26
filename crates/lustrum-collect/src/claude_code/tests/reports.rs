use lustrum_model::{SkipReason, Skipped};

use super::{fixtures::*, *};

fn unknown(line: &str) -> Vec<UnknownType> {
    let parsed = parse_any(Main, &[line]);
    assert!(parsed.report.malformed_lines.is_empty(), "{line}");
    parsed.report.unknown_types.into_keys().collect()
}

#[test]
fn a_malformed_line_is_reported_and_later_ones_are_read() {
    let reply = Main.reply(1, "msg_1", &text());
    let lines = [
        reply[..reply.len() / 2].to_owned(),
        format!("\0\0\0\0{reply}"),
        "[]".to_owned(),
        "{}".to_owned(),
        reply,
    ];

    let parsed = parse_any(Main, &lines);

    let expected = [
        RecordError::CutOff,
        RecordError::InvalidJson,
        RecordError::UnexpectedValue,
        RecordError::MissingValue,
    ];
    let expected: Vec<_> = (0..)
        .zip(expected)
        .map(|(index, error)| MalformedLine {
            position: position(&lines, index),
            error,
        })
        .collect();
    assert_eq!(parsed.report.malformed_lines, expected);
    assert_eq!(parsed.batch.messages.len(), 1);
}

#[test]
fn a_malformed_line_describes_nothing_but_its_session() {
    let without_an_id = Main
        .shell_result(2, "p2", "toolu_1")
        .but(r#""tool_use_id":"toolu_1","#, "");

    let parsed = parse_any(
        Main,
        &[Main.prompt(1, "p1"), without_an_id, Main.reply(3, "msg_1", &text())],
    );

    assert_eq!(parsed.batch.messages[0].turn.as_deref(), Some("p1"));
    assert!(parsed.batch.tool_results.is_empty());
}

#[test]
fn blank_lines_are_not_malformed() {
    let lines = ["", "\r\n", " \n"].map(str::to_owned);

    assert_eq!(parse(Main, &lines).batch, parse(Main, &[]).batch);
}

#[test]
fn line_endings_make_no_difference() {
    let line = Main.reply(1, "msg_1", &text());

    let plain = parse(Main, std::slice::from_ref(&line));
    for ending in ["\n", "\r\n"] {
        assert_eq!(parse(Main, &[format!("{line}{ending}")]), plain);
    }
}

#[test]
fn unused_records_are_skipped_whatever_they_hold() {
    let lines = unused(1);
    let strange: Vec<_> = lines
        .iter()
        .map(|line| {
            let fields = line.strip_prefix('{').unwrap();
            format!(r#"{{"durationMs":"long","modelUsage":[],"promptId":7,"toolUseId":[],{fields}"#)
        })
        .collect();

    for lines in [lines, strange] {
        let batch = parse(Main, &lines).batch;
        assert!(batch.messages.is_empty() && batch.turns.is_empty() && batch.compactions.is_empty());
        assert_eq!(batch.sessions[0].title, None);
    }
}

#[test]
fn types_never_seen_before_are_counted_by_name() {
    let line = r#"{"type":"fruit-basket","message":"x"}"#.to_owned();
    let system = turn_duration(1, 5).but("turn_duration", "turn_pruned");

    let parsed = parse_any(Main, &[line.clone(), system, line]);

    let expected = [
        (TypeOf::Record, "fruit-basket", 2),
        (TypeOf::SystemRecord, "turn_pruned", 1),
    ];
    let expected = expected.map(|(of, name, count)| {
        let name = Some(name.to_owned());
        (UnknownType { of, name }, count)
    });
    assert_eq!(parsed.report.unknown_types, expected.into());
    assert!(parsed.report.malformed_lines.is_empty());
}

#[test]
fn what_is_skipped_is_described_by_its_reason_and_positions() {
    let unknown = r#"{"type":"fruit-basket","message":"x"}"#.to_owned();
    let nameless = format!(r#"{{"type":"{CONTENT}"}}"#);
    let malformed = format!("{CONTENT} is no JSON");
    let lines = [unknown.clone(), malformed.clone(), nameless, unknown, malformed];

    let parsed = parse_any(Main, &lines);

    let record = |name: Option<&str>| SkipReason::UnknownType {
        of: "record".to_owned(),
        name: name.map(str::to_owned),
    };
    let error = "invalid_json".to_owned();
    let expected = [
        (record(Some("fruit-basket")), vec![0, 3]),
        (SkipReason::Malformed { error }, vec![1, 4]),
        (record(None), vec![2]),
    ];
    let expected = expected.map(|(reason, indices)| Skipped {
        reason,
        positions: indices.into_iter().map(|index| position(&lines, index)).collect(),
    });
    assert_eq!(parsed.batch.skipped, expected);
}

#[test]
fn an_unknown_kind_of_usage_is_reported_and_not_counted() {
    let usage = advised_usage().but("advisor_message", "gardener_message");

    let parsed = parse_any(Main, &[Main.reply_with(1, "msg_1", &text(), &usage)]);

    assert_eq!(parsed.batch.messages[0].model_calls.len(), 2);
    let kind = UnknownType {
        of: TypeOf::UsageEntry,
        name: Some("gardener_message".to_owned()),
    };
    assert_eq!(parsed.report.unknown_types, [(kind, 1)].into());
}

#[test]
fn a_name_that_may_be_content_is_left_out() {
    for name in [
        "Fruit",
        "two words",
        "pin-1234",
        "a-b-c-d-e",
        "trailing-",
        "pêche",
        "averyveryveryveryveryveryveryverylongword",
    ] {
        let line = format!(r#"{{"type":"{name}"}}"#);
        let nameless = UnknownType {
            of: TypeOf::Record,
            name: None,
        };
        assert_eq!(unknown(&line), [nameless], "{name}");
    }
}

#[test]
fn a_system_record_without_a_subtype_is_unknown() {
    let nameless = UnknownType {
        of: TypeOf::SystemRecord,
        name: None,
    };

    assert_eq!(unknown(r#"{"type":"system"}"#), [nameless]);
}
