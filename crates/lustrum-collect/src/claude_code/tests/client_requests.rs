use lustrum_model::{ClientRequest, Location, ModelCall, ModelCallKind, RequestPurpose, ThreadId, Tokens};

use super::{fixtures::*, *};

fn requests(lines: &[String]) -> Vec<ClientRequest> {
    let parsed = parse_requests(lines);
    assert_eq!(parsed.report, Report::default());
    parsed.batch.client_requests
}

fn answer(second: u32, parent: u32, request: &str) -> String {
    request_answer(second, parent, "WebFetch", request, &usage(1, 2, 0, 0, 0, 0))
}

fn call(input: u64, output: u64, cache_read: u64) -> ModelCall {
    ModelCall {
        model: Some("claude-alder-9".to_owned()),
        kind: ModelCallKind::Message,
        speed: None,
        inference_region: None,
        web_searches: 0,
        tokens: Tokens {
            input,
            output,
            thinking: Some(0),
            cache_read,
            ..Tokens::default()
        },
    }
}

#[test]
fn every_answered_request_is_found_with_its_own_facts() {
    let lines = every_request_record();

    let parsed = parse_requests(&lines);

    assert_eq!(parsed.report, Report::default());
    assert_eq!(parsed.state.sent, []);
    let batch = parsed.batch;
    assert!(batch.sessions.is_empty() && batch.threads.is_empty() && batch.turns.is_empty());
    assert!(batch.messages.is_empty() && batch.compactions.is_empty());
    let facts: Vec<_> = batch
        .client_requests
        .iter()
        .map(|request| {
            let times = (request.started_at, request.ended_at);
            (request.id.as_str(), request.purpose, times, request.turn.as_deref())
        })
        .collect();
    let between = |start, end| (milliseconds(start), milliseconds(end));
    assert_eq!(
        facts,
        [
            ("req_1", RequestPurpose::WebFetch, between(1, 5), Some("p1")),
            ("req_2", RequestPurpose::WebSearch, between(3, 6), Some("p1")),
            ("req_3", RequestPurpose::Compaction, between(7, 10), Some("p2")),
            ("req_4", RequestPurpose::Compaction, between(14, 16), Some("p3")),
        ]
    );
    let search = &batch.client_requests[1];
    assert!(
        batch
            .client_requests
            .iter()
            .all(|request| request.thread.session == SESSION)
    );
    assert_eq!(search.position, position(&lines, 5));
    assert_eq!(search.effort.as_deref(), Some("high"));
    assert_eq!(
        search.location,
        Some(Location {
            host: None,
            directory: r"C:\dev\orchard".to_owned(),
            branch: Some("feature/pears".to_owned()),
            worktree: None,
            guessed_worktree: None,
        })
    );
    assert_eq!(search.model_calls, [call(10, 100, 0), call(20, 300, 50)]);
}

#[test]
fn a_compaction_belongs_to_the_thread_whose_records_it_was_made_from() {
    let subagent = || ThreadId::Subagent(AGENT.to_owned());
    let unknown = |line: &str| line.replace(&format!(r#""{AGENT}""#), "7");
    for (sent, thread) in [
        (compaction_sent(1, &[None]), Some(ThreadId::Main)),
        (compaction_sent(1, &[Some(AGENT)]), Some(subagent())),
        (compaction_sent(1, &[]), None),
        (compaction_sent(1, &[None, Some(AGENT)]), None),
        (compaction_sent(1, &[None, None]), None),
        (compaction_sent(1, &[Some("")]), None),
        (unknown(&compaction_sent(1, &[Some(AGENT)])), None),
        (compaction_sent(1, &[None]).but(r#""from""#, r#""of""#), None),
    ] {
        // The order of the runs says nothing.
        let reversed = with_runs_reversed(&sent);
        for sent in [sent, reversed] {
            let usage = usage(1, 2, 0, 0, 0, 0);
            let parsed = parse_requests(&[sent.clone(), request_answer(2, 1, "compact", "req_1", &usage)]);

            let [request] = parsed.batch.client_requests.try_into().unwrap();
            assert_eq!(
                request.thread.thread,
                thread.clone().unwrap_or(ThreadId::Main),
                "{sent}"
            );
            let untold = UnknownType {
                of: TypeOf::CompactedThread,
                name: None,
            };
            let expected = if thread.is_none() { vec![(untold, 1)] } else { vec![] };
            assert_eq!(parsed.report.unknown_types, expected.into_iter().collect(), "{sent}");
            assert!(parsed.report.malformed_lines.is_empty());
        }
    }
}

fn with_runs_reversed(sent: &str) -> String {
    let mut record: serde_json::Value = serde_json::from_str(sent).unwrap();
    if let Some(runs) = record.pointer_mut("/attachment/sent/from/runs") {
        runs.as_array_mut().unwrap().reverse();
    }
    record.to_string()
}

#[test]
fn only_a_compaction_can_belong_to_a_subagent() {
    let sent = request_sent(1, "compact").but(r#""source":"compact""#, r#""source":"WebFetch""#);

    let [request] = requests(&[sent, answer(2, 1, "req_1")]).try_into().unwrap();

    assert_eq!(request.thread.thread, ThreadId::Main);
}

#[test]
fn a_request_without_an_answer_or_usage_leaves_nothing_behind() {
    let sent = [request_sent(1, "WebFetch"), request_prompt(2, 1, "p1")];
    let waiting = parse_requests(&sent);
    assert!(waiting.batch.client_requests.is_empty());
    assert_eq!(waiting.state.sent.len(), 1);

    let with_id = request_aborted(3, 2, "WebFetch").but(r#""isAborted""#, r#""requestId":"req_1","isAborted""#);
    for aborted in [request_aborted(3, 2, "WebFetch"), with_id] {
        let parsed = parse_requests(&[sent[0].clone(), sent[1].clone(), aborted]);
        assert_eq!(parsed.report, Report::default());
        assert!(parsed.batch.client_requests.is_empty());
        assert_eq!(parsed.state.sent, []);
    }
}

#[test]
fn an_answer_whose_start_is_unknown_still_counts() {
    let parsed = parse_requests(&[answer(5, 2, "req_1")]);
    let report = Report {
        unmatched_answers: 1,
        ..Report::default()
    };
    assert_eq!(parsed.report, report);
    let [request] = parsed.batch.client_requests.try_into().unwrap();

    assert_eq!(
        (request.started_at, request.ended_at),
        (milliseconds(5), milliseconds(5))
    );
    assert_eq!((request.turn, request.effort), (None, None));
    assert_eq!(request.model_calls.len(), 1);
    assert_eq!(request.model_calls[0].model, None);
}

#[test]
fn usage_without_the_id_of_its_request_is_malformed() {
    let line = answer(5, 2, "req_1").but(r#""requestId":"req_1","#, "");

    let parsed = parse_requests(&[line]);

    assert!(parsed.batch.client_requests.is_empty());
    let error = RecordError::MissingValue;
    assert_eq!(parsed.report.malformed_lines, [MalformedLine { position: 0, error }]);
}

#[test]
fn a_purpose_never_seen_before_is_reported_and_counts_as_other() {
    for (source, name) in [("orchard_tour", Some("orchard_tour")), (CONTENT, None)] {
        let sent = request_sent(2, "WebFetch");
        let parsed = parse_requests(&[sent, request_answer(5, 2, source, "req_1", &usage(1, 2, 0, 0, 0, 0))]);

        assert_eq!(parsed.batch.client_requests[0].purpose, RequestPurpose::Other);
        let unknown = UnknownType {
            of: TypeOf::ClientRequest,
            name: name.map(str::to_owned),
        };
        assert_eq!(parsed.report.unknown_types, [(unknown, 1)].into());
    }
}

#[test]
fn records_of_another_type_are_reported() {
    let attachment = request_aborted(1, 0, "WebFetch").but("model_call", "fruit_basket");
    let lines = [attachment, r#"{"type":"pear-basket"}"#.to_owned()];

    let parsed = parse_requests(&lines);

    let names: Vec<_> = parsed
        .report
        .unknown_types
        .keys()
        .map(|unknown| (unknown.of, unknown.name.as_deref()))
        .collect();
    assert_eq!(
        names,
        [
            (TypeOf::Record, Some("fruit_basket")),
            (TypeOf::Record, Some("pear-basket"))
        ]
    );
    assert!(parsed.report.malformed_lines.is_empty());
}

#[test]
fn only_the_latest_requests_wait_for_an_answer() {
    let mut lines: Vec<_> = (0..101).map(|second| request_sent(second, "WebFetch")).collect();
    lines.extend([
        answer(200, 0, "req_0"),
        answer(201, 1, "req_1"),
        answer(202, 100, "req_100"),
    ]);

    let parsed = parse_requests(&lines);

    assert_eq!(parsed.report.unmatched_answers, 1);
    let started: Vec<_> = parsed
        .batch
        .client_requests
        .iter()
        .map(|request| request.started_at)
        .collect();

    assert_eq!(started, [milliseconds(200), milliseconds(1), milliseconds(100)]);
}
