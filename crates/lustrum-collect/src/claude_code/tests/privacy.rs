use serde_json::{Value, json};

use super::{fixtures::*, *};

/// Checks everything that a caller could store or log. The name of a team member may only be part of a thread's ID.
fn assert_free_of_content(parsed: &Parsed, line: &str) {
    let errors = parsed.report.malformed_lines.iter();
    let errors: Vec<_> = errors.map(|malformed| malformed.error.to_string()).collect();
    let returned = [
        format!("{parsed:?}"),
        serde_json::to_string(&parsed.batch).unwrap(),
        serde_json::to_string(&parsed.state).unwrap(),
        errors.concat(),
    ];
    let thread_ids = [
        format!(r#"Subagent("{MEMBER}")"#),
        format!(r#"{{"subagent":"{MEMBER}"}}"#),
    ];
    for returned in returned {
        assert!(!returned.contains(MARKER), "{line}\ngave\n{returned}");
        let beside_ids = thread_ids.iter().fold(returned, |text, id| text.replace(id, ""));
        assert!(!beside_ids.contains(MEMBER_NAME), "{line}\ngave\n{beside_ids}");
    }
}

/// The state after calls whose results name what they started.
fn after_calls(writer: Writer) -> State {
    let calls = [
        ("toolu_3", "Agent"),
        ("toolu_4", "Workflow"),
        ("toolu_5", "Skill"),
        ("toolu_6", "Agent"),
    ];
    let calls = calls.map(|(id, tool)| writer.reply(1, "msg_0", &tool_use(id, tool, "{}")));
    parse(writer, &calls).state
}

fn read_after(state: &State, writer: Writer, line: &[u8]) -> Parsed {
    let mut parser = parser(writer, state.clone());
    parser.read_line(0, line);
    parser.finish()
}

/// The state while the request that any record belongs to waits for its answer.
fn after_requests() -> State {
    let requests: Vec<_> = (1..13).map(|second| request_sent(second, "compact")).collect();
    let parsed = parse_requests(&requests);
    assert_eq!(parsed.state.sent.len(), requests.len());
    parsed.state
}

fn read_request_record(state: &State, line: &[u8]) -> Parsed {
    let mut parser = request_parser(state.clone());
    parser.read_line(0, line);
    parser.finish()
}

/// Every version of the value in which one part, at any depth, has been replaced.
fn with_one_replaced(value: &Value, replacement: &Value) -> Vec<Value> {
    let mut versions = vec![replacement.clone()];
    match value {
        Value::Object(fields) => {
            for (name, field) in fields {
                versions.extend(with_one_replaced(field, replacement).into_iter().map(|field| {
                    let mut fields = fields.clone();
                    fields.insert(name.clone(), field);
                    Value::Object(fields)
                }));
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                versions.extend(with_one_replaced(item, replacement).into_iter().map(|item| {
                    let mut items = items.clone();
                    items[index] = item;
                    Value::Array(items)
                }));
            }
        }
        _ => {}
    }
    versions
}

fn wrongly_typed() -> [Value; 4] {
    let marker = Value::from(MARKER);
    let list = Value::from(vec![marker.clone(); 60]);
    [
        json!({ "type": { "type": marker }, "text": marker, MARKER: marker }),
        json!([list]),
        json!([{ MARKER: marker }]),
        list,
    ]
}

#[test]
fn content_is_never_returned() {
    for writer in [Main, Subagent, Member] {
        let lines = every_record(writer);
        assert!(lines.iter().filter(|line| line.contains(MARKER)).count() > 20);

        let parsed = parse_any(writer, &lines);

        assert!(!parsed.batch.messages.is_empty() && !parsed.report.unknown_types.is_empty());
        assert_free_of_content(&parsed, "every record");
    }
}

#[test]
fn a_line_that_was_cut_off_gives_nothing_away() {
    let state = after_calls(Main);
    for line in every_record(Main) {
        for cut in 0..line.len() {
            let (start, end) = line.as_bytes().split_at(cut);
            assert_free_of_content(&read_after(&state, Main, start), &line);
            assert_free_of_content(&read_after(&state, Main, end), &line);
        }
    }
}

#[test]
fn a_value_of_the_wrong_type_gives_nothing_away() {
    for writer in [Main, Subagent, Member] {
        let state = after_calls(writer);
        for line in every_record(writer) {
            let record: Value = serde_json::from_str(&line).unwrap();
            for replacement in wrongly_typed() {
                for record in with_one_replaced(&record, &replacement) {
                    let line = record.to_string();
                    assert_free_of_content(&read_after(&state, writer, line.as_bytes()), &line);
                }
            }
        }
    }
}

#[test]
fn client_requests_give_nothing_away() {
    let lines = every_request_record();
    assert!(lines.iter().filter(|line| line.contains(MARKER)).count() > 8);
    let parsed = parse_requests(&lines);
    assert!(!parsed.batch.client_requests.is_empty());
    assert_free_of_content(&parsed, "every request record");

    let unknown = request_answer(5, 2, CONTENT, "req_1", &usage(1, 1, 0, 0, 0, 0));
    let untold = compaction_sent(5, &[None, Some(AGENT)]);
    let state = after_requests();
    for line in lines.iter().chain([&unknown, &untold]) {
        assert_free_of_content(&read_request_record(&state, line.as_bytes()), line);
        for cut in 0..line.len() {
            let (start, end) = line.as_bytes().split_at(cut);
            assert_free_of_content(&read_request_record(&state, start), line);
            assert_free_of_content(&read_request_record(&state, end), line);
        }
        let record: Value = serde_json::from_str(line).unwrap();
        for replacement in wrongly_typed() {
            for record in with_one_replaced(&record, &replacement) {
                let line = record.to_string();
                assert_free_of_content(&read_request_record(&state, line.as_bytes()), &line);
            }
        }
    }
}

#[test]
fn metadata_gives_nothing_away() {
    for metadata in [
        agent_metadata(),
        nested_agent_metadata(),
        workflow_metadata(),
        team_member_metadata(""),
        team_member_metadata(r#""spawnedAgentType":"general-purpose","#),
    ] {
        let record: Value = serde_json::from_str(&metadata).unwrap();
        let mut versions = vec![record.clone()];
        for replacement in wrongly_typed() {
            versions.extend(with_one_replaced(&record, &replacement));
        }
        for version in versions {
            let json = version.to_string();
            let mut parser = parser(Member, State::default());
            parser.read_metadata(json.as_bytes());
            assert_free_of_content(&parser.finish(), &json);
        }
    }
}
