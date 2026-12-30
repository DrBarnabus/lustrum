use proptest::{collection::vec, prelude::*, sample::Index};

use super::{fixtures::*, *};

/// Writes a record from a second, a prompt ID, a message ID and a tool call ID.
type Write = fn(Writer, u32, &str, &str, &str) -> String;

pub fn any_record(writer: Writer) -> impl Strategy<Value = String> {
    let kinds: Vec<Write> = vec![
        |writer, second, prompt, _, _| writer.prompt(second, prompt),
        |writer, second, prompt, _, _| writer.user(second, prompt, ""),
        |writer, second, prompt, _, _| writer.user(second, prompt, r#""rowSource":"harness","#),
        |writer, second, _, message, _| writer.reply(second, message, &thinking()),
        |writer, second, _, message, _| writer.reply_with(second, message, &advisor_call(), &advised_usage()),
        |writer, second, _, message, call| writer.reply(second, message, &tool_use(call, "Bash", &shell_input())),
        |writer, second, _, message, call| {
            let without_input = tool_use(call, "Bash", "{}").but(r#""input":{},"#, "");
            writer.reply(second, message, &without_input)
        },
        |writer, second, _, message, call| writer.reply(second, message, &tool_use(call, "Agent", "{}")),
        |writer, second, _, message, call| writer.reply(second, message, &tool_use(call, "Workflow", "{}")),
        |writer, second, prompt, _, call| writer.shell_result(second, prompt, call),
        |writer, second, prompt, _, call| writer.last_result(second, prompt, call),
        |writer, second, prompt, _, call| writer.spawn_result(second, prompt, call, &async_agent(OTHER_AGENT)),
        |writer, second, prompt, _, call| writer.spawn_result(second, prompt, call, &workflow("wf_1")),
        |writer, second, _, _, _| writer.compaction(second),
        |_, second, _, _, call| call_started(second, call),
        |_, second, _, _, _| turn_duration(second, 2_500),
        |_, second, _, _, _| synthetic_reply(second),
        |_, _, prompt, _, _| title(prompt),
        |_, _, _, _, _| cost_state(),
        |_, second, _, _, _| unused(second).concat(),
        |_, _, _, _, _| r#"{"type":"fruit-basket"}"#.to_owned(),
        |_, _, _, _, _| String::new(),
    ];
    let edits = prop_oneof![
        8 => Just(None),
        1 => Just(Some((r"C:\\dev\\orchard", r"C:\\dev\\hedge"))),
        1 => Just(Some((r#""timestamp":"2026"#, r#""timestamp":"2036"#))),
        1 => Just(Some((r#""effort":"high","#, ""))),
        1 => Just(Some((r#""gitBranch":"feature/pears""#, r#""gitBranch":"main""#))),
        1 => Just(Some((r#""entrypoint":"cli","#, ""))),
    ];
    let names = (0..3_u32, 0..3_u32, 0..4_u32);
    (0..kinds.len(), 0..600_u32, names, edits).prop_map(move |(kind, second, (prompt, message, call), edit)| {
        let (prompt, message, call) = (format!("p{prompt}"), format!("msg_{message}"), format!("toolu_{call}"));
        let record = kinds[kind](writer, second, &prompt, &message, &call);
        match edit {
            Some((part, other)) => record.replace(part, other),
            None => record,
        }
    })
}

/// Requests with few enough times that their records often belong together.
pub fn any_request_record() -> impl Strategy<Value = String> {
    let source = prop::sample::select(vec!["compact", "WebFetch", "WebSearch", "orchard"]);
    (0..7_u8, source, (0..12_u32, 0..12_u32), 0..4_u32, 0..3_u32).prop_map(
        |(kind, source, (second, parent), request, prompt)| match kind {
            0 => request_sent(second, source),
            1 => request_prompt(second, parent, &format!("p{prompt}")),
            2 => request_aborted(second, parent, source),
            3 => compaction_sent(second, &[None]),
            4 => compaction_sent(second, &[None, Some(AGENT)]),
            _ => {
                let usage = usage(u64::from(second), 2, 3, 4, 5, 1);
                request_answer(second, parent, source, &format!("req_{request}"), &usage)
            }
        },
    )
}

fn any_transcript() -> impl Strategy<Value = (Writer, Vec<String>)> {
    prop_oneof![Just(Main), Just(Subagent)].prop_flat_map(|writer| (Just(writer), vec(any_record(writer), 0..40)))
}

/// Reads the lines with a stop before each of the cuts, carrying on from the state's serialised form.
fn parse_in_parts(start: impl Fn(State) -> Parser, lines: &[String], cuts: &[usize]) -> Vec<Parsed> {
    let mut parts = Vec::new();
    let mut parser = start(State::default());
    for (index, (position, line)) in with_positions(lines).enumerate() {
        if cuts.contains(&index) {
            let part = parser.finish();
            let saved = serde_json::to_vec(&part.state).unwrap();
            parser = start(serde_json::from_slice(&saved).unwrap());
            parts.push(part);
        }
        parser.read_line(position, line);
    }
    parts.push(parser.finish());
    parts
}

/// Combines two parts by the rules that a batch promises to its readers.
fn followed_by(mut earlier: Parsed, later: Parsed) -> Parsed {
    earlier.state = later.state;
    earlier.workflow_runs.extend(later.workflow_runs);
    earlier.finished_at = later.finished_at.or(earlier.finished_at);
    earlier.prompted_at = later.prompted_at.or(earlier.prompted_at);
    earlier.launches.extend(later.launches);
    earlier.report.unmatched_answers += later.report.unmatched_answers;
    earlier.report.malformed_lines.extend(later.report.malformed_lines);
    for (unknown_type, count) in later.report.unknown_types {
        *earlier.report.unknown_types.entry(unknown_type).or_default() += count;
    }

    let (known, new) = (&mut earlier.batch, later.batch);
    for new in new.skipped {
        match known.skipped.iter_mut().find(|known| known.reason == new.reason) {
            Some(known) => known.positions.extend(new.positions),
            None => known.skipped.push(new),
        }
    }
    known.threads.extend(new.threads);
    known.client_requests.extend(new.client_requests);
    known.turns.extend(new.turns);
    known.turn_spans.extend(new.turn_spans);
    known.tool_starts.extend(new.tool_starts);
    known.tool_results.extend(new.tool_results);
    known.compactions.extend(new.compactions);
    known.recorded_totals.extend(new.recorded_totals);
    for new in new.sessions {
        let Some(known) = known.sessions.first_mut() else {
            known.sessions.push(new);
            continue;
        };
        known.last_position = new.last_position;
        known.first_event_at = known.first_event_at.into_iter().chain(new.first_event_at).min();
        known.last_event_at = known.last_event_at.max(new.last_event_at);
        known.start_directory = known.start_directory.take().or(new.start_directory);
        known.entrypoint = known.entrypoint.take().or(new.entrypoint);
        known.title = new.title.or(known.title.take());
        known.client_version = new.client_version.or(known.client_version.take());
    }
    for new in new.messages {
        let Some(known) = known.messages.iter_mut().find(|known| known.id == new.id) else {
            known.messages.push(new);
            continue;
        };
        known.positions.last = new.positions.last;
        known.occurred_at = known.occurred_at.min(new.occurred_at);
        known.ended_at = known.ended_at.max(new.ended_at);
        known.turn = new.turn.or(known.turn.take());
        known.location = new.location.or(known.location.take());
        known.stop_reason = new.stop_reason.or(known.stop_reason.take());
        known.skill = new.skill.or(known.skill.take());
        known.effort = new.effort.or(known.effort.take());
        known.context_tokens = new.context_tokens.or(known.context_tokens);
        if !new.model_calls.is_empty() {
            known.model_calls = new.model_calls;
        }
        for call in new.tool_calls {
            match known.tool_calls.iter_mut().find(|known| known.id == call.id) {
                Some(known) => {
                    known.descriptor = known.descriptor.take().or(call.descriptor);
                    known.input_bytes = known.input_bytes.or(call.input_bytes);
                }
                None => known.tool_calls.push(call),
            }
        }
    }
    earlier
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn stopping_after_any_line_describes_the_same_facts(
        (writer, lines) in any_transcript(),
        cuts in vec(any::<Index>(), 0..8),
    ) {
        let cuts: Vec<_> = cuts.iter().map(|cut| cut.index(lines.len() + 1)).collect();

        let parts = parse_in_parts(|state| parser(writer, state), &lines, &cuts);

        let joined = parts.into_iter().reduce(followed_by).unwrap();
        prop_assert_eq!(joined, parse_any(writer, &lines));
    }

    #[test]
    fn stopping_after_any_line_finds_the_same_client_requests(
        lines in vec(any_request_record(), 0..40),
        cuts in vec(any::<Index>(), 0..8),
    ) {
        let cuts: Vec<_> = cuts.iter().map(|cut| cut.index(lines.len() + 1)).collect();

        let parts = parse_in_parts(request_parser, &lines, &cuts);

        let joined = parts.into_iter().reduce(followed_by).unwrap();
        prop_assert_eq!(joined, parse_requests(&lines));
    }
}
