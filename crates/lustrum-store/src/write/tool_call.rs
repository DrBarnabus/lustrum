use lustrum_model::{ToolCall, ToolResult, ToolStart};
use rusqlite::{Row, params};

use super::{
    Writer, integer, optional_integer,
    shared::{newest, newest_of},
    source::Item,
};
use crate::WriteError;

const EXACT: &str = "exact";
const DERIVED: &str = "derived";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    tool_id: i64,
    descriptor_id: Option<i64>,
    called_at: i64,
    input_bytes: Option<i64>,
    pub source_item_id: i64,
    source_position: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precedence {
    /// The new one, which has every call of the message.
    Whole,
    /// The new one. The stored one fills gaps.
    New,
    /// The stored one. The new one fills gaps.
    Stored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Finish {
    /// When, and with what outcome.
    end: (i64, String),
    result_bytes: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Facts {
    call: Option<(i64, Call)>,
    exact_start: Option<i64>,
    finish: Option<Finish>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Described {
    facts: Facts,
    start_parser_version: u32,
    result_parser_version: u32,
}

#[derive(Default)]
struct StoredToolCall {
    change_number: Option<i64>,
    described: Described,
}

fn read(row: &Row<'_>) -> rusqlite::Result<StoredToolCall> {
    let message_id: Option<i64> = row.get("message_id")?;
    let call = match message_id {
        None => None,
        Some(message_id) => Some((
            message_id,
            Call {
                tool_id: row.get("tool_id")?,
                descriptor_id: row.get("descriptor_id")?,
                called_at: row.get("called_at")?,
                input_bytes: row.get("input_bytes")?,
                source_item_id: row.get("source_item_id")?,
                source_position: row.get("source_position")?,
            },
        )),
    };
    let timing_source: Option<String> = row.get("timing_source")?;
    let exact_start = match timing_source.as_deref() {
        Some(EXACT) => row.get("started_at")?,
        _ => None,
    };
    let ended_at: Option<i64> = row.get("ended_at")?;
    let finish = match ended_at {
        None => None,
        Some(ended_at) => Some(Finish {
            end: (ended_at, row.get("outcome")?),
            result_bytes: row.get("result_bytes")?,
        }),
    };
    Ok(StoredToolCall {
        change_number: row.get("change_number")?,
        described: Described {
            facts: Facts {
                call,
                exact_start,
                finish,
            },
            start_parser_version: row.get("start_parser_version")?,
            result_parser_version: row.get("result_parser_version")?,
        },
    })
}

impl Writer<'_> {
    pub fn describe_tool_call(&mut self, item: &Item<'_>, call: &ToolCall) -> Result<Call, WriteError> {
        Ok(Call {
            tool_id: self.tool(item, &call.tool)?,
            descriptor_id: match &call.descriptor {
                Some(descriptor) => Some(self.descriptor(descriptor)?),
                None => None,
            },
            called_at: call.called_at,
            input_bytes: optional_integer(call.input_bytes)?,
            source_item_id: item.id,
            source_position: integer(call.position)?,
        })
    }

    pub fn store_message_tool_calls(
        &mut self,
        message_id: i64,
        precedence: Precedence,
        calls: Vec<(&str, Call)>,
    ) -> Result<(), WriteError> {
        if precedence == Precedence::Whole {
            self.detach_other_tool_calls(message_id, &calls)?;
        }
        for (id, call) in calls {
            let stored = self.load_tool_call(id)?;
            let mut described = stored.described.clone();
            described.facts.call = match described.facts.call {
                Some((owner, known)) if owner == message_id && precedence != Precedence::Whole => {
                    let (first, other) = match precedence {
                        Precedence::Stored => (known, call),
                        _ => (call, known),
                    };
                    let combined = Call {
                        descriptor_id: first.descriptor_id.or(other.descriptor_id),
                        input_bytes: first.input_bytes.or(other.input_bytes),
                        ..first
                    };
                    Some((message_id, combined))
                }
                _ => Some((message_id, call)),
            };
            self.save_tool_call(id, &stored, &described)?;
        }
        Ok(())
    }

    fn detach_other_tool_calls(&self, message_id: i64, calls: &[(&str, Call)]) -> Result<(), WriteError> {
        let stored = self.list(
            "SELECT external_id FROM tool_call WHERE message_id = ?1",
            [message_id],
            |row| row.get::<_, String>(0),
        )?;
        for id in stored.iter().filter(|stored| !calls.iter().any(|(id, _)| id == stored)) {
            let stored = self.load_tool_call(id)?;
            let mut described = stored.described.clone();
            described.facts.call = None;
            self.save_tool_call(id, &stored, &described)?;
        }
        Ok(())
    }

    pub fn store_tool_start(&mut self, item: &Item<'_>, start: &ToolStart) -> Result<(), WriteError> {
        let stored = self.load_tool_call(&start.tool_call)?;
        let mut described = stored.described.clone();
        let age = item.parser_version.cmp(&described.start_parser_version);
        described.facts.exact_start = newest(age, described.facts.exact_start, Some(start.started_at), Ord::min);
        described.start_parser_version = item.parser_version.max(described.start_parser_version);
        self.save_tool_call(&start.tool_call, &stored, &described)
    }

    pub fn store_tool_result(&mut self, item: &Item<'_>, result: &ToolResult) -> Result<(), WriteError> {
        let stored = self.load_tool_call(&result.tool_call)?;
        let mut described = stored.described.clone();
        let read_now = Finish {
            end: (result.ended_at, result.outcome.name().to_owned()),
            result_bytes: optional_integer(result.result_bytes)?,
        };
        let age = item.parser_version.cmp(&described.result_parser_version);
        described.facts.finish = Some(match described.facts.finish {
            Some(known) => Finish {
                end: newest_of(age, known.end, read_now.end, Ord::min),
                result_bytes: newest(age, known.result_bytes, read_now.result_bytes, Ord::max),
            },
            None => read_now,
        });
        described.result_parser_version = item.parser_version.max(described.result_parser_version);
        self.save_tool_call(&result.tool_call, &stored, &described)
    }

    fn load_tool_call(&self, id: &str) -> Result<StoredToolCall, WriteError> {
        let stored = self.find("SELECT * FROM tool_call WHERE external_id = ?1", [id], read)?;
        Ok(stored.unwrap_or_default())
    }

    fn save_tool_call(&self, id: &str, stored: &StoredToolCall, described: &Described) -> Result<(), WriteError> {
        let change_number = match stored.change_number {
            Some(_) if stored.described == *described => return Ok(()),
            Some(change_number) => self
                .changes
                .next_if(stored.described.facts != described.facts, change_number),
            None => self.changes.next(),
        };
        let Facts {
            call,
            exact_start,
            finish,
        } = &described.facts;
        let message_id = call.as_ref().map(|(message_id, _)| message_id);
        let call = call.as_ref().map(|(_, call)| call);
        let called_at = call.map(|call| call.called_at);
        let timing_source = match (exact_start, called_at) {
            (Some(_), _) => Some(EXACT),
            (None, Some(_)) => Some(DERIVED),
            (None, None) => None,
        };
        self.execute(
            "INSERT INTO tool_call (change_number, external_id, message_id, tool_id, descriptor_id, called_at,
                                    started_at, timing_source, ended_at, outcome, input_bytes, result_bytes,
                                    source_item_id, source_position, start_parser_version, result_parser_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT (external_id) DO UPDATE SET
                 change_number = excluded.change_number, message_id = excluded.message_id,
                 tool_id = excluded.tool_id, descriptor_id = excluded.descriptor_id, called_at = excluded.called_at,
                 started_at = excluded.started_at, timing_source = excluded.timing_source,
                 ended_at = excluded.ended_at, outcome = excluded.outcome, input_bytes = excluded.input_bytes,
                 result_bytes = excluded.result_bytes, source_item_id = excluded.source_item_id,
                 source_position = excluded.source_position, start_parser_version = excluded.start_parser_version,
                 result_parser_version = excluded.result_parser_version",
            params![
                change_number,
                id,
                message_id,
                call.map(|call| call.tool_id),
                call.and_then(|call| call.descriptor_id),
                called_at,
                exact_start.or(called_at),
                timing_source,
                finish.as_ref().map(|finish| finish.end.0),
                finish.as_ref().map(|finish| &finish.end.1),
                call.and_then(|call| call.input_bytes),
                finish.as_ref().and_then(|finish| finish.result_bytes),
                call.map(|call| call.source_item_id),
                call.map(|call| call.source_position),
                described.start_parser_version,
                described.result_parser_version
            ],
        )
    }
}
