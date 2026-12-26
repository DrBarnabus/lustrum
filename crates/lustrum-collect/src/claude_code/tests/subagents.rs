use lustrum_model::Thread;

use super::{fixtures::*, *};

fn described_by(metadata: &str) -> Thread {
    described_for(Subagent, metadata)
}

fn described_for(writer: Writer, metadata: &str) -> Thread {
    let mut parser = parser(writer, State::default());
    parser.read_metadata(metadata.as_bytes()).unwrap();
    let parsed = parser.finish();
    assert_eq!(parsed.batch.threads.len(), 1);
    parsed.batch.threads.into_iter().next().unwrap()
}

fn unknown_thread(writer: Writer) -> Thread {
    Thread {
        key: thread(writer),
        subagent_type: None,
        model: None,
        effort: None,
        depth: None,
        parent: None,
        spawning_tool_call: None,
    }
}

#[test]
fn metadata_names_the_call_that_spawned_a_subagent() {
    assert_eq!(
        described_by(&agent_metadata()),
        Thread {
            subagent_type: Some("general-purpose".to_owned()),
            model: Some("claude-alder-9".to_owned()),
            effort: Some("medium".to_owned()),
            depth: Some(1),
            parent: None,
            spawning_tool_call: Some("toolu_spawn".to_owned()),
            ..unknown_thread(Subagent)
        }
    );
}

#[test]
fn metadata_names_the_parent_of_a_nested_subagent() {
    assert_eq!(
        described_by(&nested_agent_metadata()),
        Thread {
            subagent_type: Some("Explore".to_owned()),
            model: Some("claude-alder-9".to_owned()),
            depth: Some(1),
            parent: Some(ThreadId::Subagent(OTHER_AGENT.to_owned())),
            spawning_tool_call: Some("toolu_nested".to_owned()),
            ..unknown_thread(Subagent)
        }
    );
}

#[test]
fn metadata_does_not_link_a_subagent_of_a_workflow() {
    let described = described_by(&workflow_metadata());

    assert_eq!(described.subagent_type.as_deref(), Some("general-purpose"));
    assert_eq!(described.parent, None);
    assert_eq!(described.spawning_tool_call, None);
}

#[test]
fn the_type_of_a_team_member_is_never_its_free_text() {
    let type_from = |metadata: &str| described_for(Member, metadata).subagent_type;

    let spawned = team_member_metadata(r#""spawnedAgentType":"general-purpose","#);
    assert_eq!(type_from(&spawned).as_deref(), Some("general-purpose"));

    let unknown = team_member_metadata("");
    assert_eq!(type_from(&unknown).as_deref(), Some("teammate"));

    let without_a_team = unknown.but(r#""teamName":"session-5e550000","#, "");
    assert_eq!(type_from(&without_a_team).as_deref(), Some("teammate"));

    let without_a_kind = unknown.but(r#""taskKind":"in_process_teammate","#, "");
    assert_eq!(type_from(&without_a_kind).as_deref(), Some("teammate"));
}

#[test]
fn a_team_member_is_the_same_thread_in_its_parents_file_and_its_own() {
    for (subagent_type, agent_type, spawned_type, expected) in [
        ("", "", "", "teammate"),
        (
            r#""subagent_type":"general-purpose","#,
            r#""agent_type":"general-purpose","#,
            r#""spawnedAgentType":"general-purpose","#,
            "general-purpose",
        ),
    ] {
        let parents_lines = [
            Main.prompt(1, "p1"),
            Main.reply(2, "msg_1", &tool_use("toolu_1", "Agent", &member_input(subagent_type))),
            Main.spawn_result(3, "p1", "toolu_1", &spawned_member(agent_type)),
        ];
        let from_parent = parse(Main, &parents_lines).batch.threads;

        let mut parser = parser(Member, State::default());
        parser
            .read_metadata(team_member_metadata(spawned_type).as_bytes())
            .unwrap();
        parser.read_line(0, Member.user(4, "p1", r#""rowSource":"recorded","#).as_bytes());
        parser.read_line(1, Member.reply(5, "msg_2", &text()).as_bytes());
        let own = parser.finish().batch;

        let linked = Thread {
            parent: Some(ThreadId::Main),
            spawning_tool_call: Some("toolu_1".to_owned()),
            ..unknown_thread(Member)
        };
        assert_eq!(from_parent, [linked]);
        let described = Thread {
            subagent_type: Some(expected.to_owned()),
            model: Some("claude-alder-9".to_owned()),
            effort: Some("medium".to_owned()),
            depth: Some(0),
            ..unknown_thread(Member)
        };
        assert_eq!(own.threads, [described]);
        assert_eq!(own.messages[0].thread, from_parent[0].key);
    }
}

#[test]
fn metadata_that_cannot_be_read_describes_nothing() {
    let metadata = agent_metadata();
    for (json, error) in [
        (metadata[..90].to_owned(), RecordError::CutOff),
        (
            metadata.but(r#""spawnDepth":1"#, r#""spawnDepth":"1""#),
            RecordError::UnexpectedValue,
        ),
        (format!("[{metadata}]"), RecordError::UnexpectedValue),
    ] {
        let mut parser = parser(Subagent, State::default());
        assert_eq!(parser.read_metadata(json.as_bytes()), None);
        let parsed = parser.finish();
        assert!(parsed.batch.threads.is_empty());
        assert_eq!(parsed.report.malformed_metadata, Some(error));
    }
}

#[test]
fn the_result_of_a_call_links_the_subagent_it_started_to_this_thread() {
    for (writer, tool, result) in [
        (Main, "Agent", async_agent(OTHER_AGENT)),
        (Subagent, "Agent", async_agent(OTHER_AGENT)),
        (Main, "Skill", forked_skill(OTHER_AGENT)),
    ] {
        let lines = [
            writer.prompt(1, "p1"),
            writer.reply(2, "msg_1", &tool_use("toolu_1", tool, "{}")),
            writer.spawn_result(3, "p1", "toolu_1", &result),
        ];

        let parsed = parse(writer, &lines);

        let started = Thread {
            key: ThreadKey {
                session: SESSION.to_owned(),
                thread: ThreadId::Subagent(OTHER_AGENT.to_owned()),
            },
            parent: Some(thread(writer).thread),
            spawning_tool_call: Some("toolu_1".to_owned()),
            ..unknown_thread(writer)
        };
        assert_eq!(parsed.batch.threads, [started]);
        assert!(parsed.workflow_runs.is_empty());
        assert!(parsed.state.spawning_calls.is_empty());
    }
}

#[test]
fn the_result_of_a_workflow_names_its_run() {
    let lines = [
        Main.reply(1, "msg_1", &tool_use("toolu_1", "Workflow", "{}")),
        Main.spawn_result(2, "p1", "toolu_1", &workflow("wf_1a2b-3c")),
    ];

    let parsed = parse(Main, &lines);

    assert!(parsed.batch.threads.is_empty());
    assert_eq!(
        parsed.workflow_runs,
        [WorkflowRun {
            run: "wf_1a2b-3c".to_owned(),
            tool_call: "toolu_1".to_owned(),
        }]
    );
}

#[test]
fn a_result_only_names_a_subagent_if_its_call_can_start_one() {
    let lines = [
        Main.reply(1, "msg_1", &tool_use("toolu_1", "mcp__fruit__pick", "{}")),
        Main.spawn_result(2, "p1", "toolu_1", &async_agent(OTHER_AGENT)),
        Main.spawn_result(3, "p1", "toolu_unseen", &async_agent(AGENT)),
    ];

    let parsed = parse(Main, &lines);

    assert!(parsed.batch.threads.is_empty());
}

#[test]
fn a_failed_call_starts_nothing() {
    let lines = [
        Main.reply(1, "msg_1", &tool_use("toolu_1", "Agent", "{}")),
        Main.failed_result(2, "p1", "toolu_1", ""),
    ];

    let parsed = parse(Main, &lines);

    assert!(parsed.batch.threads.is_empty());
    assert!(parsed.state.spawning_calls.is_empty());
}

#[test]
fn an_answer_only_launches_agents_unless_it_says_that_they_have_completed() {
    let answered = |details: &str| {
        let lines = [
            Main.prompt(1, "p1"),
            Main.reply(2, "msg_1", &tool_use("toolu_1", "Agent", "{}")),
            Main.spawn_result(3, "p1", "toolu_1", details),
        ];
        parse(Main, &lines).launches
    };
    let launch = Launch {
        tool_call: "toolu_1".to_owned(),
        at: milliseconds(3),
    };

    for details in [
        async_agent(AGENT),
        spawned_member(""),
        forked_skill(AGENT),
        workflow("wf_1"),
    ] {
        assert_eq!(answered(&details), std::slice::from_ref(&launch), "{details}");
    }
    let completed = async_agent(AGENT).but("async_launched", "completed");
    assert_eq!(answered(&completed), []);
    assert_eq!(answered(&format!(r#""{CONTENT}""#)), []);
}

#[test]
fn a_thread_finishes_with_a_final_reply_or_a_call_that_ends_its_turn() {
    let answer = |second, stop_reason: &str| {
        let reply = Subagent.reply(second, &format!("msg_{second}"), &text());
        reply.but(
            r#""stop_reason":"tool_use""#,
            &format!(r#""stop_reason":{stop_reason}"#),
        )
    };
    let call = |second, id: &str| Subagent.reply(second, &format!("msg_{second}"), &tool_use(id, "Bash", "{}"));
    let prompt = Subagent.prompt(1, "p1");
    let finished_at = |lines: &[String]| parse(Subagent, lines).finished_at;

    assert_eq!(
        finished_at(&[prompt.clone(), answer(2, r#""end_turn""#)]),
        Some(milliseconds(2))
    );
    assert_eq!(finished_at(&[prompt.clone(), answer(2, "null")]), None);
    assert_eq!(finished_at(&[prompt.clone(), answer(2, r#""pause_turn""#)]), None);
    assert_eq!(finished_at(&[prompt.clone(), call(2, "toolu_1")]), None);
    let mut lines = vec![prompt, call(2, "toolu_1"), Subagent.shell_result(3, "p1", "toolu_1")];
    assert_eq!(finished_at(&lines), None);
    lines.extend([call(4, "toolu_2"), Subagent.last_result(5, "p1", "toolu_2")]);
    assert_eq!(finished_at(&lines), Some(milliseconds(5)));
    lines.push(Subagent.prompt(6, "p2"));
    assert_eq!(finished_at(&lines), Some(milliseconds(5)));
    assert_eq!(finished_at(&[]), None);
}
