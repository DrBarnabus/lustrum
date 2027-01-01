use lustrum_model::{Location, ModelCall, ModelCallKind, Positions, Tokens};

use super::{fixtures::*, *};

fn message_call(tokens: Tokens) -> ModelCall {
    ModelCall {
        kind: ModelCallKind::Message,
        model: Some("claude-alder-9".to_owned()),
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens,
    }
}

#[test]
fn a_message_is_counted_once_however_many_records_it_spans() {
    let lines = [
        Main.prompt(1, "p1"),
        Main.reply(3, "msg_1", &thinking()),
        Main.reply(2, "msg_1", &text()),
        Main.reply(6, "msg_1", &tool_use("toolu_1", "Bash", &shell_input())),
    ];

    let message = only_message(Main, &lines);

    assert_eq!(message.id, "msg_1");
    assert_eq!(message.thread, thread(Main));
    assert_eq!(
        message.positions,
        Positions {
            first: position(&lines, 1),
            last: position(&lines, 3)
        }
    );
    assert_eq!(message.occurred_at, milliseconds(2));
    assert_eq!(message.ended_at, milliseconds(6));
    assert_eq!(message.turn.as_deref(), Some("p1"));
    assert_eq!(message.context_tokens, Some(12 + 5_600 + 78 + 900));
    assert_eq!(message.tool_calls.len(), 1);
    assert_eq!(
        message.model_calls,
        [message_call(Tokens {
            input: 12,
            output: 340,
            thinking: Some(150),
            cache_read: 5_600,
            cache_write_5m: 78,
            cache_write_1h: 900,
        })]
    );
}

#[test]
fn a_message_keeps_where_and_how_it_was_made() {
    let message = only_message(Main, &[Main.reply(1, "msg_1", &text())]);

    assert_eq!(message.stop_reason.as_deref(), Some("tool_use"));
    assert_eq!(message.skill.as_deref(), Some("prune-trees"));
    assert_eq!(message.effort.as_deref(), Some("high"));
    assert_eq!(
        message.location,
        Some(Location {
            host: None,
            directory: r"C:\dev\orchard".to_owned(),
            branch: Some("feature/pears".to_owned()),
            worktree: None,
            guessed_worktree: None,
        })
    );
}

#[test]
fn the_last_record_that_knows_a_value_counts() {
    let first = Main
        .reply(1, "msg_1", &thinking())
        .but(r#""stop_reason":"tool_use""#, r#""stop_reason":null"#);
    let second = Main
        .reply(2, "msg_1", &text())
        .but(r#""stop_reason":"tool_use""#, r#""stop_reason":"end_turn""#)
        .but(r#""effort":"high""#, r#""effort":"low""#)
        .but(r#""gitBranch":"feature/pears""#, r#""gitBranch":"HEAD""#)
        .but(r#""attributionSkill":"prune-trees","#, "")
        .replace(r#""output_tokens":340"#, r#""output_tokens":341"#);
    let third = Main
        .reply(3, "msg_1", &text())
        .but(r#""stop_reason":"tool_use""#, r#""stop_reason":null"#)
        .but(r#""effort":"high","#, "")
        .but(r#""cwd":"C:\\dev\\orchard","#, "")
        .but(
            &format!(r#""usage":{}"#, usage(12, 340, 5_600, 78, 900, 150)),
            r#""usage":null"#,
        );

    let message = only_message(Main, &[first, second, third]);

    assert_eq!(message.stop_reason.as_deref(), Some("end_turn"));
    assert_eq!(message.effort.as_deref(), Some("low"));
    assert_eq!(message.skill.as_deref(), Some("prune-trees"));
    assert_eq!(message.location.unwrap().branch.as_deref(), Some("HEAD"));
    assert_eq!(message.model_calls[0].tokens.output, 341);
}

#[test]
fn a_skill_that_does_not_look_like_a_name_is_left_out() {
    for name in ["prune the pears", "orchard:sk-ant-api03-a1B2c3D4e5F6"] {
        let named = Main.reply(1, "msg_1", &text()).but(
            r#""attributionSkill":"prune-trees""#,
            &format!(r#""attributionSkill":"{name}""#),
        );

        assert_eq!(only_message(Main, &[named]).skill, None, "{name}");
    }
}

#[test]
fn each_step_and_each_advisor_call_is_a_model_call_of_its_own() {
    let message = only_message(Main, &[Main.reply_with(1, "msg_1", &advisor_call(), &advised_usage())]);

    let first = message_call(Tokens {
        input: 10,
        output: 100,
        thinking: Some(100),
        cache_read: 5_000,
        cache_write_5m: 0,
        cache_write_1h: 700,
    });
    let advisor = ModelCall {
        kind: ModelCallKind::Advisor,
        model: Some("claude-larch-9".to_owned()),
        ..message_call(Tokens {
            input: 6_000,
            output: 900,
            ..Tokens::default()
        })
    };
    let last = message_call(Tokens {
        input: 20,
        output: 300,
        thinking: Some(50),
        cache_read: 5_700,
        cache_write_5m: 40,
        cache_write_1h: 0,
    });
    assert_eq!(message.model_calls, [first, advisor, last]);
    assert_eq!(message.context_tokens, Some(20 + 5_700 + 40));
    assert!(message.tool_calls.is_empty());
}

#[test]
fn steps_that_do_not_add_up_to_the_message_give_way_to_its_own_usage() {
    let usage = advised_usage().but(r#""output_tokens":400"#, r#""output_tokens":401"#);

    let message = only_message(Main, &[Main.reply_with(1, "msg_1", &text(), &usage)]);

    let whole = message_call(Tokens {
        input: 30,
        output: 401,
        thinking: Some(150),
        cache_read: 10_700,
        cache_write_5m: 40,
        cache_write_1h: 700,
    });
    assert_eq!(message.model_calls.len(), 2);
    assert_eq!(message.model_calls[0], whole);
    assert_eq!(message.model_calls[1].kind, ModelCallKind::Advisor);
    assert_eq!(message.context_tokens, Some(30 + 10_700 + 740));
}

#[test]
fn a_message_without_steps_has_one_model_call() {
    let known = usage(12, 340, 5_600, 78, 900, 150);
    let (start, steps) = known.split_once(r#""iterations":["#).unwrap();
    let (_, end) = steps.split_once(']').unwrap();
    for none in ["[]", "null"] {
        let usage = format!(r#"{start}"iterations":{none}{end}"#);

        let message = only_message(Main, &[Main.reply_with(1, "msg_1", &text(), &usage)]);

        assert_eq!(message.model_calls.len(), 1);
        assert_eq!(message.model_calls[0].tokens.total(), 12 + 340 + 5_600 + 978);
        assert_eq!(message.context_tokens, Some(12 + 5_600 + 978));
    }
}

#[test]
fn only_a_named_speed_or_region_is_kept() {
    let named = usage(1, 2, 3, 4, 5, 0)
        .but(r#""speed":"standard""#, r#""speed":"fast""#)
        .but(r#""inference_geo":"global""#, r#""inference_geo":"us""#);
    let missing = usage(1, 2, 3, 4, 5, 0)
        .but(r#""speed":"standard""#, r#""speed":null"#)
        .but(r#""inference_geo":"global""#, r#""inference_geo":null"#);
    let unavailable = usage(1, 2, 3, 4, 5, 0).but(r#""inference_geo":"global""#, r#""inference_geo":"not_available""#);

    let named = only_message(Main, &[Main.reply_with(1, "msg_1", &text(), &named)]);
    let missing = only_message(Main, &[Main.reply_with(1, "msg_1", &text(), &missing)]);
    let unavailable = only_message(Main, &[Main.reply_with(1, "msg_1", &text(), &unavailable)]);

    assert_eq!(named.model_calls[0].speed.as_deref(), Some("fast"));
    assert_eq!(named.model_calls[0].inference_region.as_deref(), Some("us"));
    assert_eq!(missing.model_calls[0].speed, None);
    assert_eq!(missing.model_calls[0].inference_region, None);
    assert_eq!(unavailable.model_calls[0].inference_region, None);
}

#[test]
fn web_searches_are_counted_once_and_never_for_the_advisor() {
    let usage = advised_usage().but(r#""web_search_requests":0"#, r#""web_search_requests":3"#);

    let message = only_message(Main, &[Main.reply_with(1, "msg_1", &text(), &usage)]);

    let searches: Vec<_> = message.model_calls.iter().map(|call| call.web_searches).collect();
    assert_eq!(searches, [3, 0, 0]);
}

#[test]
fn a_synthetic_message_is_kept_without_usage() {
    let message = only_message(Main, &[Main.prompt(1, "p1"), synthetic_reply(2)]);

    assert_eq!(message.id, uuid(2));
    assert_eq!(message.turn.as_deref(), Some("p1"));
    assert!(message.model_calls.is_empty());
    assert_eq!(message.context_tokens, None);
}

#[test]
fn numbers_that_cannot_be_stored_make_the_line_malformed() {
    let largest = i64::MAX as u64;
    let too_large = [
        usage(largest + 1, 0, 0, 0, 0, 0),
        usage(largest, 1, 0, 0, 0, 0),
        usage(1, 0, largest, 0, 0, 0),
        usage(12, 340, 0, 0, 0, 0).replace(r#""output_tokens":340"#, r#""output_tokens":99999999999999999999"#),
        usage(12, 340, 0, 0, 0, 0).replace(r#""output_tokens":340"#, r#""output_tokens":-1"#),
        usage(12, 340, 0, 0, 0, 0).replace(r#""output_tokens":340"#, r#""output_tokens":"340""#),
    ];
    for usage in too_large {
        let line = Main.reply_with(1, "msg_1", &text(), &usage);
        assert_eq!(only_error(Main, &line), RecordError::UnexpectedValue, "{usage}");
    }
    let largest = Main.reply_with(1, "msg_1", &text(), &usage(largest - 1, 1, 0, 0, 0, 0));
    parse(Main, &[largest]);
}

#[test]
fn a_message_without_an_id_is_malformed() {
    let line = Main.reply(1, "msg_1", &text()).but(r#""id":"msg_1""#, r#""id":null"#);

    assert_eq!(only_error(Main, &line), RecordError::MissingValue);
}
