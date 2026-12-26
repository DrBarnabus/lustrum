use lustrum_model::{Outcome, Tool, ToolCall, ToolKind, ToolResult, ToolStart};

use super::{fixtures::*, *};

fn only_result(line: String) -> ToolResult {
    let parsed = parse(Main, &[line]);
    assert_eq!(parsed.batch.tool_results.len(), 1);
    parsed.batch.tool_results.into_iter().next().unwrap()
}

fn result_bytes(content: &str) -> Option<u64> {
    only_result(Main.result(1, "p1", "toolu_1", content, "")).result_bytes
}

#[test]
fn a_tool_call_starts_when_its_record_was_written() {
    let input = shell_input();
    let lines = [
        Main.reply(1, "msg_1", &thinking()),
        Main.reply(2, "msg_1", &tool_use("toolu_1", "Bash", &input)),
        Main.reply(
            3,
            "msg_1",
            &tool_use("toolu_2", "mcp__fruit_bowl__pick__pear", "{ \"n\": 1 }"),
        ),
        Main.reply(4, "msg_1", &tool_use("toolu_1", "Bash", "{}")),
    ];

    let message = only_message(Main, &lines);

    let shell = ToolCall {
        id: "toolu_1".to_owned(),
        position: position(&lines, 1),
        called_at: milliseconds(2),
        tool: Tool {
            name: "Bash".to_owned(),
            kind: ToolKind::Shell,
            mcp_server: None,
        },
        descriptor: Some("Bash".to_owned()),
        input_bytes: Some(input.len() as u64),
    };
    let mcp = ToolCall {
        id: "toolu_2".to_owned(),
        position: position(&lines, 2),
        called_at: milliseconds(3),
        tool: Tool {
            name: "mcp__fruit_bowl__pick__pear".to_owned(),
            kind: ToolKind::Mcp,
            mcp_server: Some("fruit_bowl".to_owned()),
        },
        descriptor: None,
        input_bytes: Some(10),
    };
    assert_eq!(message.tool_calls, [shell, mcp]);
}

#[test]
fn a_later_record_only_fills_in_what_is_missing_from_a_tool_call() {
    let without_input = tool_use("toolu_1", "Bash", "{}").but(r#""input":{},"#, "");
    let lines = [
        Main.reply(1, "msg_1", &without_input),
        Main.reply(2, "msg_1", &tool_use("toolu_1", "Bash", r#"{"n":1}"#)),
        Main.reply(3, "msg_1", &tool_use("toolu_1", "Bash", r#"{"command":"cargo build"}"#)),
        Main.reply(4, "msg_1", &tool_use("toolu_1", "Bash", r#"{"command":"git status"}"#)),
    ];

    let message = only_message(Main, &lines);

    assert_eq!(message.tool_calls.len(), 1);
    assert_eq!(message.tool_calls[0].input_bytes, Some(7));
    assert_eq!(message.tool_calls[0].descriptor.as_deref(), Some("cargo build"));
    assert_eq!(message.tool_calls[0].called_at, milliseconds(1));
    assert_eq!(message.tool_calls[0].position, position(&lines, 0));
}

#[test]
fn a_tool_call_without_an_id_or_name_is_malformed() {
    let line = Main.reply(1, "msg_1", &tool_use("toolu_1", "Bash", "{}"));

    for part in [r#""id":"toolu_1","#, r#""name":"Bash","#] {
        assert_eq!(only_error(Main, &line.but(part, "")), RecordError::MissingValue);
    }
}

#[test]
fn a_result_ends_a_call_that_an_earlier_batch_described() {
    let result = only_result(Main.shell_result(7, "p1", "toolu_1"));

    assert_eq!(
        result,
        ToolResult {
            tool_call: "toolu_1".to_owned(),
            ended_at: milliseconds(7),
            outcome: Outcome::Succeeded,
            result_bytes: Some("Zebra: \"do not keep\"\nthis".len() as u64),
        }
    );
}

#[test]
fn a_result_tells_how_the_call_went() {
    let outcome = |line| only_result(line).outcome;

    let without_a_flag = Main.result(1, "p1", "toolu_1", r#""""#, "");
    assert_eq!(outcome(without_a_flag), Outcome::Succeeded);

    let failed = Main.failed_result(1, "p1", "toolu_1", "");
    assert_eq!(outcome(failed), Outcome::Failed);

    let refused = Main.failed_result(1, "p1", "toolu_1", r#""toolDenialKind":"permission-rule","#);
    assert_eq!(outcome(refused), Outcome::Denied);

    let interrupted = r#""toolDenialKind":"user-rejected","toolCallEnded":"stopped_during_run","#;
    let interrupted = Main.failed_result(1, "p1", "toolu_1", interrupted);
    assert_eq!(outcome(interrupted), Outcome::Denied);
}

#[test]
fn a_result_is_as_large_as_its_text_and_encoded_data() {
    let text = r#"{"type":"text","text":"p\u00e9ar\n"}"#;
    let image = r#"{"type":"image","source":{"type":"base64","data":"iVBORw0KGgo=","media_type":"image/png"}}"#;
    let reference = r#"{"type":"tool_reference","tool_name":"PickPears"}"#;

    assert_eq!(result_bytes(r#""""#), Some(0));
    assert_eq!(result_bytes(r#""péar\n""#), Some(6));
    assert_eq!(result_bytes("[]"), Some(0));
    assert_eq!(result_bytes(&format!("[{text},{text}]")), Some(12));
    assert_eq!(result_bytes(&format!("[{text},{image}]")), Some(6 + 12));
    assert_eq!(result_bytes(&format!("[{reference}]")), Some(reference.len() as u64));
    assert_eq!(result_bytes(r#"{"a":1}"#), Some(7));
}

#[test]
fn text_that_was_cut_inside_a_character_does_no_harm() {
    assert_eq!(result_bytes(r#""pear \ud83c""#), Some(5 + 3));

    let prompt = Main.prompt(1, "p1").replace(CONTENT, r"pear \ud83c");
    let message = only_message(Main, &[prompt, Main.reply(2, "msg_1", &text())]);
    assert_eq!(message.turn.as_deref(), Some("p1"));
}

#[test]
fn a_result_without_its_call_is_malformed() {
    let line = Main
        .shell_result(1, "p1", "toolu_1")
        .but(r#""tool_use_id":"toolu_1","#, "");

    assert_eq!(only_error(Main, &line), RecordError::MissingValue);
}

#[test]
fn an_exact_start_is_the_time_the_agent_recorded() {
    let parsed = parse(Main, &[Main.prompt(1, "p1"), call_started(4, "toolu_1")]);

    assert_eq!(
        parsed.batch.tool_starts,
        [ToolStart {
            tool_call: "toolu_1".to_owned(),
            started_at: milliseconds(4),
        }]
    );
}

#[test]
fn an_exact_start_is_never_guessed() {
    let without_a_time = call_started(4, "toolu_1").but(&at(4), "");

    let parsed = parse_any(Main, &[Main.prompt(1, "p1"), without_a_time]);

    assert!(parsed.batch.tool_starts.is_empty());
    assert_eq!(parsed.report.malformed_lines[0].error, RecordError::UnknownTime);
}

#[test]
fn every_tool_has_a_kind() {
    let kinds = [
        (ToolKind::Shell, vec!["Bash", "PowerShell"]),
        (ToolKind::FileRead, vec!["Read"]),
        (ToolKind::FileEdit, vec!["Edit", "Write", "NotebookEdit"]),
        (ToolKind::Search, vec!["Grep", "Glob"]),
        (ToolKind::Web, vec!["WebFetch", "WebSearch"]),
        (ToolKind::Question, vec!["AskUserQuestion", "ExitPlanMode"]),
        (ToolKind::Subagent, vec!["Agent", "Task", "Workflow"]),
        (ToolKind::Mcp, vec!["mcp__fruit_bowl__pick"]),
        (
            ToolKind::Other,
            vec!["Skill", "Monitor", "PickPears", "mcp__fruit", "bash"],
        ),
    ];
    for (kind, names) in kinds {
        for name in names {
            let call = tool_use("toolu_1", name, "{}");
            let message = only_message(Main, &[Main.reply(1, "msg_1", &call)]);
            assert_eq!(message.tool_calls[0].tool.kind, kind, "{name}");
        }
    }
}
