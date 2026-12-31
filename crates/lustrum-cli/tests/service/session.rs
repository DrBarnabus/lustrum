use std::{
    fs::{self, File},
    io::Write,
    process::Output,
};

use lustrum_model::SessionRequest;
use lustrum_protocol::Client;
use serde_json::{Value, json};

use crate::{
    commands::shown_in_a_terminal,
    failure_of,
    fixtures::{self, But, Main, Subagent},
    installation::Installation,
    report::{PRICES, at, made_up, moved, run, usual, wait_for_the_import},
    success_of,
};

const VARIABLE: &str = "CLAUDE_CODE_SESSION_ID";
const UNKNOWN: &str = "5e550000-0000-4000-8000-000000000009";
pub const BARE: &str = "5e550000-0000-4000-8000-000000000002";

fn transcript(installation: &Installation, session: &str) -> std::path::PathBuf {
    installation
        .folder("claude")
        .join(format!("projects/orchard/{session}.jsonl"))
}

pub fn here(record: &str, session: &str) -> String {
    moved(record, session, &made_up("orchard"), "main", "2026-03-02")
}

/// A session of five messages of the main thread and two of a subagent. It has a build of 3m 18s with a large result, a
/// question that is answered after 10 minutes, a read that fails, a message that reads little from the cache, two
/// compactions, and the call that starts the subagent. A second session has nothing but a prompt.
pub fn installation() -> Installation {
    let installation = Installation::collecting();
    let claude = installation.folder("claude");
    let write = |path: String, records: &[String]| {
        let path = claude.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, records.join("\n") + "\n").unwrap();
    };

    let build = fixtures::tool_use(
        "toolu_1",
        "Bash",
        r#"{"command":"cargo build","description":"made up"}"#,
    );
    let question = fixtures::tool_use("toolu_2", "AskUserQuestion", r#"{"questions":[]}"#);
    let read = fixtures::tool_use("toolu_3", "Read", r#"{"file_path":"/srv/orchard/pears.rs"}"#);
    let spawn = fixtures::tool_use(
        "toolu_spawn",
        "Agent",
        r#"{"description":"made up","subagent_type":"general-purpose"}"#,
    );
    let large = Main
        .shell_result(200, "p1", "toolu_1")
        .replace(fixtures::CONTENT, &"p".repeat(120_000));
    let uncached = fixtures::usage(200_000, 1_000, 0, 0, 0, 0);
    let records = [
        fixtures::title("Prune the orchard"),
        Main.prompt(0, "p1"),
        Main.reply_with(1, "msg_1", &build, &usual()),
        fixtures::call_started(2, "toolu_1"),
        large,
        Main.reply_with(201, "msg_2", &question, &usual()),
        Main.shell_result(801, "p1", "toolu_2"),
        Main.reply_with(802, "msg_3", &read, &usual()),
        Main.failed_result(804, "p1", "toolu_3", ""),
        Main.reply_with(805, "msg_4", &fixtures::text(), &uncached),
        Main.compaction(810),
        Main.compaction(820),
        Main.reply_with(824, "msg_7", &spawn, &usual()),
        Main.spawn_result(826, "p1", "toolu_spawn", &fixtures::async_agent(fixtures::AGENT)),
    ];
    write(
        format!("projects/orchard/{}.jsonl", fixtures::SESSION),
        &records.map(|record| here(&record, fixtures::SESSION)),
    );
    let agent = format!(
        "projects/orchard/{}/subagents/agent-{}",
        fixtures::SESSION,
        fixtures::AGENT
    );
    let unpriced = Subagent
        .reply_with(860, "msg_6", &fixtures::text(), &fixtures::usage(100, 200, 0, 0, 0, 0))
        .but(r#""model":"claude-alder-9""#, r#""model":"claude-larch-9""#);
    write(
        format!("{agent}.jsonl"),
        &[Subagent.reply_with(830, "msg_5", &fixtures::text(), &usual()), unpriced]
            .map(|record| here(&record, fixtures::SESSION)),
    );
    write(format!("{agent}.meta.json"), &[fixtures::agent_metadata()]);
    write(
        format!("projects/orchard/{BARE}.jsonl"),
        &[here(&Main.prompt(900, "p9"), BARE)],
    );

    let config = format!("[[source]]\nname = 'home'\npath = '{}'\n{PRICES}", claude.display());
    fs::write(installation.folder("config.toml"), config).unwrap();
    wait_for_the_import(&installation);
    installation
}

#[track_caller]
fn session(installation: &Installation, arguments: &[&str]) -> String {
    success_of(&run(
        installation,
        &[&["session", fixtures::SESSION], arguments].concat(),
    ))
}

#[track_caller]
fn json_session(installation: &Installation, arguments: &[&str]) -> Value {
    let text = session(installation, &[arguments, &["--json"]].concat());
    let mut object: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(*at(&object, "/schema_version"), 2);
    object.pointer_mut("/session").unwrap().take()
}

fn in_session_of(installation: &Installation, id: &str) -> Output {
    let mut command = installation.lustrum(&["session"]);
    command.env("TZ", "UTC").env(VARIABLE, id).output().unwrap()
}

pub fn a_session_has_every_number_in_all_three_outputs() {
    let installation = installation();

    let text = session(&installation, &[]);
    assert_eq!(
        text,
        "title: Prune the orchard\n\
         session 5e550000-0000-4000-8000-000000000001, orchard\n\
         2026-03-02 10:00 to 2026-03-02 10:14 (UTC)\n\
         cost $0.82, API-equivalent\n\
         300 tokens have no known price and aren't in any cost. `lustrum prices list` shows the prices\n\
         tokens: 205K input, 11K output, 50K cache read, 0 cache write 5m, 5K cache write 1h, cache hit rate 19.2%\n\
         context size 12K, active 4m 16s, subagents 30.0s combined\n\
         tool calls: 4, of which 1 failed\n\
         slowest, of 4 tool calls:\n\
         time\ttool\tdescriptor\tthread\tat\n\
         3m 18s\tBash\tcargo build\tmain thread\t03-02 10:00\n\
         2.00s*\tRead\t/srv/orchard/pears.rs\tmain thread\t03-02 10:13\n\
         largest results, of 4 tool calls:\n\
         size\ttool\tdescriptor\tthread\tat\n\
         120 KB\tBash\tcargo build\tmain thread\t03-02 10:00\n\
         25 B\tAskUserQuestion\t-\tmain thread\t03-02 10:03\n\
         25 B\tRead\t/srv/orchard/pears.rs\tmain thread\t03-02 10:13\n\
         25 B\tAgent\tgeneral-purpose\tmain thread\t03-02 10:13\n\
         * may include waiting for permission or for earlier calls\n\
         by subagent:\n\
         thread\tmodel\tcost\ttokens\tunpriced\tactive\n\
         main thread\tclaude-alder-9\t$0.78\t257K\t0\t3m 46s\n\
         subagent general-purpose a0b1c2d3e4f5a6b7c\tclaude-larch-9\t$0.04\t14K\t300\t30.0s\n\
         findings:\n\
         - low-cache-hit, main thread, 03-02 10:13: 1 message read 0 of 200K context tokens from the cache; at most $0.54 avoidable\n\
         - context-pressure, whole session, 03-02 10:13: 2 compactions, at up to 160K tokens\n\
         - oversized-result, main thread, 03-02 10:00: a result of Bash was 120 KB\n\
         - slow-tool, main thread, 03-02 10:00: Bash `cargo build` took 3m 18s\n\
         rules:\n\
         oversized-result: A tool returned a very large result. Images that were read don't count.\n\
         low-cache-hit: Messages with a large context read little of it from the cache.\n\
         context-pressure: There was more than one compaction in the session.\n\
         slow-tool: A tool call ran for a long time.\n"
    );
    assert!(text.len() < 2_000, "{}", text.len());

    let shown = shown_in_a_terminal(
        &installation,
        &["session", fixtures::SESSION],
        "more than one compaction",
    );
    assert!(
        shown.contains("Prune the orchard") && !shown.contains('\t'),
        "{shown:?}"
    );
}

pub fn a_session_as_json_has_these_fields() {
    let installation = installation();

    let json = session(&installation, &["--json"]);

    let path = serde_json::to_string(&made_up("orchard")).unwrap();
    assert_eq!(
        json,
        format!(
            concat!(
                r#"{{"schema_version":2,"session":{{"agent_type":"claude-code","id":"5e550000-0000-4000-8000-000000000001","title":"Prune the orchard","#,
                r#""project":{{"name":"orchard","path":{},"host":null}},"#,
                "{}\n"
            ),
            path,
            concat!(
                r#""started_at":"2026-03-02T10:00:00.25Z","ended_at":"2026-03-02T10:14:20.25Z","is_importing":false,"is_synced":true,"cost_basis":"api_equivalent","#,
                r#""cost_usd":0.825,"unpriced_tokens":300,"total_tokens":271300,"input_tokens":205100,"output_tokens":11200,"thinking_tokens":0,"cache_read_tokens":50000,"cache_write_5m_tokens":0,"cache_write_1h_tokens":5000,"cache_hit_rate":0.1922337562475971,"#,
                r#""context_tokens":12000,"active_ms":256000,"combined_subagent_ms":30000,"unattributed_cost_usd":null,"#,
                r#""tool_calls":4,"failed_tool_calls":1,"denied_tool_calls":0,"#,
                r#""slowest_tool_calls":[{"id":"toolu_1","tool":"Bash","descriptor":"cargo build","is_descriptor_known":true,"subagent":null,"started_at":"2026-03-02T10:00:02.25Z","outcome":"succeeded","elapsed_ms":198000,"may_include_waiting":false,"result_bytes":120000},{"id":"toolu_3","tool":"Read","descriptor":"/srv/orchard/pears.rs","is_descriptor_known":true,"subagent":null,"started_at":"2026-03-02T10:13:22.25Z","outcome":"failed","elapsed_ms":2000,"may_include_waiting":true,"result_bytes":25}],"#,
                r#""largest_tool_calls":[{"id":"toolu_1","tool":"Bash","descriptor":"cargo build","is_descriptor_known":true,"subagent":null,"started_at":"2026-03-02T10:00:02.25Z","outcome":"succeeded","elapsed_ms":198000,"may_include_waiting":false,"result_bytes":120000},{"id":"toolu_2","tool":"AskUserQuestion","descriptor":null,"is_descriptor_known":true,"subagent":null,"started_at":"2026-03-02T10:03:21.25Z","outcome":"succeeded","elapsed_ms":600000,"may_include_waiting":true,"result_bytes":25},{"id":"toolu_3","tool":"Read","descriptor":"/srv/orchard/pears.rs","is_descriptor_known":true,"subagent":null,"started_at":"2026-03-02T10:13:22.25Z","outcome":"failed","elapsed_ms":2000,"may_include_waiting":true,"result_bytes":25},{"id":"toolu_spawn","tool":"Agent","descriptor":"general-purpose","is_descriptor_known":true,"subagent":null,"started_at":"2026-03-02T10:13:44.25Z","outcome":"succeeded","elapsed_ms":2000,"may_include_waiting":true,"result_bytes":25}],"#,
                r#""threads":{"total":2,"is_complete":true,"items":["#,
                r#"{"subagent":null,"model":"claude-alder-9","cost_usd":0.783,"unpriced_tokens":0,"total_tokens":257000,"input_tokens":204000,"output_tokens":9000,"thinking_tokens":0,"cache_read_tokens":40000,"cache_write_5m_tokens":0,"cache_write_1h_tokens":4000,"cache_hit_rate":0.16129032258064516,"context_tokens":12000,"active_ms":226000},"#,
                r#"{"subagent":{"type":"general-purpose","id":"a0b1c2d3e4f5a6b7c"},"model":"claude-larch-9","cost_usd":0.042,"unpriced_tokens":300,"total_tokens":14300,"input_tokens":1100,"output_tokens":2200,"thinking_tokens":0,"cache_read_tokens":10000,"cache_write_5m_tokens":0,"cache_write_1h_tokens":1000,"cache_hit_rate":0.8264462809917356,"context_tokens":100,"active_ms":30000}]},"#,
                r#""omitted_unpriced_tokens":0,"findings":{"total":4,"is_complete":true,"items":["#,
                r#"{"rule":"low-cache-hit","thread":{"subagent":null},"first_at":"2026-03-02T10:13:25.25Z","last_at":"2026-03-02T10:13:25.25Z","evidence":{"messages":1,"cache_read_tokens":0,"uncached_tokens":200000,"after_5m_lifetime":0,"after_1h_lifetime":0},"max_avoidable_cost_usd":0.54,"involved":{"total":1,"is_complete":true,"items":[{"subagent":null,"id":"msg_4","occurred_at":"2026-03-02T10:13:25.25Z"}]}},"#,
                r#"{"rule":"context-pressure","thread":null,"first_at":"2026-03-02T10:13:30.25Z","last_at":"2026-03-02T10:13:40.25Z","evidence":{"compactions":2,"in_subagents":0,"largest_tokens_before":160000},"max_avoidable_cost_usd":null,"involved":{"total":2,"is_complete":true,"items":[{"subagent":null,"id":"00000000-0000-4000-8000-000000000810","occurred_at":"2026-03-02T10:13:30.25Z"},{"subagent":null,"id":"00000000-0000-4000-8000-000000000820","occurred_at":"2026-03-02T10:13:40.25Z"}]}},"#,
                r#"{"rule":"oversized-result","thread":{"subagent":null},"first_at":"2026-03-02T10:00:02.25Z","last_at":"2026-03-02T10:00:02.25Z","evidence":{"tool":"Bash","results":1,"largest_bytes":120000,"total_bytes":120000},"max_avoidable_cost_usd":null,"involved":{"total":1,"is_complete":true,"items":[{"subagent":null,"id":"toolu_1","occurred_at":"2026-03-02T10:00:02.25Z"}]}},"#,
                r#"{"rule":"slow-tool","thread":{"subagent":null},"first_at":"2026-03-02T10:00:02.25Z","last_at":"2026-03-02T10:00:02.25Z","evidence":{"tool":"Bash","descriptor":"cargo build","is_descriptor_known":true,"calls":1,"longest_ms":198000,"total_ms":198000},"max_avoidable_cost_usd":null,"involved":{"total":1,"is_complete":true,"items":[{"subagent":null,"id":"toolu_1","occurred_at":"2026-03-02T10:00:02.25Z"}]}}],"#,
                r#""rules":[{"rule":"oversized-result","description":"A tool returned a very large result. Images that were read don't count."},"#,
                r#"{"rule":"low-cache-hit","description":"Messages with a large context read little of it from the cache."},"#,
                r#"{"rule":"context-pressure","description":"There was more than one compaction in the session."},"#,
                r#"{"rule":"slow-tool","description":"A tool call ran for a long time."}]}}}"#,
            )
        )
    );
}

pub fn a_session_has_the_numbers_of_the_service() {
    let installation = installation();

    let json = json_session(&installation, &[]);

    let client = Client::connect(&installation.state()).unwrap();
    let request = SessionRequest {
        id: fixtures::SESSION.to_owned(),
        agent_type: None,
        sync: false,
    };
    let detail = client.session(request, None).unwrap().wait().unwrap().value;
    let usage = detail.summary.usage;
    let dollars = |nanodollars: Option<u64>| nanodollars.map(|nanodollars| nanodollars as f64 / 1e9);
    for (place, expected) in [
        ("/cost_usd", json!(dollars(usage.cost.nanodollars))),
        ("/unpriced_tokens", json!(usage.cost.unpriced_tokens)),
        ("/total_tokens", json!(usage.tokens.total())),
        ("/cache_hit_rate", json!(usage.tokens.cache_hit_rate())),
        ("/context_tokens", json!(detail.context_tokens)),
        ("/active_ms", json!(detail.summary.active_ms)),
        ("/combined_subagent_ms", json!(detail.combined_subagent_ms)),
        ("/tool_calls", json!(detail.summary.tool_calls)),
        ("/failed_tool_calls", json!(detail.summary.failed_tool_calls)),
        ("/threads/total", json!(detail.threads.len())),
        ("/findings/total", json!(detail.findings.total)),
    ] {
        assert_eq!(*at(&json, place), expected, "{place}");
    }
    let rows = at(&json, "/threads/items").as_array().unwrap();
    let sum = |name: &str| rows.iter().map(|row| row[name].as_u64().unwrap()).sum::<u64>();
    let own: Vec<_> = detail
        .threads
        .iter()
        .map(|thread| thread.usage.tokens.total())
        .collect();
    let shown: Vec<_> = rows.iter().map(|row| row["total_tokens"].as_u64().unwrap()).collect();
    assert_eq!(shown, own);
    let main = detail.threads.first().unwrap();
    assert!(main.usage_with_subagents.tokens.total() > main.usage.tokens.total());
    assert_eq!(sum("total_tokens"), usage.tokens.total());
    assert_eq!(sum("unpriced_tokens"), usage.cost.unpriced_tokens);
    let cost: f64 = rows.iter().map(|row| row["cost_usd"].as_f64().unwrap_or(0.0)).sum();
    assert!((cost - dollars(usage.cost.nanodollars).unwrap()).abs() < 1e-9, "{cost}");
}

pub fn a_session_includes_a_call_that_was_made_just_before() {
    let installation = installation();
    let calls = || at(&json_session(&installation, &[]), "/tool_calls").as_u64().unwrap();
    let before = calls();
    let search = fixtures::tool_use("toolu_9", "Grep", r#"{"pattern":"pears"}"#);
    let record = here(&Main.reply(880, "msg_9", &search), fixtures::SESSION);

    let path = transcript(&installation, fixtures::SESSION);
    let mut file = File::options().append(true).open(path).unwrap();
    writeln!(file, "{record}").unwrap();
    drop(file);
    let json = json_session(&installation, &[]);

    assert_eq!(*at(&json, "/tool_calls"), before + 1);
    assert_eq!(*at(&json, "/is_synced"), true);
}

pub fn without_an_id_the_session_is_the_one_that_this_runs_in() {
    let installation = installation();

    let text = success_of(&in_session_of(&installation, fixtures::SESSION));
    assert_eq!(text, session(&installation, &[]));

    let without = run(&installation, &["session"]);
    let empty = in_session_of(&installation, "");
    let empty_argument = run(&installation, &["session", ""]);
    let mut command = installation.lustrum(&["session", ""]);
    let empty_argument_in_a_session = command.env(VARIABLE, fixtures::SESSION).output().unwrap();
    let not_given = "no session ID was given, and this doesn't run in a session that says its own";
    for (output, message) in [
        (without, not_given),
        (empty, not_given),
        (empty_argument, "the session ID is empty"),
        (empty_argument_in_a_session, "the session ID is empty"),
    ] {
        assert_eq!(
            failure_of(&output, 2),
            format!(
                "error: {message}\n\
                 Give one: `lustrum session ID`. Inside WSL, CLAUDE_CODE_SESSION_ID isn't handed to lustrum.exe, so run \
                 `lustrum.exe session \"$CLAUDE_CODE_SESSION_ID\"`.\n"
            )
        );
    }
}

pub fn the_session_of_whoever_runs_the_tests_stays_out() {
    let installation = Installation::new();

    let command = installation.lustrum(&["session"]);

    let removed = command
        .get_envs()
        .any(|(name, value)| name == VARIABLE && value.is_none());
    assert!(removed);
}

pub fn an_unknown_session_is_not_found() {
    let installation = installation();

    let given = failure_of(&run(&installation, &["session", UNKNOWN]), 4);
    assert_eq!(
        given,
        "error: there is no such session\nCheck the session ID, and `lustrum status`.\n"
    );
    let current = failure_of(&in_session_of(&installation, UNKNOWN), 4);
    assert_eq!(
        current,
        "error: there is no such session\n\
         That is the session that this runs in. Its folder may not be a source, which `lustrum status` shows, or its \
         first message may not be written yet.\n"
    );
}

pub fn a_limit_cuts_the_subagents_and_the_findings_of_a_session() {
    let installation = installation();

    let text = session(&installation, &["--limit", "1"]);
    assert!(text.contains("\n(1 more; --limit shows more)\n"), "{text}");
    assert!(text.contains(", 300 of them in rows that aren't shown. "), "{text}");
    assert!(text.contains("\n(3 more; --limit shows more)\nrules:\n"), "{text}");

    let json = json_session(&installation, &["--limit", "1"]);
    assert_eq!(*at(&json, "/threads/is_complete"), false);
    assert_eq!(*at(&json, "/findings/is_complete"), false);
    assert_eq!(*at(&json, "/threads/total"), 2);
    assert_eq!(at(&json, "/threads/items").as_array().unwrap().len(), 1);
    assert_eq!(*at(&json, "/threads/items/0/subagent"), Value::Null);
    assert_eq!(*at(&json, "/omitted_unpriced_tokens"), 300);
    assert_eq!(at(&json, "/findings/items").as_array().unwrap().len(), 1);
    assert_eq!(at(&json, "/findings/rules").as_array().unwrap().len(), 1);
    assert_eq!(at(&json, "/slowest_tool_calls").as_array().unwrap().len(), 2);
}

pub fn a_session_with_nothing_but_a_prompt_has_no_lists() {
    let installation = installation();

    let text = success_of(&run(&installation, &["session", BARE]));

    assert_eq!(
        text,
        "title: (none)\n\
         session 5e550000-0000-4000-8000-000000000002, orchard\n\
         2026-03-02 10:15 to 2026-03-02 10:15 (UTC)\n\
         cost $0.00, API-equivalent\n\
         tokens: 0 input, 0 output, 0 cache read, 0 cache write 5m, 0 cache write 1h, cache hit rate -\n\
         context size -, active 0s, subagents 0s combined\n\
         tool calls: 0, of which 0 failed\n\
         no findings\n"
    );
}
