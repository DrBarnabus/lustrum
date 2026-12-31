use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::Path,
    process::Output,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::{
    commands::shown_in_a_terminal,
    failure_of,
    fixtures::{self, But, Main, Subagent},
    installation::Installation,
    success_of,
};

const PATIENCE: Duration = Duration::from_secs(60);
const SECOND_SESSION: &str = "5e550000-0000-4000-8000-000000000002";
const THIRD_SESSION: &str = "5e550000-0000-4000-8000-000000000003";

/// Each call costs $0.042: 1,000 input, 2,000 output, 10,000 cache read and 1,000 written for an hour.
pub const PRICES: &str = "[prices.models.\"claude-alder-9\"]\ninput = 3.0\noutput = 15.0\ncache_read = 0.3\n\
                      cache_write_5m = 3.75\ncache_write_1h = 6.0\n";

pub fn made_up(path: &str) -> String {
    if cfg!(windows) {
        format!(r"C:\lustrum-made-up\{}", path.replace('/', r"\"))
    } else {
        format!("/lustrum-made-up/{path}")
    }
}

fn worktree() -> String {
    made_up("b/orchard/.claude/worktrees/pears")
}

/// A record as it would be written in another folder, on another branch and day, by another session.
pub fn moved(record: &str, session: &str, directory: &str, branch: &str, day: &str) -> String {
    let directory = serde_json::to_string(directory).unwrap();
    record
        .replace(fixtures::SESSION, session)
        .replace(r#""C:\\dev\\orchard""#, &directory)
        .replace(r#""gitBranch":"feature/pears""#, &format!(r#""gitBranch":"{branch}""#))
        .replace("2026-03-02T", &format!("{day}T"))
}

pub fn usual() -> String {
    fixtures::usage(1_000, 2_000, 10_000, 0, 1_000, 0)
}

fn without_skill(record: &str) -> String {
    record.but(r#""attributionSkill":"prune-trees","#, "")
}

/// Three sessions on three days, in two projects called `orchard` and one called `barn`:
///
/// - the 2nd of March in `a/orchard` on `main`: three calls of the main thread, which call `Bash` for 9s by an exact
///   start, `Read` for 2s without one, and a `Bash` that is denied, and two calls of a subagent. 16s and 30s of work.
/// - the 3rd in `barn` on `feature/pears`: one call of 100 input and 200 output tokens to a model without a price. 5s.
/// - the 4th in a worktree of `b/orchard` on `main`: one call. 7s.
fn installation() -> Installation {
    installation_with_barn_at(&made_up("barn"))
}

fn installation_with_barn_at(barn: &str) -> Installation {
    let installation = Installation::collecting();
    let claude = installation.folder("claude");
    let write = |path: String, records: &[String]| {
        let path = claude.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, records.join("\n") + "\n").unwrap();
    };

    let first = |record: String| moved(&record, fixtures::SESSION, &made_up("a/orchard"), "main", "2026-03-02");
    let shell = fixtures::tool_use("toolu_1", "Bash", &fixtures::shell_input());
    let read = fixtures::tool_use("toolu_2", "Read", r#"{"file_path":"/srv/orchard/pears.rs"}"#);
    let denied = fixtures::tool_use("toolu_3", "Bash", &fixtures::shell_input());
    write(
        format!("projects/a-orchard/{}.jsonl", fixtures::SESSION),
        &[
            fixtures::title("Prune the orchard"),
            Main.prompt(0, "p1"),
            Main.reply_with(1, "msg_1", &shell, &usual()),
            fixtures::call_started(2, "toolu_1"),
            Main.shell_result(11, "p1", "toolu_1"),
            Main.reply_with(12, "msg_2", &read, &usual()),
            Main.failed_result(14, "p1", "toolu_2", ""),
            Main.reply_with(15, "msg_3", &denied, &usual()),
            Main.failed_result(16, "p1", "toolu_3", r#""toolDenialKind":"permission-rule","#),
        ]
        .map(first),
    );
    let agent = format!(
        "projects/a-orchard/{}/subagents/agent-{}",
        fixtures::SESSION,
        fixtures::AGENT
    );
    write(
        format!("{agent}.jsonl"),
        &[
            without_skill(&Subagent.reply_with(100, "msg_4", &fixtures::text(), &usual())),
            without_skill(&Subagent.reply_with(130, "msg_5", &fixtures::text(), &usual())),
        ]
        .map(first),
    );
    write(format!("{agent}.meta.json"), &[fixtures::agent_metadata()]);

    let unpriced =
        without_skill(&Main.reply_with(205, "msg_6", &fixtures::text(), &fixtures::usage(100, 200, 0, 0, 0, 0)))
            .but(r#""model":"claude-alder-9""#, r#""model":"claude-larch-9""#);
    write(
        format!("projects/barn/{SECOND_SESSION}.jsonl"),
        &[Main.prompt(200, "p2"), unpriced]
            .map(|record| moved(&record, SECOND_SESSION, barn, "feature/pears", "2026-03-03")),
    );
    write(
        format!("projects/b-orchard/{THIRD_SESSION}.jsonl"),
        &[
            Main.prompt(300, "p3"),
            Main.reply_with(307, "msg_7", &fixtures::text(), &usual()),
        ]
        .map(|record| moved(&record, THIRD_SESSION, &worktree(), "main", "2026-03-04")),
    );

    let config = format!("[[source]]\nname = 'home'\npath = '{}'\n{PRICES}", claude.display());
    fs::write(installation.folder("config.toml"), config).unwrap();
    wait_for_the_import(&installation);
    installation
}

pub fn wait_for_the_import(installation: &Installation) {
    let started = Instant::now();
    loop {
        let status = success_of(&run(installation, &["status", "--json"]));
        if status.contains(r#""up_to_date_since":""#) {
            return;
        }
        assert!(started.elapsed() < PATIENCE, "{status}");
        thread::sleep(Duration::from_millis(50));
    }
}

pub fn run(installation: &Installation, arguments: &[&str]) -> Output {
    installation.lustrum(arguments).env("TZ", "UTC").output().unwrap()
}

/// What `report` prints for everything up to the 5th of March.
#[track_caller]
fn report(installation: &Installation, arguments: &[&str]) -> String {
    let period = ["report", "--since", "2026-03-01", "--until", "2026-03-05"];
    success_of(&run(installation, &[&period[..], arguments].concat()))
}

#[track_caller]
fn json_report(installation: &Installation, arguments: &[&str]) -> Value {
    let text = report(installation, &[arguments, &["--json"]].concat());
    let mut object: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(*at(&object, "/schema_version"), 2);
    object.pointer_mut("/report").unwrap().take()
}

#[track_caller]
pub fn at<'a>(value: &'a Value, place: &str) -> &'a Value {
    value.pointer(place).unwrap()
}

fn items(report: &Value) -> &[Value] {
    at(report, "/rows/items").as_array().unwrap()
}

/// One value of each row, with the row's cost in dollars.
fn costs(report: &Value, name: &str) -> Vec<(Value, Value)> {
    items(report)
        .iter()
        .map(|row| (row.pointer(name).unwrap().clone(), at(row, "/cost_usd").clone()))
        .collect()
}

pub fn a_report_has_every_dimension_in_all_three_outputs() {
    let installation = installation();

    for (by, rows) in [
        ("day", 5),
        ("project", 3),
        ("branch", 3),
        ("model", 2),
        ("skill", 2),
        ("subagent", 2),
        ("tool", 2),
        ("session", 3),
    ] {
        let plain = report(&installation, &["--by", by]);
        assert!(
            plain.starts_with("2026-03-01 to 2026-03-05 (UTC)") && plain.contains(&format!("\nby {by}:\n")),
            "{plain}"
        );
        assert!(!plain.contains('\u{1b}') && !plain.contains("  "), "{plain}");
        let total = plain.lines().filter(|line| line.starts_with("total\t")).count();
        assert_eq!(total, 1, "{plain}");

        let empty_days_are_said = plain.ends_with("\n2 days without usage left out\n");
        assert_eq!(empty_days_are_said, by == "day", "{plain}");

        let json = json_report(&installation, &["--by", by]);
        assert_eq!(*at(&json, "/by"), by);
        assert_eq!(*at(&json, "/rows/total"), rows, "{json}");
        assert_eq!(items(&json).len(), rows, "{json}");

        let shown = shown_in_a_terminal(&installation, &["report", "--by", by, "--since", "all"], "total");
        let column = if by == "tool" { "failure rate" } else { "hit rate" };
        assert!(shown.contains(column) && !shown.contains('\t'), "{shown:?}");
    }
}

pub fn a_report_adds_up_what_was_used() {
    let installation = installation();

    let by_day = report(&installation, &["--by", "day"]);
    assert_eq!(
        by_day,
        "2026-03-01 to 2026-03-05 (UTC), API-equivalent cost\n\
         by day:\n\
         day\tcost\tinput\toutput\tcache read\twrite 5m\twrite 1h\thit rate\tunpriced\tsessions\tactive\n\
         2026-03-02\t$0.21\t5K\t10K\t50K\t0\t5K\t83.3%\t0\t1\t46.0s\n\
         2026-03-03\t-\t100\t200\t0\t0\t0\t0.0%\t300\t1\t5.00s\n\
         2026-03-04\t$0.04\t1K\t2K\t10K\t0\t1K\t83.3%\t0\t1\t7.00s\n\
         total\t$0.25\t6.1K\t12K\t60K\t0\t6K\t83.2%\t300\t3\t58.0s\n\
         300 tokens have no known price and aren't in any cost. `lustrum prices list` shows the prices\n\
         2 days without usage left out\n"
    );
    let by_day = json_report(&installation, &["--by", "day"]);
    assert_eq!(*at(&by_day, "/rows/total"), 5);
    assert_eq!(*at(&by_day, "/rows/items/0/total_tokens"), 0);

    let by_project = json_report(&installation, &["--by", "project"]);
    assert_eq!(
        costs(&by_project, "/project/path"),
        [
            (json!(made_up("a/orchard")), json!(0.21)),
            (json!(made_up("b/orchard")), json!(0.042)),
            (json!(made_up("barn")), Value::Null),
        ]
    );
    let by_branch = json_report(&installation, &["--by", "branch"]);
    assert_eq!(
        costs(&by_branch, "/branch"),
        [
            (json!("main"), json!(0.21)),
            (json!("main"), json!(0.042)),
            (json!("feature/pears"), Value::Null),
        ]
    );
    let by_skill = json_report(&installation, &["--by", "skill"]);
    assert_eq!(
        costs(&by_skill, "/skill"),
        [(json!("prune-trees"), json!(0.168)), (Value::Null, json!(0.084))]
    );
    let by_subagent = json_report(&installation, &["--by", "subagent"]);
    assert_eq!(
        costs(&by_subagent, "/subagent"),
        [
            (Value::Null, json!(0.168)),
            (json!({ "type": "general-purpose" }), json!(0.084))
        ]
    );

    let text = report(&installation, &["--by", "project"]);
    let orchard = format!("orchard ({})\t$0.21\t", made_up("a/orchard"));
    assert!(text.contains(&orchard) && text.contains("\nbarn\t-\t"), "{text}");
}

pub fn a_report_as_json_has_these_fields() {
    let installation = installation();

    let json = report(&installation, &["--by", "model", "--json"]);

    let usage = |cost, unpriced, total, input, output, read, write, hit_rate, sessions, active| {
        format!(
            r#""cost_usd":{cost},"unpriced_tokens":{unpriced},"total_tokens":{total},"input_tokens":{input},"output_tokens":{output},"thinking_tokens":0,"cache_read_tokens":{read},"cache_write_5m_tokens":0,"cache_write_1h_tokens":{write},"cache_hit_rate":{hit_rate},"sessions":{sessions},"active_ms":{active}"#
        )
    };
    let total = usage(
        "0.252",
        300,
        84_300,
        6_100,
        12_200,
        60_000,
        6_000,
        "0.8321775312066574",
        3,
        58_000,
    );
    let alder = usage(
        "0.252",
        0,
        84_000,
        6_000,
        12_000,
        60_000,
        6_000,
        "0.8333333333333334",
        2,
        53_000,
    );
    let larch = usage("null", 300, 300, 100, 200, 0, 0, "0.0", 1, 5_000);
    assert_eq!(
        json,
        format!(
            concat!(
                r#"{{"schema_version":2,"report":{{"by":"model","period":{{"first":"2026-03-01","last":"2026-03-05"}},"#,
                r#""time_zone":"UTC","filter":{{"projects":[],"branches":[],"worktrees":[],"models":[],"sources":[]}},"#,
                r#""is_importing":false,"cost_basis":"api_equivalent","totals":{{{}}},"rows":{{"total":2,"is_complete":true,"items":["#,
                r#"{{"model":"claude-alder-9",{}}},{{"model":"claude-larch-9",{}}}]}},"omitted_unpriced_tokens":0}}}}"#,
                "\n"
            ),
            total, alder, larch
        )
    );
}

pub fn a_report_by_session_has_the_id_and_the_numbers_of_each() {
    let installation = installation();

    let text = report(&installation, &["--by", "session"]);
    assert_eq!(
        text,
        "2026-03-01 to 2026-03-05 (UTC), API-equivalent cost\n\
         by session:\n\
         session\tstarted\tcost\ttokens\thit rate\tunpriced\tsubagents\tactive\tproject\ttitle\n\
         5e550000-0000-4000-8000-000000000001\t2026-03-02 10:00\t$0.21\t70K\t83.3%\t0\t1\t46.0s\torchard\tPrune the orchard\n\
         5e550000-0000-4000-8000-000000000003\t2026-03-04 10:05\t$0.04\t14K\t83.3%\t0\t0\t7.00s\torchard\t(none)\n\
         5e550000-0000-4000-8000-000000000002\t2026-03-03 10:03\t-\t300\t0.0%\t300\t0\t5.00s\tbarn\t(none)\n\
         total\t\t$0.25\t84K\t83.2%\t300\t\t58.0s\t\t\n\
         300 tokens have no known price and aren't in any cost. `lustrum prices list` shows the prices\n"
    );

    let json = json_report(&installation, &["--by", "session"]);
    assert_eq!(*at(&json, "/by"), "session");
    assert_eq!(*at(&json, "/cost_basis"), "api_equivalent");
    let by_model = json_report(&installation, &["--by", "model"]);
    assert_eq!(at(&json, "/totals"), at(&by_model, "/totals"));
    assert_eq!(
        *at(&json, "/rows/items/0"),
        json!({
            "session": { "agent_type": "claude-code", "id": fixtures::SESSION },
            "title": "Prune the orchard",
            "project": { "name": "orchard", "path": made_up("a/orchard"), "host": null },
            "started_at": "2026-03-02T10:00:00.25Z",
            "cost_usd": 0.21, "unpriced_tokens": 0, "total_tokens": 70_000, "input_tokens": 5_000,
            "output_tokens": 10_000, "thinking_tokens": 0, "cache_read_tokens": 50_000, "cache_write_5m_tokens": 0,
            "cache_write_1h_tokens": 5_000, "cache_hit_rate": 0.833_333_333_333_333_4,
            "subagents": 1, "active_ms": 46_000,
        })
    );

    let id = at(&json, "/rows/items/0/session/id").as_str().unwrap();
    let of_one = success_of(&run(&installation, &["session", id]));
    assert!(of_one.starts_with("title: Prune the orchard\n"), "{of_one}");
}

pub fn a_limit_keeps_the_sessions_with_the_highest_cost() {
    let installation = installation();

    let text = report(&installation, &["--by", "session", "--limit", "1"]);
    assert!(text.contains("\n5e550000-0000-4000-8000-000000000001\t"), "{text}");
    assert!(
        !text.contains(SECOND_SESSION) && !text.contains(THIRD_SESSION),
        "{text}"
    );
    for line in [
        "\n(2 more sessions, counted in the total; --limit shows more)\n",
        ", 300 of them in rows that aren't shown. ",
        "\ntotal\t\t$0.25\t",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }

    let json = json_report(&installation, &["--by", "session", "--limit", "1"]);
    assert_eq!(*at(&json, "/rows/total"), 3);
    assert_eq!(*at(&json, "/rows/is_complete"), false);
    assert_eq!(items(&json).len(), 1);
    assert_eq!(*at(&json, "/omitted_unpriced_tokens"), 300);
}

/// Two sessions of the 2nd of March that go on into the 3rd:
///
/// - on `night`, a call of `Bash` with an exact start at 23:50, whose result comes at 00:15.
/// - on `main`, a message on each day, and on the 3rd another one 5s later to a model without a price.
fn installation_past_midnight() -> Installation {
    let installation = Installation::collecting();
    let claude = installation.folder("claude");
    fs::create_dir_all(claude.join("projects/orchard")).unwrap();
    let write = |session: &str, branch: &str, records: &[(&str, u32, String)]| {
        let records: Vec<_> = records
            .iter()
            .map(|(time, second, record)| {
                let record = record.replace(&fixtures::at(*second), &format!("{time}.250Z"));
                moved(&record, session, &made_up("orchard"), branch, "2026-03-02")
            })
            .collect();
        let path = claude.join(format!("projects/orchard/{session}.jsonl"));
        fs::write(path, records.join("\n") + "\n").unwrap();
    };
    let shell = fixtures::tool_use("toolu_1", "Bash", &fixtures::shell_input());
    write(
        SECOND_SESSION,
        "night",
        &[
            ("2026-03-02T23:49:59", 1, Main.reply_with(1, "msg_1", &shell, &usual())),
            ("2026-03-02T23:50:00", 2, fixtures::call_started(2, "toolu_1")),
            ("2026-03-03T00:15:00", 3, Main.shell_result(3, "p1", "toolu_1")),
        ],
    );
    let unpriced = Main
        .reply_with(6, "msg_4", &fixtures::text(), &fixtures::usage(100, 200, 0, 0, 0, 0))
        .but(r#""model":"claude-alder-9""#, r#""model":"claude-larch-9""#);
    write(
        THIRD_SESSION,
        "main",
        &[
            (
                "2026-03-02T12:00:00",
                4,
                Main.reply_with(4, "msg_2", &fixtures::text(), &usual()),
            ),
            (
                "2026-03-03T09:00:00",
                5,
                Main.reply_with(5, "msg_3", &fixtures::text(), &usual()),
            ),
            ("2026-03-03T09:00:05", 6, unpriced),
        ],
    );
    let config = format!("[[source]]\nname = 'home'\npath = '{}'\n{PRICES}", claude.display());
    fs::write(installation.folder("config.toml"), config).unwrap();
    wait_for_the_import(&installation);
    installation
}

pub fn a_period_and_a_filter_cut_the_numbers_of_a_session() {
    let installation = installation_past_midnight();
    let rows = |arguments: &[&str]| {
        let text = success_of(&run(
            &installation,
            &[&["report", "--by", "session"][..], arguments].concat(),
        ));
        let rows = text.lines().skip_while(|line| !line.starts_with("session\t")).skip(1);
        rows.map(str::to_owned).collect::<Vec<_>>()
    };
    let next_day = ["--since", "2026-03-03", "--until", "2026-03-03"];
    let at_work = "the total also has the time of a session that was at work without a message in this selection, such \
                   as one from before";
    let unpriced = "300 tokens have no known price and aren't in any cost. `lustrum prices list` shows the prices";

    let both_days = rows(&["--since", "all", "--until", "2026-03-03", "--branch", "main"]);
    assert_eq!(
        both_days.first().unwrap(),
        "5e550000-0000-4000-8000-000000000003\t2026-03-02 12:00\t$0.08\t28K\t83.0%\t300\t0\t5.00s\torchard\t(none)"
    );
    assert_eq!(
        rows(&next_day),
        [
            "5e550000-0000-4000-8000-000000000003\t2026-03-02 12:00\t$0.04\t14K\t82.6%\t300\t0\t5.00s\torchard\t(none)",
            "total\t\t$0.04\t14K\t82.6%\t300\t\t15m 5s\t\t",
            at_work,
            unpriced,
        ]
    );
    let of_a_model = rows(&["--since", "all", "--model", "claude-larch-9"]);
    assert_eq!(
        of_a_model.first().unwrap(),
        "5e550000-0000-4000-8000-000000000003\t2026-03-02 12:00\t-\t300\t0.0%\t300\t0\t0s\torchard\t(none)"
    );
    assert_eq!(
        rows(&[&next_day[..], &["--branch", "night"]].concat()),
        ["total\t\t$0.00\t0\t-\t\t15m 0s\t\t", at_work]
    );
}

pub fn rows_and_total_add_up_while_a_session_is_being_written() {
    let installation = installation();
    let path = installation
        .folder("claude")
        .join(format!("projects/b-orchard/{THIRD_SESSION}.jsonl"));
    let is_done = AtomicBool::new(false);

    let seen = thread::scope(|scope| {
        scope.spawn(|| {
            for number in 0..2_000 {
                if is_done.load(Ordering::Relaxed) {
                    break;
                }
                let reply = Main.reply_with(308, &format!("msg_new_{number}"), &fixtures::text(), &usual());
                let reply = moved(&reply, THIRD_SESSION, &worktree(), "main", "2026-03-04");
                // Windows only tells of a change once the file is closed.
                let mut transcript = fs::File::options().append(true).open(&path).unwrap();
                transcript.write_all((reply + "\n").as_bytes()).unwrap();
                drop(transcript);
                thread::sleep(Duration::from_millis(10));
            }
        });
        let mut seen = BTreeSet::new();
        let started = Instant::now();
        while seen.len() < 5 && started.elapsed() < PATIENCE {
            let output = run(
                &installation,
                &["report", "--by", "session", "--since", "all", "--json"],
            );
            let json: Value = serde_json::from_slice(&output.stdout).unwrap();
            let report = at(&json, "/report");
            for name in ["total_tokens", "unpriced_tokens", "cache_read_tokens"] {
                let rows = items(report).iter().map(|row| row[name].as_u64().unwrap()).sum::<u64>();
                assert_eq!(*at(report, &format!("/totals/{name}")), rows, "{name}");
            }
            assert_eq!(at(report, "/totals/sessions"), at(report, "/rows/total"));
            seen.insert(at(report, "/totals/total_tokens").as_u64().unwrap());
        }
        is_done.store(true, Ordering::Relaxed);
        seen.len()
    });

    assert!(seen >= 5, "only {seen} different totals");
}

pub fn tool_calls_are_reported_without_a_cost() {
    let installation = installation();

    let text = report(&installation, &["--by", "tool"]);
    assert_eq!(
        text,
        "2026-03-01 to 2026-03-05 (UTC)\n\
         by tool:\n\
         tool\tcalls\tfailed\tfailure rate\tdenied\tp50\tp95\texact calls\texact p50\texact p95\ttime\tresults\tlargest\n\
         Bash\t2\t0\t0.0%\t1\t9.00s\t9.00s\t1\t9.00s\t9.00s\t9.00s\t25 B\t25 B\n\
         Read\t1\t1\t100.0%\t0\t2.00s*\t2.00s*\t0\t-\t-\t2.00s*\t25 B\t25 B\n\
         total\t3\t1\t50.0%\t1\t2.00s*\t9.00s*\t1\t9.00s\t9.00s\t11.0s*\t50 B\t25 B\n\
         * may include waiting for permission or for earlier calls\n"
    );

    let json = json_report(&installation, &["--by", "tool"]);
    assert_eq!(
        *at(&json, "/totals"),
        json!({
            "calls": 3, "succeeded": 1, "failed": 1, "denied": 1, "unfinished": 0, "failure_rate": 0.5,
            "total_ms": 11_000, "p50_ms": 2_000, "p95_ms": 9_000, "exactly_timed_calls": 1,
            "exact_p50_ms": 9_000, "exact_p95_ms": 9_000,
            "may_include_waiting": true, "result_bytes": 50, "largest_result_bytes": 25,
        })
    );
    let bash = at(&json, "/rows/items/0");
    assert_eq!(
        (
            at(bash, "/tool"),
            at(bash, "/kind"),
            at(bash, "/mcp_server"),
            at(bash, "/may_include_waiting")
        ),
        (&json!("Bash"), &json!("shell"), &Value::Null, &json!(false))
    );
    assert!(json.get("cost_basis").is_none(), "{json}");
}

pub fn a_filter_chooses_what_is_counted() {
    let installation = installation();
    let total_cost = |arguments: &[&str]| {
        let json = json_report(&installation, &[&["--by", "model"], arguments].concat());
        at(&json, "/totals/cost_usd").clone()
    };
    let path = made_up("b/orchard");
    let worktree = worktree();
    let spelled_otherwise = if cfg!(windows) {
        format!("c{}/", worktree.replace('\\', "/").trim_start_matches('C'))
    } else {
        format!("{worktree}/../pears/")
    };

    for (arguments, cost) in [
        (vec!["--branch", "main"], json!(0.252)),
        (vec!["--branch", "feature/pears"], Value::Null),
        (vec!["--branch", "main", "--branch", "feature/pears"], json!(0.252)),
        (vec!["--worktree", &worktree], json!(0.042)),
        (vec!["--worktree", &spelled_otherwise], json!(0.042)),
        (vec!["--worktree", ""], json!(0.21)),
        (vec!["--model", "claude-alder-9"], json!(0.252)),
        (vec!["--model", "claude-larch-9"], Value::Null),
        (vec!["--source", "home"], json!(0.252)),
        (vec!["--project", "barn"], Value::Null),
        (vec!["--project", &path], json!(0.042)),
        (vec!["--project", "barn", "--project", &path], json!(0.042)),
    ] {
        assert_eq!(total_cost(&arguments), cost, "{arguments:?}");
    }

    let chosen = json_report(&installation, &["--by", "day", "--project", "barn"]);
    assert_eq!(
        *at(&chosen, "/filter/projects"),
        json!([{ "name": "barn", "path": made_up("barn"), "host": null }])
    );
    let text = report(&installation, &["--by", "day", "--branch", "main"]);
    assert!(text.contains("\nonly: branch main\n"), "{text}");
}

pub fn projects_of_one_name_all_count_and_that_is_said() {
    let installation = installation();

    let output = run(
        &installation,
        &[
            "report",
            "--by",
            "project",
            "--since",
            "all",
            "--project",
            "Orchard",
            "--json",
        ],
    );

    let notes = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{notes}");
    assert_eq!(
        notes,
        format!(
            "warning: 2 projects are named Orchard, and all of them count: {}, {}\n",
            made_up("a/orchard"),
            made_up("b/orchard")
        )
    );
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(*at(&json, "/report/totals/cost_usd"), 0.252);
    assert_eq!(*at(&json, "/report/rows/total"), 2);
}

pub fn a_folder_inside_a_project_means_it_and_that_is_said() {
    let folder = tempfile::tempdir().unwrap();
    let barn = fs::canonicalize(folder.path()).unwrap().join("barn");
    fs::create_dir_all(barn.join("src")).unwrap();
    let barn = barn.to_str().unwrap().trim_start_matches(r"\\?\").to_owned();
    let inside = Path::new(&barn).join("src").display().to_string();
    let installation = installation_with_barn_at(&barn);
    let counting = |project: &str| {
        let arguments = ["report", "--by", "model", "--since", "all", "--project", project];
        run(&installation, &arguments)
    };

    let output = counting(&inside);

    let note = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{note}");
    assert_eq!(note, format!("warning: {inside} is inside {barn}, so that counts\n"));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(&format!("\nonly: project barn ({barn})\n")), "{text}");
    assert!(
        text.contains("\nclaude-larch-9\t") && !text.contains("claude-alder-9"),
        "{text}"
    );

    let error = failure_of(&counting(&format!("{inside}-not")), 4);
    assert!(error.starts_with("error: there is no project with"), "{error}");
}

pub fn an_unknown_project_is_not_found() {
    let installation = installation();

    let error = failure_of(&run(&installation, &["report", "--by", "day", "--project", "shed"]), 4);

    assert_eq!(
        error,
        "error: there is no project with the name or path shed\n\
         `lustrum report --by project --since all` lists the projects.\n"
    );
}

pub fn a_report_of_nothing_says_that_nothing_matched() {
    let installation = installation();

    for by in ["day", "model", "tool", "session"] {
        for arguments in [["--model", "claude-fir-1"], ["--branch", "nowhere"]] {
            let text = report(&installation, &[&["--by", by][..], &arguments].concat());

            assert!(
                text.contains("\nnothing matched: no ") && !text.contains("by "),
                "{text}"
            );
        }
    }
    let json = json_report(&installation, &["--by", "model", "--model", "claude-fir-1"]);
    assert_eq!(
        *at(&json, "/rows"),
        json!({ "total": 0, "is_complete": true, "items": [] })
    );
    assert_eq!(*at(&json, "/totals/total_tokens"), 0);

    let before = success_of(&run(
        &installation,
        &["report", "--by", "day", "--since", "all", "--until", "2026-01-31"],
    ));
    assert!(before.contains("nothing matched"), "{before}");
}

pub fn a_limit_by_day_keeps_the_latest_days() {
    let installation = installation();

    let text = report(&installation, &["--by", "day", "--limit", "2"]);
    let days: Vec<_> = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(first, _)| first)
        .collect();
    assert_eq!(days, ["day", "2026-03-03", "2026-03-04", "total"], "{text}");
    assert!(
        text.contains("\n(1 earlier day, counted in the total; --limit shows more)\n"),
        "{text}"
    );
    assert!(text.ends_with("\n2 days without usage left out\n"), "{text}");

    let json = json_report(&installation, &["--by", "project", "--limit", "1"]);
    assert_eq!(*at(&json, "/rows/total"), 3);
    assert_eq!(*at(&json, "/rows/is_complete"), false);
    assert_eq!(costs(&json, "/project/name"), [(json!("orchard"), json!(0.21))]);
    assert_eq!(*at(&json, "/totals/sessions"), 3);
}

pub fn an_unknown_source_is_not_found_unless_something_counted() {
    let installation = installation();

    let error = failure_of(&run(&installation, &["report", "--by", "day", "--source", "barn"]), 4);
    assert_eq!(
        error,
        "error: no source named barn is configured, and nothing that matches was collected from it in this period\n\
         Try --since all, without --until. The sources are: home\n"
    );

    let output = run(
        &installation,
        &[
            "report", "--by", "model", "--since", "all", "--source", "home", "--source", "barn",
        ],
    );
    let warning = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{warning}");
    assert!(
        warning.starts_with("warning: no source named barn is configured"),
        "{warning}"
    );
}

pub fn dates_that_cannot_be_and_an_empty_source_are_refused() {
    let installation = installation();

    for arguments in [["--until", "2026-01-31"], ["--source", ""]] {
        let output = run(&installation, &[&["report", "--by", "day"][..], &arguments].concat());

        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {error}");
        assert!(output.stdout.is_empty() && !error.is_empty());
    }
}

pub fn unpriced_usage_in_rows_that_are_cut_off_is_said() {
    let installation = installation();

    let text = report(&installation, &["--by", "project", "--limit", "1"]);
    assert!(text.contains(", 300 of them in rows that aren't shown. "), "{text}");
    let orchard = format!("orchard ({})\t", made_up("a/orchard"));
    assert!(text.contains(&orchard), "{text}");

    let json = json_report(&installation, &["--by", "project", "--limit", "1"]);
    assert_eq!(*at(&json, "/omitted_unpriced_tokens"), 300);
}

pub fn a_source_that_was_removed_is_found_in_the_periods_that_it_has_data_in() {
    let installation = installation();
    fs::write(installation.folder("config.toml"), format!("source = []\n{PRICES}")).unwrap();
    success_of(&run(&installation, &["service", "stop"]));
    let from_home = |period: &[&str]| {
        let arguments = [&["report", "--by", "model", "--source", "home"][..], period].concat();
        run(&installation, &arguments)
    };

    let error = failure_of(&from_home(&[]), 4);
    assert_eq!(
        error,
        "error: no source named home is configured, and nothing that matches was collected from it in this period\n\
         Try --since all, without --until. No source is configured.\n"
    );

    let output = from_home(&["--since", "all"]);
    let warning = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{warning}");
    assert!(
        warning.starts_with("warning: no source named home is configured"),
        "{warning}"
    );
    assert!(String::from_utf8(output.stdout).unwrap().contains("\ntotal\t$0.25\t"));
}
