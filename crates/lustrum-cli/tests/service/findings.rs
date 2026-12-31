use std::{
    fs,
    io::Write,
    thread,
    time::{Duration, Instant},
};

use lustrum_model::{DateRange, EfficiencyRequest, Filter};
use lustrum_protocol::Client;
use serde_json::{Value, json};

use crate::{
    commands::shown_in_a_terminal,
    failure_of,
    fixtures::{self, Main, Subagent},
    installation::Installation,
    report::{at, made_up, moved, run, usual},
    session, success_of,
};

const PATIENCE: Duration = Duration::from_secs(60);
const EARLIER: &str = "5e550000-0000-4000-8000-000000000003";
const UNKNOWN: &str = "5e550000-0000-4000-8000-000000000009";
const ALL_TIME: [&str; 3] = ["findings", "--since", "all"];

/// The sessions of `session`'s tests, and one of the year before in another project, which was compacted three times. It
/// shares no message or record with them, because a message counts for one session only.
fn installation() -> Installation {
    let installation = session::installation();
    let records = [
        Main.prompt(1000, "p_earlier"),
        Main.reply_with(1001, "msg_earlier", &fixtures::text(), &usual()),
        Main.compaction(1010),
        Main.compaction(1020),
        Main.compaction(1030),
    ];
    let records = records.map(|record| moved(&record, EARLIER, &made_up("barn"), "main", "2025-12-31"));
    let folder = installation.folder("claude").join("projects/barn");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(format!("{EARLIER}.jsonl")), records.join("\n") + "\n").unwrap();

    wait_for_findings(&installation, 5);
    installation
}

fn wait_for_findings(installation: &Installation, total: u64) {
    let started = Instant::now();
    loop {
        let json = json_findings(installation, &ALL_TIME[1..]);
        if *at(&json, "/total") == total {
            return;
        }
        assert!(started.elapsed() < PATIENCE, "{json}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[track_caller]
fn findings(installation: &Installation, arguments: &[&str]) -> String {
    success_of(&run(installation, &[&["findings"], arguments].concat()))
}

#[track_caller]
fn json_findings(installation: &Installation, arguments: &[&str]) -> Value {
    let text = findings(installation, &[arguments, &["--json"]].concat());
    let mut object: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(*at(&object, "/schema_version"), 2);
    object.pointer_mut("/findings").unwrap().take()
}

fn items(json: &Value) -> Vec<Value> {
    at(json, "/items").as_array().unwrap().clone()
}

pub fn findings_are_listed_under_their_sessions_in_all_three_outputs() {
    let installation = installation();

    let text = findings(&installation, &ALL_TIME[1..]);
    let today = jiff::tz::TimeZone::UTC.to_datetime(jiff::Timestamp::now()).date();
    assert_eq!(
        text,
        format!(
            "2025-12-31 to {today} (UTC), API-equivalent cost\n\
             by rule:\n\
             rule\tfindings\tsessions\tat most avoidable\n\
             oversized-result\t1\t1\t-\n\
             low-cache-hit\t1\t1\t$0.54\n\
             context-pressure\t2\t2\t-\n\
             slow-tool\t1\t1\t-\n\
             session {}, orchard: Prune the orchard\n\
             - low-cache-hit, main thread, 2026-03-02 10:13: 1 message read 0 of 200K context tokens from the cache; at most $0.54 avoidable\n\
             - context-pressure, whole session, 2026-03-02 10:13: 2 compactions, at up to 160K tokens\n\
             - oversized-result, main thread, 2026-03-02 10:00: a result of Bash was 120 KB\n\
             - slow-tool, main thread, 2026-03-02 10:00: Bash `cargo build` took 3m 18s\n\
             session {EARLIER}, barn\n\
             - context-pressure, whole session, 2025-12-31 10:16 to 2025-12-31 10:17: 3 compactions, at up to 160K tokens\n\
             rules:\n\
             oversized-result: A tool returned a very large result. Images that were read don't count.\n\
             low-cache-hit: Messages with a large context read little of it from the cache.\n\
             context-pressure: There was more than one compaction in the session.\n\
             slow-tool: A tool call ran for a long time.\n",
            fixtures::SESSION
        )
    );

    let shown = shown_in_a_terminal(&installation, &ALL_TIME, "more than one compaction");
    assert!(
        shown.contains(&format!("session {EARLIER}")) && !shown.contains('\t'),
        "{shown:?}"
    );
}

pub fn findings_as_json_have_these_fields() {
    let installation = installation();
    let period = ["--since", "2026-03-01", "--until", "2026-03-05", "--project", "orchard"];

    let text = findings(&installation, &[&period[..], &["--json"]].concat());

    let session = format!(r#"{{"agent_type":"claude-code","id":"{}"}}"#, fixtures::SESSION);
    let path = serde_json::to_string(&made_up("orchard")).unwrap();
    assert_eq!(
        text,
        format!(
            "{{\"schema_version\":2,\"findings\":{{\"period\":{{\"first\":\"2026-03-01\",\"last\":\"2026-03-05\"}},\"time_zone\":\"UTC\",\
         \"filter\":{{\"projects\":[{{\"name\":\"orchard\",\"path\":{path},\"host\":null}}],\"branches\":[],\"worktrees\":[],\"models\":[],\"sources\":[]}},\
         \"is_importing\":false,\"session\":null,\"is_synced\":null,\"cost_basis\":\"api_equivalent\",\
         \"sessions\":[{{\"agent_type\":\"claude-code\",\"id\":\"{}\",\"title\":\"Prune the orchard\",\
         \"project\":{{\"name\":\"orchard\",\"path\":{path},\"host\":null}}}}],\
         \"by_rule\":[\
         {{\"rule\":\"oversized-result\",\"findings\":1,\"sessions\":1,\"max_avoidable_cost_usd\":null,\"unpriced_findings\":null}},\
         {{\"rule\":\"low-cache-hit\",\"findings\":1,\"sessions\":1,\"max_avoidable_cost_usd\":0.54,\"unpriced_findings\":0}},\
         {{\"rule\":\"context-pressure\",\"findings\":1,\"sessions\":1,\"max_avoidable_cost_usd\":null,\"unpriced_findings\":null}},\
         {{\"rule\":\"slow-tool\",\"findings\":1,\"sessions\":1,\"max_avoidable_cost_usd\":null,\"unpriced_findings\":null}}],\
         \"total\":4,\"is_complete\":true,\"items\":[\
         {{\"session\":{session},\"rule\":\"low-cache-hit\",\"thread\":{{\"subagent\":null}},\"first_at\":\"2026-03-02T10:13:25.25Z\",\"last_at\":\"2026-03-02T10:13:25.25Z\",\"evidence\":{{\"messages\":1,\"cache_read_tokens\":0,\"uncached_tokens\":200000,\"after_5m_lifetime\":0,\"after_1h_lifetime\":0}},\"max_avoidable_cost_usd\":0.54,\"involved\":{{\"total\":1,\"is_complete\":true,\"items\":[{{\"subagent\":null,\"id\":\"msg_4\",\"occurred_at\":\"2026-03-02T10:13:25.25Z\"}}]}}}},\
         {{\"session\":{session},\"rule\":\"context-pressure\",\"thread\":null,\"first_at\":\"2026-03-02T10:13:30.25Z\",\"last_at\":\"2026-03-02T10:13:40.25Z\",\"evidence\":{{\"compactions\":2,\"in_subagents\":0,\"largest_tokens_before\":160000}},\"max_avoidable_cost_usd\":null,\"involved\":{{\"total\":2,\"is_complete\":true,\"items\":[{{\"subagent\":null,\"id\":\"00000000-0000-4000-8000-000000000810\",\"occurred_at\":\"2026-03-02T10:13:30.25Z\"}},{{\"subagent\":null,\"id\":\"00000000-0000-4000-8000-000000000820\",\"occurred_at\":\"2026-03-02T10:13:40.25Z\"}}]}}}},\
         {{\"session\":{session},\"rule\":\"oversized-result\",\"thread\":{{\"subagent\":null}},\"first_at\":\"2026-03-02T10:00:02.25Z\",\"last_at\":\"2026-03-02T10:00:02.25Z\",\"evidence\":{{\"tool\":\"Bash\",\"results\":1,\"largest_bytes\":120000,\"total_bytes\":120000}},\"max_avoidable_cost_usd\":null,\"involved\":{{\"total\":1,\"is_complete\":true,\"items\":[{{\"subagent\":null,\"id\":\"toolu_1\",\"occurred_at\":\"2026-03-02T10:00:02.25Z\"}}]}}}},\
         {{\"session\":{session},\"rule\":\"slow-tool\",\"thread\":{{\"subagent\":null}},\"first_at\":\"2026-03-02T10:00:02.25Z\",\"last_at\":\"2026-03-02T10:00:02.25Z\",\"evidence\":{{\"tool\":\"Bash\",\"descriptor\":\"cargo build\",\"is_descriptor_known\":true,\"calls\":1,\"longest_ms\":198000,\"total_ms\":198000}},\"max_avoidable_cost_usd\":null,\"involved\":{{\"total\":1,\"is_complete\":true,\"items\":[{{\"subagent\":null,\"id\":\"toolu_1\",\"occurred_at\":\"2026-03-02T10:00:02.25Z\"}}]}}}}],\
         \"rules\":[\
         {{\"rule\":\"oversized-result\",\"description\":\"A tool returned a very large result. Images that were read don't count.\"}},\
         {{\"rule\":\"low-cache-hit\",\"description\":\"Messages with a large context read little of it from the cache.\"}},\
         {{\"rule\":\"context-pressure\",\"description\":\"There was more than one compaction in the session.\"}},\
         {{\"rule\":\"slow-tool\",\"description\":\"A tool call ran for a long time.\"}}]}}}}\n",
            fixtures::SESSION
        )
    );
}

pub fn findings_have_the_numbers_of_the_service() {
    let installation = installation();

    let json = json_findings(&installation, &["--since", "all"]);

    let client = Client::connect(&installation.state()).unwrap();
    let request = EfficiencyRequest {
        filter: Filter::new("UTC", DateRange::default()),
    };
    let answer = client.efficiency(request, None).unwrap().wait().unwrap().value;
    let findings = answer.findings();
    assert_eq!(*at(&json, "/total"), findings.total);
    let expected: Vec<_> = findings
        .first
        .iter()
        .map(|finding| {
            let cost = finding.avoidable_nanodollars.map(|cost| cost as f64 / 1e9);
            json!([
                finding.session.id,
                finding.evidence.rule().name(),
                cost,
                finding.involved.len()
            ])
        })
        .collect();
    let shown: Vec<_> = items(&json)
        .iter()
        .map(|item| {
            let involved = at(item, "/involved/items").as_array().unwrap().len();
            json!([
                at(item, "/session/id"),
                at(item, "/rule"),
                at(item, "/max_avoidable_cost_usd"),
                involved
            ])
        })
        .collect();
    assert_eq!(shown, expected);
}

pub fn a_session_has_the_same_findings_however_they_are_asked_for() {
    let installation = installation();
    let agent = installation.folder("claude").join(format!(
        "projects/orchard/{}/subagents/agent-{}.jsonl",
        fixtures::SESSION,
        fixtures::AGENT
    ));
    let uncached = fixtures::usage(200_000, 1_000, 0, 0, 0, 0);
    let mut records = vec![Subagent.reply_with(870, "msg_sub", &fixtures::text(), &uncached)];
    let failing = [
        ("Bash", fixtures::shell_input()),
        (
            "Agent",
            r#"{"description":"made up","subagent_type":"Agent"}"#.to_owned(),
        ),
    ];
    let failing = failing.iter().flat_map(|call| [call; 3]);
    for (second, (tool, input)) in (880..).step_by(2).zip(failing) {
        let id = format!("toolu_{second}");
        let call = fixtures::tool_use(&id, tool, input);
        records.push(Subagent.reply_with(second, &format!("msg_{second}"), &call, &usual()));
        records.push(Subagent.failed_result(second + 1, "p1", &id, ""));
    }
    let records: Vec<_> = records
        .iter()
        .map(|record| session::here(record, fixtures::SESSION))
        .collect();
    // Windows reports the change once the file is closed, which the end of this statement does.
    writeln!(
        fs::OpenOptions::new().append(true).open(agent).unwrap(),
        "{}",
        records.join("\n")
    )
    .unwrap();
    wait_for_findings(&installation, 8);
    let text = success_of(&run(&installation, &["session", fixtures::SESSION, "--json"]));
    let of_session: Value = serde_json::from_str(&text).unwrap();
    let expected = items(at(&of_session, "/session/findings"));
    let without_session = |json: &Value| {
        let mut found = items(json);
        for finding in &mut found {
            let session = finding.as_object_mut().unwrap().remove("session").unwrap();
            assert_eq!(session, json!({ "agent_type": "claude-code", "id": fixtures::SESSION }));
        }
        found
    };

    let by_id = json_findings(&installation, &["--session", fixtures::SESSION]);
    let by_filter = json_findings(&installation, &["--since", "all", "--project", "orchard"]);

    assert_eq!(without_session(&by_id), expected);
    assert_eq!(without_session(&by_filter), expected);
    assert!(
        expected
            .iter()
            .any(|finding| finding.pointer("/thread/subagent/type") == Some(&json!("general-purpose"))),
        "{expected:?}"
    );
    let repeated = expected.iter().filter(|finding| finding["rule"] == "repeated-failure");
    let mut repeated: Vec<_> = repeated.map(|finding| finding["evidence"].clone()).collect();
    repeated.sort_by_key(|evidence| evidence["tool"].to_string());
    assert_eq!(
        repeated,
        [
            json!({ "tool": "Agent", "descriptor": "Agent", "is_descriptor_known": true, "failures": 3 }),
            json!({ "tool": "Bash", "descriptor": null, "is_descriptor_known": false, "failures": 3 }),
        ],
        "only the name of a shell stands for a command that isn't known"
    );
    assert_eq!(*at(&by_id, "/rules"), *at(&of_session, "/session/findings/rules"));
    let named = json!([{
        "agent_type": "claude-code",
        "id": fixtures::SESSION,
        "title": "Prune the orchard",
        "project": at(&of_session, "/session/project"),
    }]);
    assert_eq!(*at(&by_id, "/sessions"), named);
    assert_eq!(*at(&by_filter, "/sessions"), named);
    assert_eq!(*at(&by_id, "/is_synced"), true);
    assert_eq!(
        *at(&by_id, "/session"),
        json!({ "agent_type": "claude-code", "id": fixtures::SESSION })
    );
    assert_eq!(*at(&by_id, "/cost_basis"), "api_equivalent");
    assert_eq!(*at(&by_id, "/period"), Value::Null);
    assert_eq!(*at(&by_id, "/filter"), Value::Null);
    assert_eq!(by_id.pointer("/by_rule"), None);

    let text = findings(&installation, &["--session", fixtures::SESSION]);
    assert!(
        text.starts_with(&format!(
            "times in UTC, API-equivalent cost\nsession {}, orchard: Prune the orchard\n\
             - low-cache-hit, subagent general-purpose {}, 2026-03-02 10:14: ",
            fixtures::SESSION,
            fixtures::AGENT
        )),
        "{text}"
    );
}

pub fn a_filter_leaves_findings_out_and_an_empty_result_says_why() {
    let installation = installation();

    let barn = json_findings(&installation, &["--since", "all", "--project", "barn"]);
    assert_eq!(*at(&barn, "/total"), 1);
    assert_eq!(*at(&barn, "/items/0/session/id"), EARLIER);

    let without_findings = findings(&installation, &["--since", "all", "--model", "claude-larch-9"]);
    assert!(
        without_findings.ends_with("\nonly: model claude-larch-9\nno findings\n"),
        "{without_findings}"
    );

    let nothing = findings(&installation, &["--since", "2026-01-01", "--until", "2026-01-31"]);
    assert_eq!(
        nothing,
        "2026-01-01 to 2026-01-31 (UTC)\n\
         nothing matched: no usage. Try --since all, or see `lustrum status`.\n"
    );

    let filtered = findings(&installation, &["--since", "all", "--project", "barn"]);
    let line = "\neach finding is shown whole, with what is outside this period or filter\n";
    assert!(filtered.contains(line), "{filtered}");

    let until = findings(&installation, &["--since", "all", "--until", "2020-01-01"]);
    assert!(
        until.ends_with("\nnothing matched: no usage. Try without --until, or see `lustrum status`.\n"),
        "{until}"
    );

    let empty = json_findings(&installation, &["--session", session::BARE]);
    assert_eq!(*at(&empty, "/session/id"), session::BARE);

    let bare = findings(&installation, &["--session", session::BARE]);
    assert_eq!(
        bare,
        format!("times in UTC\nsession {}, orchard\nno findings\n", session::BARE)
    );
}

pub fn a_limit_keeps_the_findings_that_rank_first() {
    let installation = installation();

    let text = findings(&installation, &["--since", "all", "--limit", "2"]);
    assert!(
        text.contains("\n(3 more findings, in these or other sessions; --limit shows more)\nrules:\n"),
        "{text}"
    );
    assert_eq!(text.matches("\nsession ").count(), 2, "{text}");

    let json = json_findings(&installation, &["--since", "all", "--limit", "2"]);
    assert_eq!(*at(&json, "/total"), 5);
    let by_rule = at(&json, "/by_rule").as_array().unwrap().iter();
    let totals: Vec<_> = by_rule.map(|of_rule| of_rule["findings"].clone()).collect();
    assert_eq!(totals, [1, 1, 2, 1]);
    let ranked: Vec<_> = items(&json).iter().map(|item| item["rule"].clone()).collect();
    assert_eq!(ranked, ["low-cache-hit", "context-pressure"]);
    assert_eq!(*at(&json, "/items/1/session/id"), EARLIER);
}

pub fn what_findings_cannot_be_asked_for_has_its_exit_code() {
    let installation = installation();
    let failed = |arguments: &[&str], code| failure_of(&run(&installation, arguments), code);

    for filter in [["--since", "7d"], ["--until", "today"], ["--project", "barn"]] {
        let arguments = [&["findings", "--session", fixtures::SESSION][..], &filter].concat();
        let output = run(&installation, &arguments);
        assert_eq!(output.status.code(), Some(2), "{filter:?}");
        assert!(output.stdout.is_empty());
    }
    let empty = failed(&["findings", "--session", ""], 2);
    assert!(
        empty.starts_with("error: the session ID is empty\nGive one: `lustrum findings --session ID`.")
            && empty.contains("`lustrum.exe findings --session \"$"),
        "{empty}"
    );
    assert_eq!(
        failed(&["findings", "--session", UNKNOWN], 4),
        "error: there is no such session\nCheck the session ID, and `lustrum status`.\n"
    );
    failed(&["findings", "--project", "shed"], 4);
    failed(&["findings", "--source", "shed"], 4);
}
