use std::fs;

use serde_json::{Value, json};

use crate::{
    commands::shown_in_a_terminal,
    failure_of,
    fixtures::{self, Main, Subagent},
    installation::Installation,
    report::{at, made_up, moved, run, usual, wait_for_the_import},
    success_of,
};

const SECOND_SESSION: &str = "5e550000-0000-4000-8000-000000000002";

fn bash(id: &str, command: &str) -> String {
    let input = format!(r#"{{"command":"{command}","description":"made up"}}"#);
    fixtures::tool_use(id, "Bash", &input)
}

/// Eight calls of `Bash`, two of which have an exact start:
///
/// | | descriptor | time | |
/// |---|---|---|---|
/// | 1 | cargo build | 40s, exactly | a result of 120,000 bytes, where the others have 25 |
/// | 2 | cargo build | 30s | fails |
/// | 3 | not known | 10s | |
/// | 4 | git status | 1s, exactly | |
/// | 5 | not known | | is denied |
/// | 6 | git status | | doesn't finish |
/// | 7 | git status | 2s | of a subagent |
/// | 8 | git status | 4s | in a second session two days later, on another branch |
///
/// Beside them are two of `Read`, of 3s and, without a path, a failed one of 1s, and one of 5s to an MCP server.
fn installation() -> Installation {
    let installation = Installation::collecting();
    let claude = installation.folder("claude");
    let write = |path: String, records: &[String]| {
        let path = claude.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, records.join("\n") + "\n").unwrap();
    };
    let first = |record: String| moved(&record, fixtures::SESSION, &made_up("orchard"), "main", "2026-03-02");
    let unknown = |id| fixtures::tool_use(id, "Bash", &fixtures::shell_input());
    let read = |id, input| fixtures::tool_use(id, "Read", input);
    let large = Main
        .shell_result(42, "p1", "toolu_1")
        .replace(fixtures::CONTENT, &"p".repeat(120_000));

    write(
        format!("projects/orchard/{}.jsonl", fixtures::SESSION),
        &[
            Main.prompt(0, "p1"),
            Main.reply_with(1, "msg_1", &bash("toolu_1", "cargo build"), &usual()),
            fixtures::call_started(2, "toolu_1"),
            large,
            Main.reply_with(50, "msg_2", &bash("toolu_2", "cargo build --release"), &usual()),
            Main.failed_result(80, "p1", "toolu_2", ""),
            Main.reply_with(90, "msg_3", &unknown("toolu_3"), &usual()),
            Main.shell_result(100, "p1", "toolu_3"),
            Main.reply_with(110, "msg_4", &bash("toolu_4", "git status"), &usual()),
            fixtures::call_started(111, "toolu_4"),
            Main.shell_result(112, "p1", "toolu_4"),
            Main.reply_with(120, "msg_5", &unknown("toolu_5"), &usual()),
            Main.failed_result(125, "p1", "toolu_5", r#""toolDenialKind":"user-rejected","#),
            Main.reply_with(
                130,
                "msg_6",
                &read("toolu_9", r#"{"file_path":"/srv/orchard/pears.rs"}"#),
                &usual(),
            ),
            Main.shell_result(133, "p1", "toolu_9"),
            Main.reply_with(140, "msg_7", &read("toolu_10", "{}"), &usual()),
            Main.failed_result(141, "p1", "toolu_10", ""),
            Main.reply_with(
                150,
                "msg_8",
                &fixtures::tool_use("toolu_11", "mcp__fruit__pick", "{}"),
                &usual(),
            ),
            Main.shell_result(155, "p1", "toolu_11"),
            Main.reply_with(160, "msg_9", &bash("toolu_6", "git status"), &usual()),
        ]
        .map(first),
    );
    let agent = format!(
        "projects/orchard/{}/subagents/agent-{}",
        fixtures::SESSION,
        fixtures::AGENT
    );
    write(
        format!("{agent}.jsonl"),
        &[
            Subagent.reply_with(200, "msg_10", &bash("toolu_7", "git status"), &usual()),
            Subagent.shell_result(202, "p1", "toolu_7"),
        ]
        .map(first),
    );
    write(format!("{agent}.meta.json"), &[fixtures::agent_metadata()]);
    write(
        format!("projects/orchard/{SECOND_SESSION}.jsonl"),
        &[
            Main.reply_with(300, "msg_11", &bash("toolu_8", "git status"), &usual()),
            Main.shell_result(304, "p2", "toolu_8"),
        ]
        .map(|record| moved(&record, SECOND_SESSION, &made_up("orchard"), "pears", "2026-03-04")),
    );
    let config = format!("[[source]]\nname = 'home'\npath = '{}'\n", claude.display());
    fs::write(installation.folder("config.toml"), config).unwrap();
    wait_for_the_import(&installation);
    installation
}

/// What `tool` prints for everything up to the 5th of March.
#[track_caller]
fn tool(installation: &Installation, name: &str, arguments: &[&str]) -> String {
    let period = ["tool", name, "--since", "2026-03-01", "--until", "2026-03-05"];
    success_of(&run(installation, &[&period[..], arguments].concat()))
}

#[track_caller]
fn json_tool(installation: &Installation, name: &str, arguments: &[&str]) -> Value {
    let text = tool(installation, name, &[arguments, &["--json"]].concat());
    let mut object: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(*at(&object, "/schema_version"), 2);
    object.pointer_mut("/tool").unwrap().take()
}

pub fn a_tool_has_every_number_in_all_three_outputs() {
    let installation = installation();

    let text = tool(&installation, "Bash", &[]);
    assert_eq!(
        text,
        "2026-03-01 to 2026-03-05 (UTC)\n\
         Bash: 8 calls, of which 1 failed, 1 denied and 1 unfinished\n\
         time 1m 27s*, p50 4.00s*, p95 40.0s*; of 2 exactly timed calls p50 1.00s, p95 40.0s\n\
         results 120 KB, largest 120 KB\n\
         by descriptor:\n\
         calls\tfailed\tfailure rate\tp50\tp95\ttime\tdescriptor\n\
         2\t1\t50.0%\t30.0s*\t40.0s*\t1m 10s*\tcargo build\n\
         2\t0\t0.0%\t10.0s*\t10.0s*\t10.0s*\t(not known)\n\
         4\t0\t0.0%\t2.00s*\t4.00s*\t7.00s*\tgit status\n\
         slowest, of 6 calls:\n\
         time\tsession\tthread\tat\tdescriptor\n\
         40.0s\t5e550000-0000-4000-8000-000000000001\tmain thread\t03-02 10:00\tcargo build\n\
         30.0s*\t5e550000-0000-4000-8000-000000000001\tmain thread\t03-02 10:00\tcargo build\n\
         10.0s*\t5e550000-0000-4000-8000-000000000001\tmain thread\t03-02 10:01\t(not known)\n\
         4.00s*\t5e550000-0000-4000-8000-000000000002\tmain thread\t03-04 10:05\tgit status\n\
         2.00s*\t5e550000-0000-4000-8000-000000000001\tsubagent general-purpose a0b1c2d3e4f5a6b7c\t03-02 10:03\tgit status\n\
         1.00s\t5e550000-0000-4000-8000-000000000001\tmain thread\t03-02 10:01\tgit status\n\
         * may include waiting for permission or for earlier calls\n"
    );

    let shown = shown_in_a_terminal(&installation, &["tool", "Bash", "--since", "all"], "earlier calls");
    assert!(
        shown.contains("exactly timed calls") && shown.contains("cargo build") && !shown.contains('\t'),
        "{shown:?}"
    );
}

pub fn a_tool_as_json_has_these_fields() {
    let installation = installation();

    let json = json_tool(&installation, "Bash", &["--limit", "1"]);

    assert_eq!(
        json,
        json!({
            "name": "Bash", "kind": "shell", "mcp_server": null, "other_case": null,
            "period": { "first": "2026-03-01", "last": "2026-03-05" }, "time_zone": "UTC",
            "filter": { "projects": [], "branches": [], "worktrees": [], "models": [], "sources": [] },
            "is_importing": false,
            "only": null,
            "totals": {
                "calls": 8, "succeeded": 5, "failed": 1, "denied": 1, "unfinished": 1,
                "failure_rate": 0.166_666_666_666_666_66, "total_ms": 87_000, "p50_ms": 4_000, "p95_ms": 40_000,
                "exactly_timed_calls": 2, "exact_p50_ms": 1_000, "exact_p95_ms": 40_000, "may_include_waiting": true,
                "result_bytes": 120_125, "largest_result_bytes": 120_000,
            },
            "descriptors": {
                "total": 3, "is_complete": false,
                "items": [{
                    "descriptor": "cargo build", "is_descriptor_known": true,
                    "calls": 2, "succeeded": 1, "failed": 1, "denied": 0, "unfinished": 0,
                    "failure_rate": 0.5, "total_ms": 70_000, "p50_ms": 30_000, "p95_ms": 40_000,
                    "exactly_timed_calls": 1, "exact_p50_ms": 40_000, "exact_p95_ms": 40_000,
                    "may_include_waiting": true, "result_bytes": 120_025, "largest_result_bytes": 120_000,
                }],
            },
            "listed": "slowest",
            "calls": {
                "total": 6, "is_complete": false,
                "items": [{
                    "session": { "agent_type": "claude-code", "id": fixtures::SESSION },
                    "id": "toolu_1", "tool": "Bash", "descriptor": "cargo build", "is_descriptor_known": true,
                    "subagent": null, "started_at": "2026-03-02T10:00:02.25Z", "outcome": "succeeded",
                    "elapsed_ms": 40_000, "may_include_waiting": false, "result_bytes": 120_000,
                }],
            },
        })
    );

    let json = json_tool(&installation, "Bash", &[]);
    assert_eq!(*at(&json, "/descriptors/is_complete"), true);
    assert_eq!(*at(&json, "/calls/is_complete"), true);
    let unknown = at(&json, "/descriptors/items/1");
    assert_eq!(
        (at(unknown, "/descriptor"), at(unknown, "/is_descriptor_known")),
        (&Value::Null, &json!(false))
    );
    assert_eq!(
        *at(&json, "/calls/items/4/subagent"),
        json!({ "type": "general-purpose", "id": fixtures::AGENT })
    );
}

/// The IDs of the calls that are listed, without what they all start with.
fn listed(json: &Value) -> Vec<&str> {
    let calls = at(json, "/calls/items").as_array().unwrap();
    let ids = calls.iter().map(|call| at(call, "/id").as_str().unwrap());
    ids.map(|id| id.trim_start_matches("toolu_")).collect()
}

pub fn the_calls_of_a_tool_are_chosen_by_what_became_of_them_and_by_descriptor() {
    let installation = installation();

    for (arguments, calls, ids) in [
        (&["--calls", "failed"][..], 8, &["2"][..]),
        (&["--calls", "denied"], 8, &["5"]),
        (&["--calls", "largest", "--limit", "2"], 8, &["1", "8"]),
        (&["--descriptor", "git status"], 4, &["8", "7", "4"]),
        (&["--descriptor", ""], 2, &["3"]),
        (&["--descriptor", "", "--calls", "denied"], 2, &["5"]),
        (&["--branch", "pears"], 1, &["8"]),
    ] {
        let json = json_tool(&installation, "Bash", arguments);

        assert_eq!(*at(&json, "/totals/calls"), calls, "{arguments:?}");
        assert_eq!(listed(&json), ids, "{arguments:?}");
    }

    let of_path = json_tool(&installation, "Read", &["--descriptor", "/srv/orchard/pears.rs"]);
    assert_eq!(listed(&of_path), ["9"]);
    let without = json_tool(&installation, "Read", &["--descriptor", ""]);
    assert_eq!(listed(&without), ["10"]);
    assert_eq!(
        *at(&without, "/only"),
        json!({ "descriptor": null, "is_descriptor_known": true })
    );

    let text = tool(
        &installation,
        "Bash",
        &["--descriptor", "cargo build", "--calls", "denied"],
    );
    assert_eq!(
        text,
        "2026-03-01 to 2026-03-05 (UTC)\n\
         Bash `cargo build`: 2 calls, of which 1 failed\n\
         time 1m 10s*, p50 30.0s*, p95 40.0s*; of 1 exactly timed call p50 40.0s, p95 40.0s\n\
         results 120 KB, largest 120 KB\n\
         no denied calls\n\
         * may include waiting for permission or for earlier calls\n"
    );
    let text = tool(&installation, "Read", &["--descriptor", "", "--limit", "1"]);
    assert_eq!(
        text,
        "2026-03-01 to 2026-03-05 (UTC)\n\
         Read without a descriptor: 1 call, of which 1 failed\n\
         time 1.00s*, p50 1.00s*, p95 1.00s*; none exactly timed\n\
         results 25 B, largest 25 B\n\
         slowest, of 1 call:\n\
         time\tsession\tthread\tat\tdescriptor\n\
         1.00s*\t5e550000-0000-4000-8000-000000000001\tmain thread\t03-02 10:02\t-\n\
         * may include waiting for permission or for earlier calls\n"
    );
    let text = tool(&installation, "Bash", &["--calls", "denied"]);
    assert!(
        text.contains(
            "\nlatest, of 1 denied call:\nsession\tthread\tat\tdescriptor\n\
             5e550000-0000-4000-8000-000000000001\tmain thread\t03-02 10:02\t(not known)\n"
        ),
        "{text}"
    );
}

pub fn every_tool_of_a_report_is_found_by_its_name() {
    let installation = installation();
    let period = ["--since", "2026-03-01", "--until", "2026-03-05"];
    let report = success_of(&run(
        &installation,
        &[&["report", "--by", "tool", "--json"][..], &period].concat(),
    ));
    let report: Value = serde_json::from_str(&report).unwrap();
    let rows = at(&report, "/report/rows/items").as_array().unwrap();
    assert_eq!(rows.len(), 3);

    for row in rows {
        let json = json_tool(&installation, at(row, "/tool").as_str().unwrap(), &[]);

        for (place, value) in at(&json, "/totals").as_object().unwrap() {
            assert_eq!(value, &row[place], "{place} of {row}");
        }
        assert_eq!(at(&json, "/kind"), &row["kind"]);
        assert_eq!(at(&json, "/mcp_server"), &row["mcp_server"]);
    }

    assert_eq!(
        tool(&installation, "mcp__fruit__pick", &[]),
        "2026-03-01 to 2026-03-05 (UTC)\n\
         mcp__fruit__pick: 1 call, of which 0 failed\n\
         time 5.00s*, p50 5.00s*, p95 5.00s*; none exactly timed\n\
         results 25 B, largest 25 B\n\
         slowest, of 1 call:\n\
         time\tsession\tthread\tat\n\
         5.00s*\t5e550000-0000-4000-8000-000000000001\tmain thread\t03-02 10:02\n\
         * may include waiting for permission or for earlier calls\n"
    );
}

pub fn a_tool_without_calls_says_so_and_names_the_one_that_was_meant() {
    let installation = installation();
    let empty = |json: &Value| {
        let nothing = json!({ "total": 0, "is_complete": true, "items": [] });
        assert_eq!(*at(json, "/totals/calls"), 0);
        assert_eq!(*at(json, "/calls"), nothing);
        assert_eq!(*at(json, "/descriptors"), nothing);
    };

    // Its calls are outside the period, but it is still known.
    let period = ["--since", "today"];
    let text = success_of(&run(&installation, &[&["tool", "bash"][..], &period].concat()));
    assert!(
        text.ends_with(
            "\nnothing matched: no tool named bash is known. Bash is, which is spelled the same but for its case.\n"
        ),
        "{text}"
    );
    let json = json_tool(&installation, "bash", &[]);
    empty(&json);
    assert_eq!(*at(&json, "/other_case"), "Bash");
    assert_eq!(*at(&json, "/kind"), Value::Null);

    let text = tool(&installation, "Prune", &[]);
    assert!(
        text.ends_with(
            "\nnothing matched: no tool named Prune is known. `lustrum report --by tool --since all` lists those that \
             are.\n"
        ),
        "{text}"
    );
    let json = json_tool(&installation, "Prune", &[]);
    empty(&json);
    assert_eq!(*at(&json, "/other_case"), Value::Null);

    let text = success_of(&run(&installation, &[&["tool", "Read"][..], &period].concat()));
    assert!(
        text.ends_with("\nnothing matched: no calls of Read. Try --since all, or see `lustrum status`.\n"),
        "{text}"
    );
    let text = tool(&installation, "Bash", &["--descriptor", "cargo biuld"]);
    assert!(
        text.ends_with("\nnothing matched: no calls of Bash `cargo biuld`. Check the values, or try --since all.\n"),
        "{text}"
    );

    let error = failure_of(&run(&installation, &["tool", "Bash", "--source", "barn"]), 4);
    assert!(
        error.starts_with("error: no source named barn is configured"),
        "{error}"
    );

    let refused = run(&installation, &["tool", ""]);
    assert_eq!(refused.status.code(), Some(2));
}
