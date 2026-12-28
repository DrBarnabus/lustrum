use lustrum_model::{
    ConfigurationProblem, ConfigurationProblemKind, ConfigurationStatus, ConfigurationWarning,
    ConfigurationWarningKind, Defect, FirstOf, Following, MalformedLines, Measure, Place, PollReason,
    PriceCheckProblem, PricesProblem, PricesStatus, Remaining, ServiceFolders, ServiceStatus, SessionKey, SourceMode,
    SourceState, SourceStatus, StoringFailure, StoringFailureReason, UnknownType, Unreadable, UnreadableError,
    WaitingConfiguration, WaitingReason,
};

use super::*;
use crate::output;

/// 2026-12-28T09:30:00Z.
const AT: i64 = 1_798_450_200_000;

fn healthy() -> ServiceStatus {
    ServiceStatus {
        program_version: "0.1.0".to_owned(),
        protocol_version: 1,
        database_version: 3,
        folders: ServiceFolders {
            state: "/home/sam/.local/state/lustrum".to_owned(),
            config: "/home/sam/.config/lustrum".to_owned(),
            data: "/home/sam/.local/share/lustrum".to_owned(),
            default_source: "/home/sam/.claude".to_owned(),
        },
        configuration: ConfigurationStatus {
            problem: None,
            waiting: None,
            warnings: FirstOf::new(Vec::new().into_iter()),
        },
        sources: vec![SourceStatus {
            name: "default".to_owned(),
            path: "/home/sam/.claude".to_owned(),
            mode: SourceMode::Auto,
            state: Some(SourceState::Online),
            following: Some(Following::Watching),
            has_sessions_folder: Some(true),
            up_to_date_since: Some(AT),
            reindexing_since: None,
            remaining: Some(Remaining::default()),
            unreadable: FirstOf::new(Vec::new().into_iter()),
            unrecognised_files: FirstOf::new(Vec::new().into_iter()),
            malformed_lines: Vec::new(),
            unknown_types: FirstOf::new(Vec::new().into_iter()),
        }],
        defects: Some(FirstOf::new(Vec::new().into_iter())),
        prices: PricesStatus {
            auto_update: false,
            is_paused: false,
            checking_since: None,
            checked_at: None,
            changed_at: None,
            problem: None,
            skipped_models: FirstOf::new(Vec::new().into_iter()),
        },
        storing_failure: None,
    }
}

fn unwell() -> ServiceStatus {
    let mut status = healthy();
    status.configuration = ConfigurationStatus {
        problem: Some(ConfigurationProblem {
            since: AT,
            kind: ConfigurationProblemKind::Syntax,
            place: Some(Place { line: 3, column: 7 }),
            message: "config.toml can't be understood at line 3, column 7: extra `=`, expected nothing".to_owned(),
        }),
        waiting: Some(WaitingConfiguration {
            since: AT,
            reason: WaitingReason::NamesNoSource,
            takes_effect_at: Some(AT + 60_000),
            message: "config.toml names no source any more. The sources from before are followed for now, and then \
                      the user's own Claude Code folder is collected instead"
                .to_owned(),
        }),
        warnings: FirstOf::new(
            vec![ConfigurationWarning {
                kind: ConfigurationWarningKind::UnknownKey,
                place: Some(Place { line: 4, column: 1 }),
                message: "config.toml has a key that isn't known and has no effect at line 4, column 1: \
                          source.0.colour"
                    .to_owned(),
            }]
            .into_iter(),
        ),
    };
    let source = &mut status.sources[0];
    source.following = Some(Following::Polling(PollReason::MissedChange));
    source.has_sessions_folder = Some(false);
    source.up_to_date_since = None;
    source.reindexing_since = Some(AT);
    source.remaining = Some(Remaining {
        files: 2,
        bytes: 3_500_000,
    });
    source.unreadable = FirstOf::new(
        vec![Unreadable {
            path: "projects/orchard/a.jsonl".to_owned(),
            error: UnreadableError::PermissionDenied,
        }]
        .into_iter(),
    );
    source.unrecognised_files = FirstOf::new(vec!["projects/orchard/notes.txt".to_owned()].into_iter());
    source.malformed_lines = vec![MalformedLines {
        error: "invalid_json".to_owned(),
        lines: 4,
        files: 2,
    }];
    source.unknown_types = FirstOf::new(
        vec![UnknownType {
            of: "record".to_owned(),
            name: None,
            times: 9,
            files: 1,
        }]
        .into_iter(),
    );
    let mut offline = healthy().sources.remove(0);
    offline.name = "wsl".to_owned();
    offline.state = Some(SourceState::Offline);
    offline.following = None;
    offline.has_sessions_folder = None;
    offline.up_to_date_since = None;
    offline.remaining = None;
    status.sources.push(offline);
    status.defects = Some(FirstOf::new(
        vec![Defect {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: "5e550000".to_owned(),
            },
            model: None,
            measure: Measure::CostNanodollars,
            computed: 12,
            recorded: 10,
        }]
        .into_iter(),
    ));
    status.prices = PricesStatus {
        auto_update: true,
        is_paused: true,
        checking_since: Some(AT),
        checked_at: Some(AT),
        changed_at: Some(AT),
        problem: Some(PricesProblem {
            at: AT,
            kind: PriceCheckProblem::TimedOut,
            message: "the download of LiteLLM's price list took too long".to_owned(),
        }),
        skipped_models: FirstOf::new(vec!["claude-a".to_owned(), "claude-b".to_owned()].into_iter()),
    };
    status.storing_failure = Some(StoringFailure {
        since: AT,
        reason: StoringFailureReason::DiskFull,
    });
    status
}

fn lines(status: ServiceStatus, limit: usize) -> Vec<String> {
    let zone = TimeZone::get("Europe/London").unwrap();
    let blocks = blocks(&Status::new(status, limit), &zone);
    let mut lines = Vec::new();
    for block in blocks {
        match block {
            Block::Line(_, line) => lines.push(line),
            Block::Table(table) => {
                lines.push(format!("{}:", table.title));
                for row in table.rows {
                    lines.push(row.into_iter().map(|(_, cell)| cell).collect::<Vec<_>>().join(" | "));
                }
                if table.omitted > 0 {
                    let by = if table.limit_shows_more { " by the limit" } else { "" };
                    lines.push(format!("{} omitted{by}", table.omitted));
                }
            }
        }
    }
    lines
}

#[test]
fn a_service_that_is_well_takes_a_few_lines() {
    assert_eq!(
        lines(healthy(), 10),
        [
            "lustrumd 0.1.0, protocol 1, database 3",
            "no problems",
            "sources:",
            "default | online | watching | up to date since 2026-12-28 09:30 | /home/sam/.claude",
            "prices: not updated automatically",
            "configuration folder: /home/sam/.config/lustrum",
            "data folder: /home/sam/.local/share/lustrum",
            "state folder: /home/sam/.local/state/lustrum",
            "default source folder: /home/sam/.claude",
        ]
    );
}

#[test]
fn the_install_scripts_find_the_table_of_sources_by_its_header() {
    let shell = include_str!("../../../../scripts/install.sh");
    let powershell = include_str!("../../../../scripts/install.ps1");
    let printed = |status| output::plain_text(&blocks(&Status::new(status, 10), &TimeZone::UTC));
    let line_of_table = |text: &str, line| {
        let mut table = text.lines().skip_while(|line| *line != "sources:").skip(1);
        table.nth(line).unwrap().to_owned()
    };
    let state_of_source = |status| {
        let row = line_of_table(&printed(status), 1);
        row.split('\t').nth(1).unwrap().to_owned()
    };
    let mut starting = healthy();
    starting.sources[0].state = None;

    let header = line_of_table(&printed(healthy()), 0);
    let online = state_of_source(healthy());
    let starting = state_of_source(starting);

    assert!(shell.contains(&header.replace('\t', "\\t")));
    assert!(powershell.contains(&header.replace('\t', "`t")));
    assert!(shell.contains(&format!("$state != {online} ")));
    assert!(powershell.contains(&format!("$source.State -ne '{online}'")));
    assert!(shell.contains(&format!("$'\\t{starting}\\t'")));
    assert!(powershell.contains(&format!("$_.State -eq '{starting}'")));
}

#[test]
fn nothing_is_vouched_for_before_the_sources_have_been_read() {
    let mut status = healthy();
    status.sources[0].up_to_date_since = None;

    let lines = lines(status, 10);

    assert!(lines.contains(&"no problems so far".to_owned()), "{lines:?}");
}

#[test]
fn nothing_is_vouched_for_before_defects_have_been_looked_for() {
    let mut status = healthy();
    status.defects = None;

    let lines = lines(status, 10);

    assert!(lines.contains(&"no problems so far".to_owned()), "{lines:?}");
}

#[test]
fn everything_that_is_wrong_is_said_before_the_rest() {
    let lines = lines(unwell(), 10);

    let text = lines.join("\n");
    let sources = lines.iter().position(|line| line == "sources:").unwrap();
    for wrong in [
        "- config.toml can't be understood at line 3, column 7: extra `=`, expected nothing (since 2026-12-28 09:30). Fix",
        "- config.toml names no source any more. The sources from before are followed for now, and then the user's",
        "- config.toml has a key that isn't known and has no effect at line 4, column 1: source.0.colour",
        "- nothing can be stored since 2026-12-28 09:30: the disk is full.",
        "- source wsl is offline.",
        "- source default has no sessions yet.",
        "- the download of LiteLLM's price list took too long (at 2026-12-28 09:30). The prices",
        "- the listed price of 2 models can't be right, so they kept the old one: claude-a, claude-b",
        "- prices aren't updated until",
        "projects/orchard/a.jsonl | permission denied",
        "projects/orchard/notes.txt",
        "4 | 2 | invalid json",
        "record | - | 9 | 1",
        "5e550000 | - | cost nanodollars | 12 | 10",
    ] {
        let found = lines.iter().position(|line| line.starts_with(wrong));
        assert!(found.is_some_and(|found| found < sources), "{wrong}\n{text}");
    }
    assert!(!text.contains("no problems"), "{text}");
    assert!(
        text.contains("importing, 2 files (3.5 MB) left; reindexing since 2026-12-28 09:30"),
        "{text}"
    );
    assert!(text.contains("polling (missed change)"), "{text}");
    assert!(text.contains("wsl | offline | - | -"), "{text}");
    assert!(
        text.contains("prices: updated every 24 hours, being downloaded now, last downloaded"),
        "{text}"
    );
}

#[test]
fn a_long_list_says_how_many_rows_it_leaves_out_and_whether_the_limit_left_them_out() {
    let mut status = healthy();
    status.sources[0].unrecognised_files = FirstOf::new((0..130).map(|file| format!("{file}.txt")));

    let cut = lines(status.clone(), 2);
    let all_that_the_service_gives = lines(status, 200);

    assert!(
        cut.windows(3)
            .any(|lines| lines == ["0.txt", "1.txt", "128 omitted by the limit"]),
        "{cut:?}"
    );
    assert!(
        all_that_the_service_gives.contains(&"30 omitted".to_owned()),
        "{all_that_the_service_gives:?}"
    );
}

#[test]
fn one_of_something_is_not_called_many() {
    let mut status = healthy();
    status.sources[0].up_to_date_since = None;
    status.sources[0].remaining = Some(Remaining { files: 1, bytes: 10 });
    status.prices.skipped_models = FirstOf::new(vec!["claude-a".to_owned()].into_iter());

    let text = lines(status, 10).join("\n");

    assert!(text.contains("importing, 1 file (10 B) left"), "{text}");
    assert!(
        text.contains("the listed price of 1 model can't be right, so it kept"),
        "{text}"
    );
}

/// A change here is a change that whoever reads the output can notice, which may need a new schema version.
#[test]
fn the_json_is_as_it_was() {
    let json = output::json_text("status", &Status::new(unwell(), 1));

    let expected = concat!(
        r#"{"schema_version":1,"status":{"#,
        r#""service":{"program_version":"0.1.0","protocol_version":1,"database_version":3},"#,
        r#""folders":{"state":"/home/sam/.local/state/lustrum","config":"/home/sam/.config/lustrum","#,
        r#""data":"/home/sam/.local/share/lustrum","default_source":"/home/sam/.claude"},"#,
        r#""configuration":{"problem":{"since":"2026-12-28T09:30:00Z","kind":"syntax","line":3,"column":7,"#,
        r#""message":"config.toml can't be understood at line 3, column 7: extra `=`, expected nothing"},"#,
        r#""waiting":{"since":"2026-12-28T09:30:00Z","reason":"names_no_source","#,
        r#""takes_effect_at":"2026-12-28T09:31:00Z","message":"config.toml names no source any more. The "#,
        r#"sources from before are followed for now, and then the user's own Claude Code folder is collected "#,
        r#"instead"},"#,
        r#""warnings":{"total":1,"items":[{"kind":"unknown_key","line":4,"column":1,"#,
        r#""message":"config.toml has a key that isn't known and has no effect at line 4, column 1: "#,
        r#"source.0.colour"}]}},"#,
        r#""sources":[{"name":"default","path":"/home/sam/.claude","mode":"auto","state":"online","#,
        r#""following":"polling","poll_reason":"missed_change","has_sessions_folder":false,"#,
        r#""up_to_date_since":null,"reindexing_since":"2026-12-28T09:30:00Z","#,
        r#""remaining":{"files":2,"bytes":3500000},"#,
        r#""unreadable":{"total":1,"items":[{"path":"projects/orchard/a.jsonl","error":"permission_denied"}]},"#,
        r#""unrecognised_files":{"total":1,"items":["projects/orchard/notes.txt"]},"#,
        r#""malformed_lines":{"total":1,"items":[{"error":"invalid_json","lines":4,"files":2}]},"#,
        r#""unknown_types":{"total":1,"items":[{"of":"record","name":null,"times":9,"files":1}]}},"#,
        r#"{"name":"wsl","path":"/home/sam/.claude","mode":"auto","state":"offline","following":null,"#,
        r#""poll_reason":null,"has_sessions_folder":null,"up_to_date_since":null,"reindexing_since":null,"#,
        r#""remaining":null,"unreadable":{"total":0,"items":[]},"unrecognised_files":{"total":0,"items":[]},"#,
        r#""malformed_lines":{"total":0,"items":[]},"unknown_types":{"total":0,"items":[]}}],"#,
        r#""defects":{"total":1,"items":[{"agent_type":"claude-code","session":"5e550000","model":null,"#,
        r#""measure":"cost_nanodollars","computed":12,"recorded":10}]},"#,
        r#""prices":{"auto_update":true,"is_paused":true,"checking_since":"2026-12-28T09:30:00Z","#,
        r#""checked_at":"2026-12-28T09:30:00Z","changed_at":"2026-12-28T09:30:00Z","#,
        r#""problem":{"at":"2026-12-28T09:30:00Z","kind":"timed_out","message":"the download of LiteLLM's price list took too long"},"#,
        r#""skipped_models":{"total":2,"items":["claude-a"]}},"#,
        r#""storing_failure":{"since":"2026-12-28T09:30:00Z","reason":"disk_full"}}}"#,
    );
    assert_eq!(json, expected);
}
