mod client_requests;
mod descriptors;
pub mod fixtures;
mod messages;
mod privacy;
mod reports;
mod sessions;
pub(super) mod splitting;
mod subagents;
mod tools;
mod turns;

use lustrum_model::{Message, ThreadId, ThreadKey, Timestamp};

use super::{
    parser::{Content, Parsed, Parser, State, WorkflowRun},
    *,
};
use fixtures::{AGENT, MEMBER, Main, Member, SESSION, Subagent, Writer};

/// The day after the one that the fixtures play on.
const NOW: Timestamp = 1_772_539_200_000;

fn thread(writer: Writer) -> ThreadKey {
    ThreadKey {
        session: SESSION.to_owned(),
        thread: match writer {
            Main => ThreadId::Main,
            Subagent => ThreadId::Subagent(AGENT.to_owned()),
            Member => ThreadId::Subagent(MEMBER.to_owned()),
        },
    }
}

fn milliseconds(second: u32) -> Timestamp {
    let time: jiff::Timestamp = fixtures::at(second).parse().unwrap();
    time.as_millisecond()
}

/// Positions are byte offsets, as if every line ended in one byte.
fn with_positions<T: AsRef<[u8]>>(lines: &[T]) -> impl Iterator<Item = (u64, &[u8])> {
    lines.iter().scan(0, |next, line| {
        let line = line.as_ref();
        let position = *next;
        *next += line.len() as u64 + 1;
        Some((position, line))
    })
}

fn position(lines: &[String], index: usize) -> u64 {
    with_positions(lines).nth(index).unwrap().0
}

fn parser(writer: Writer, state: State) -> Parser {
    Parser::new(thread(writer), Content::Thread, state, NOW)
}

fn parse_any<T: AsRef<[u8]>>(writer: Writer, lines: &[T]) -> Parsed {
    let mut parser = parser(writer, State::default());
    for (position, line) in with_positions(lines) {
        parser.read_line(position, line);
    }
    parser.finish()
}

fn parse(writer: Writer, lines: &[String]) -> Parsed {
    let parsed = parse_any(writer, lines);
    assert_eq!(parsed.report, Report::default());
    parsed
}

fn only_message(writer: Writer, lines: &[String]) -> Message {
    let parsed = parse(writer, lines);
    assert_eq!(parsed.batch.messages.len(), 1);
    parsed.batch.messages.into_iter().next().unwrap()
}

fn only_error(writer: Writer, line: &str) -> RecordError {
    let parsed = parse_any(writer, &[line]);
    assert_eq!(parsed.report.malformed_lines.len(), 1, "{line}");
    parsed.report.malformed_lines[0].error
}

fn request_parser(state: State) -> Parser {
    Parser::new(thread(Main), Content::ClientRequests, state, NOW)
}

fn parse_requests<T: AsRef<[u8]>>(lines: &[T]) -> Parsed {
    let mut parser = request_parser(State::default());
    for (position, line) in with_positions(lines) {
        parser.read_line(position, line);
    }
    parser.finish()
}
