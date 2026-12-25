use serde_json::{Value, json};

use super::{fixtures::*, *};

fn every_record(writer: Writer) -> Vec<String> {
    let mut lines = vec![
        writer.prompt(1, "p1"),
        writer.reply(2, "msg_1", &thinking()),
        writer.reply_with(3, "msg_1", &advisor_call(), &advised_usage()),
        writer.reply(4, "msg_1", &text()),
        writer.reply(5, "msg_1", &tool_use("toolu_1", "Bash", &shell_input())),
        call_started(6, "toolu_1"),
        writer.shell_result(7, "p1", "toolu_1"),
        writer.reply(8, "msg_2", &tool_use("toolu_2", "mcp__fruit__pick", &shell_input())),
        writer.failed_result(9, "p1", "toolu_2", r#""toolDenialKind":"user-rejected","#),
        writer.reply(10, "msg_3", &tool_use("toolu_3", "Agent", &shell_input())),
        writer.spawn_result(11, "p1", "toolu_3", &async_agent(OTHER_AGENT)),
        writer.reply(12, "msg_4", &tool_use("toolu_4", "Workflow", &shell_input())),
        writer.spawn_result(13, "p1", "toolu_4", &workflow("wf_1")),
        writer.reply(14, "msg_5", &tool_use("toolu_5", "Skill", &shell_input())),
        writer.spawn_result(15, "p1", "toolu_5", &forked_skill(OTHER_AGENT)),
        writer.reply(16, "msg_6", &tool_use("toolu_6", "Agent", &member_input(""))),
        writer.spawn_result(17, "p1", "toolu_6", &spawned_member("")),
        writer.compaction(18),
        turn_duration(19, 2_000),
        synthetic_reply(20),
        title("Pears"),
        cost_state(),
        format!(r#"{{"type":"fruit-basket","content":"{CONTENT}","message":"{CONTENT}"}}"#),
        format!(r#"{{"type":"{CONTENT}"}}"#),
        format!(r#"{{"type":"system","subtype":"{CONTENT}"}}"#),
    ];
    lines.extend(unused(21));
    for (second, (name, input)) in (30..).zip(described_calls()) {
        let call = tool_use(&format!("toolu_{second}"), name, &input);
        lines.push(writer.reply(second, &format!("msg_{second}"), &call));
    }
    lines
}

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
        format!(r#"{{"Subagent":"{MEMBER}"}}"#),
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
    let mut parser = Parser::new(thread(writer), state.clone(), NOW);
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
            let mut parser = Parser::new(thread(Member), State::default(), NOW);
            let result = format!("{:?}", parser.read_metadata(json.as_bytes()));
            assert!(!result.contains(MARKER) && !result.contains(MEMBER_NAME));
            assert_free_of_content(&parser.finish(), &json);
        }
    }
}
