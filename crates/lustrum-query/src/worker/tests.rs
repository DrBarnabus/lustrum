use std::{
    io::{Cursor, Read},
    sync::mpsc,
};

use lustrum_model::{
    DateRange, Dimension, Direction, EfficiencyRequest, Filter, ReportRequest, SelectedTool, SessionColumn,
    SessionsRequest, ToolsRequest,
};
use lustrum_store::Store;

use super::{
    frame::{MAX_FRAME_BYTES, read},
    *,
};

fn frames(replies: &[u8]) -> Vec<Reply> {
    let mut input = replies;
    let mut replies = Vec::new();
    while let Some(reply) = read(&mut input).unwrap() {
        replies.push(reply);
    }
    replies
}

#[test]
fn messages_are_read_back_until_the_input_closes() {
    let mut output = Vec::new();
    for message in ["first", "", "third"] {
        Frame::new(&message).unwrap().write(&mut output).unwrap();
    }

    let mut input = output.as_slice();

    for message in ["first", "", "third"] {
        assert_eq!(read::<String>(&mut input).unwrap().unwrap(), message);
    }
    assert!(read::<String>(&mut input).unwrap().is_none());
}

#[test]
fn a_message_cut_short_is_not_mistaken_for_a_closed_input() {
    let mut whole = Vec::new();
    Frame::new(&"message").unwrap().write(&mut whole).unwrap();

    for length in 1..whole.len() {
        let result = read::<String>(&mut &whole[..length]);
        assert!(matches!(result, Err(FrameError::Truncated)), "{length}");
    }
}

#[test]
fn an_oversized_message_is_refused_before_it_is_read_or_sent() {
    let mut input = Cursor::new((MAX_FRAME_BYTES + 1).to_le_bytes().to_vec()).chain(std::io::repeat(b' '));
    assert!(matches!(read::<String>(&mut input), Err(FrameError::TooLarge)));

    let largest = "x".repeat(MAX_FRAME_BYTES as usize - 2);
    let mut output = Vec::new();
    Frame::new(&largest).unwrap().write(&mut output).unwrap();
    assert_eq!(read::<String>(&mut output.as_slice()).unwrap().unwrap(), largest);
    assert!(matches!(Frame::new(&(largest + "x")), Err(FrameError::TooLarge)));
}

#[test]
fn a_malformed_message_is_not_quoted() {
    let mut input = b"\x08\0\0\0\"secret\"".as_slice();

    let error = read::<Request>(&mut input).unwrap_err();

    assert!(matches!(error, FrameError::Malformed));
    assert!(!format!("{error} {error:?}").contains("secret"));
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
        }),
        Request::Tools(ToolsRequest {
            filter: filter.clone(),
            selected: Some(SelectedTool {
                name: "Shell".to_owned(),
                descriptor: None,
            }),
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
                Reply::Answered(Answer::Report(_)),
                Reply::Answered(Answer::Sessions(_)),
                Reply::Answered(Answer::Tools(_)),
                Reply::Answered(Answer::Efficiency(_)),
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
