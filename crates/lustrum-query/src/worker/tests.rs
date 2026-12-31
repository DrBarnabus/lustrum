use std::{io::Cursor, sync::mpsc};

use lustrum_model::{
    CallList, DateRange, DescriptorChoice, DescriptorOrder, Dimension, Direction, EfficiencyRequest, Filter,
    ReportRequest, SessionColumn, SessionsRequest, ToolRequest,
};
use lustrum_protocol::frame::{MAX_FRAME_BYTES, read};
use lustrum_store::Store;

use super::*;

fn frames(replies: &[u8]) -> Vec<Reply> {
    let mut input = replies;
    let mut replies = Vec::new();
    while let Some(reply) = read(&mut input).unwrap() {
        replies.push(reply);
    }
    replies
}

#[test]
fn an_answer_that_is_too_large_is_refused_and_not_fatal() {
    let mut output = Vec::new();

    send(&mut output, &"x".repeat(MAX_FRAME_BYTES as usize)).unwrap();

    assert_eq!(frames(&output), [Reply::Refused(Refusal::AnswerTooLarge)]);
}

#[test]
fn a_worker_that_cannot_open_the_database_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let files = Files {
        database: folder.path().join("store.db"),
        copy: folder.path().join("analytics.duckdb"),
        copy_wait: Duration::ZERO,
    };
    let mut output = Vec::new();

    let result = serve(&files, std::io::empty(), &mut output, |_| {});

    assert!(matches!(result, Err(WorkerError::Database(_))));
    assert_eq!(frames(&output), [Reply::Failed(Failure::Database)]);
}

#[test]
fn each_request_has_its_own_answer() {
    let folder = tempfile::tempdir().unwrap();
    let files = Files {
        database: folder.path().join("store.db"),
        copy: folder.path().join("analytics.duckdb"),
        copy_wait: Duration::ZERO,
    };
    drop(Store::open(&files.database).unwrap());
    let filter = Filter::new("UTC", DateRange::default());
    let mut input = Vec::new();
    for request in [
        Request::Report(ReportRequest {
            filter: filter.clone(),
            by: Dimension::Tool,
        }),
        Request::Sessions(SessionsRequest {
            filter: filter.clone(),
            sort_by: SessionColumn::Cost,
            direction: Direction::Descending,
            offset: 0,
            limit: 50,
            with_totals: false,
        }),
        Request::Tool(ToolRequest {
            filter: filter.clone(),
            name: "Shell".to_owned(),
            descriptor: DescriptorChoice::Any,
            descriptors_by: DescriptorOrder::Calls,
            calls: CallList::Slowest,
        }),
        Request::Efficiency(EfficiencyRequest { filter }),
    ] {
        Frame::new(&request).unwrap().write(&mut input).unwrap();
    }
    let mut output = Vec::new();

    serve(&files, Cursor::new(input), &mut output, |_| {}).unwrap();

    let replies = frames(&output);
    assert!(
        matches!(
            replies.as_slice(),
            [
                Reply::Ready,
                Reply::Answered {
                    answer: Answer::Report(_),
                    ..
                },
                Reply::Answered {
                    answer: Answer::Sessions(_),
                    ..
                },
                Reply::Answered {
                    answer: Answer::Tool(_),
                    ..
                },
                Reply::Answered {
                    answer: Answer::Efficiency(_),
                    ..
                },
            ]
        ),
        "{replies:?}"
    );
}

#[test]
fn the_end_of_the_input_is_reported() {
    let folder = tempfile::tempdir().unwrap();
    let files = Files {
        database: folder.path().join("store.db"),
        copy: folder.path().join("analytics.duckdb"),
        copy_wait: Duration::ZERO,
    };
    drop(Store::open(&files.database).unwrap());

    for (input, is_closed) in [(b"".as_slice(), true), (b"\x01".as_slice(), false)] {
        let (sender, end) = mpsc::channel();
        serve(&files, input, std::io::sink(), move |end| sender.send(end).unwrap()).unwrap();
        assert_eq!(end.recv().unwrap().is_ok(), is_closed);
    }
}
