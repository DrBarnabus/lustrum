use lustrum_model::{ClientRequest, Message, ModelCall};
use rusqlite::{Row, params};

use super::{
    Writer, integer,
    model_call::{self, Calls},
    optional_integer, prefer,
    source::Item,
    tool_call::{Call, Precedence},
};
use crate::WriteError;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Facts {
    thread_id: i64,
    turn_id: Option<i64>,
    location_id: Option<i64>,
    occurred_at: i64,
    ended_at: i64,
    stop_reason: Option<String>,
    skill_id: Option<i64>,
    effort: Option<String>,
    context_tokens: Option<i64>,
    source_item_id: i64,
    source_position: i64,
    /// Only a client request has one.
    purpose: Option<String>,
    request_turn: Option<String>,
}

/// In place of the reading of a message whose item expired and came back with other content. What the item says from then
/// on can be less than what it said before, so it only completes the message, like any other copy.
const KEPT: i64 = -1;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Described {
    reading: i64,
    last_position: i64,
    facts: Facts,
}

struct StoredMessage {
    id: i64,
    change_number: i64,
    described: Described,
}

enum Effect {
    Replaces,
    Extends {
        is_later: bool,
    },
    /// As [`Self::Extends`], but its positions can't be compared with the stored ones.
    Completes {
        is_later: bool,
    },
    Nothing,
}

struct Owner {
    source: String,
    name: String,
    parser_version: u32,
    expired: bool,
}

impl StoredMessage {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            change_number: row.get("change_number")?,
            described: Described {
                reading: row.get("reading")?,
                last_position: row.get("last_source_position")?,
                facts: Facts {
                    thread_id: row.get("thread_id")?,
                    turn_id: row.get("turn_id")?,
                    location_id: row.get("location_id")?,
                    occurred_at: row.get("occurred_at")?,
                    ended_at: row.get("ended_at")?,
                    stop_reason: row.get("stop_reason")?,
                    skill_id: row.get("skill_id")?,
                    effort: row.get("effort")?,
                    context_tokens: row.get("context_tokens")?,
                    source_item_id: row.get("source_item_id")?,
                    source_position: row.get("source_position")?,
                    purpose: row.get("purpose")?,
                    request_turn: row.get("request_turn")?,
                },
            },
        })
    }
}

impl Described {
    fn extended_by(&self, read_now: Self, is_later: bool) -> Self {
        let (new, old) = (read_now.facts, self.facts.clone());
        Self {
            reading: self.reading,
            last_position: if is_later {
                read_now.last_position
            } else {
                self.last_position
            },
            facts: Facts {
                thread_id: if is_later { new.thread_id } else { old.thread_id },
                turn_id: prefer(is_later, new.turn_id, old.turn_id),
                location_id: prefer(is_later, new.location_id, old.location_id),
                occurred_at: old.occurred_at.min(new.occurred_at),
                ended_at: old.ended_at.max(new.ended_at),
                stop_reason: prefer(is_later, new.stop_reason, old.stop_reason),
                skill_id: prefer(is_later, new.skill_id, old.skill_id),
                effort: prefer(is_later, new.effort, old.effort),
                context_tokens: prefer(is_later, new.context_tokens, old.context_tokens),
                source_item_id: old.source_item_id,
                source_position: old.source_position,
                purpose: prefer(is_later, new.purpose, old.purpose),
                request_turn: prefer(is_later, new.request_turn, old.request_turn),
            },
        }
    }
}

impl Writer<'_> {
    pub fn store_message(&mut self, item: &Item<'_>, message: &Message) -> Result<(), WriteError> {
        // Everything named is looked up even if this copy loses, so the same rows exist whichever copy arrives first.
        let read_now = self.describe_message(item, message)?;
        let calls = self.describe_model_calls(&message.model_calls)?;
        let mut tool_calls = Vec::with_capacity(message.tool_calls.len());
        for call in &message.tool_calls {
            tool_calls.push((call.id.as_str(), self.describe_tool_call(item, call)?));
        }
        self.store_copy(item, &message.id, read_now, calls, tool_calls)
    }

    pub fn store_client_request(&mut self, item: &Item<'_>, request: &ClientRequest) -> Result<(), WriteError> {
        let read_now = self.describe_client_request(item, request)?;
        let calls = self.describe_model_calls(&request.model_calls)?;
        self.store_copy(item, &request.id, read_now, calls, Vec::new())
    }

    /// A message belongs to one item: the one that has it earliest, or on a tie one that has expired, or else the one
    /// whose source name and then item name sorts first. What an item had when it expired may be nowhere else, so other
    /// copies of the same transcript only complete it, also what the item itself says once it is back.
    fn store_copy(
        &mut self,
        item: &Item<'_>,
        external_id: &str,
        read_now: Described,
        calls: Vec<model_call::Facts>,
        mut tool_calls: Vec<(&str, Call)>,
    ) -> Result<(), WriteError> {
        let stored = self.find(
            "SELECT * FROM message WHERE external_id = ?1",
            [external_id],
            StoredMessage::read,
        )?;
        let Some(stored) = stored else {
            let id = self.insert_message(external_id, &read_now)?;
            self.store_model_calls(id, Calls::Replaced(calls), read_now.facts.occurred_at)?;
            return self.store_message_tool_calls(id, Precedence::Whole, tool_calls);
        };

        let known = &stored.described;
        let (described, precedence, is_later) = match self.effect(item, &read_now, known)? {
            Effect::Replaces => (read_now, Precedence::Whole, true),
            Effect::Extends { is_later } => (known.extended_by(read_now, is_later), Precedence::Stored, is_later),
            Effect::Completes { is_later } => {
                let is_back = known.facts.source_item_id == item.id;
                for (_, call) in &mut tool_calls {
                    call.source_item_id = known.facts.source_item_id;
                }
                let described = Described {
                    reading: if is_back { KEPT } else { known.reading },
                    last_position: known.last_position,
                    ..known.extended_by(read_now, is_later)
                };
                let precedence = if is_later { Precedence::New } else { Precedence::Stored };
                (described, precedence, is_later)
            }
            Effect::Nothing => {
                for (call, _) in tool_calls {
                    self.tool_call(call)?;
                }
                return Ok(());
            }
        };
        let calls = if precedence == Precedence::Whole || (is_later && !calls.is_empty()) {
            Calls::Replaced(calls)
        } else {
            Calls::Fallback(calls)
        };
        if described != stored.described {
            let changed = described.facts != stored.described.facts;
            let change_number = self.changes.next_if(changed, stored.change_number);
            self.save_message(change_number, external_id, &described)?;
        }
        let occurred_at = described.facts.occurred_at;
        self.store_model_calls(stored.id, calls, occurred_at)?;
        self.store_message_tool_calls(stored.id, precedence, tool_calls)
    }

    fn effect(&self, item: &Item<'_>, read_now: &Described, known: &Described) -> Result<Effect, WriteError> {
        let (new, old) = (&read_now.facts, &known.facts);
        let is_same_item = old.source_item_id == item.id;
        let is_same_reading = is_same_item && known.reading == read_now.reading;
        let comes_back = is_same_item && !is_same_reading && item.was_expired;
        let is_kept = comes_back || known.reading == KEPT;
        if is_same_item && !is_kept {
            return Ok(if is_same_reading || item.has_newer_parser {
                Effect::Extends {
                    is_later: is_same_reading && read_now.last_position > known.last_position,
                }
            } else {
                Effect::Replaces
            });
        }
        let owner = self.owner(old.source_item_id)?;
        let is_kept = is_kept || owner.expired;
        // A newer parser can find that a message belongs to another thread.
        let is_same_transcript = new.thread_id == old.thread_id || owner.name == item.name;
        if is_kept && is_same_transcript {
            // Positions in two items can't be compared.
            return Ok(Effect::Completes {
                is_later: (new.ended_at, item.parser_version) >= (old.ended_at, owner.parser_version),
            });
        }
        let copy = (new.occurred_at, true, item.source, item.name);
        Ok(if copy < (old.occurred_at, !is_kept, &owner.source, &owner.name) {
            Effect::Replaces
        } else {
            Effect::Nothing
        })
    }

    fn describe_message(&mut self, item: &Item<'_>, message: &Message) -> Result<Described, WriteError> {
        let thread_id = self.thread(item, &message.thread)?;
        let turn_id = match &message.turn {
            Some(turn) => Some(self.turn(thread_id, turn)?),
            None => None,
        };
        let location_id = match &message.location {
            Some(location) => Some(self.location(item, location)?),
            None => None,
        };
        let skill_id = match &message.skill {
            Some(skill) => Some(self.descriptor(skill)?),
            None => None,
        };
        Ok(Described {
            reading: item.reading.into(),
            last_position: integer(message.positions.last)?,
            facts: Facts {
                thread_id,
                turn_id,
                location_id,
                occurred_at: message.occurred_at,
                ended_at: message.ended_at.max(message.occurred_at),
                stop_reason: message.stop_reason.clone(),
                skill_id,
                effort: message.effort.clone(),
                context_tokens: optional_integer(message.context_tokens)?,
                source_item_id: item.id,
                source_position: integer(message.positions.first)?,
                purpose: None,
                request_turn: None,
            },
        })
    }

    fn describe_client_request(&mut self, item: &Item<'_>, request: &ClientRequest) -> Result<Described, WriteError> {
        let position = integer(request.position)?;
        Ok(Described {
            reading: item.reading.into(),
            last_position: position,
            facts: Facts {
                thread_id: self.thread(item, &request.thread)?,
                turn_id: None,
                location_id: match &request.location {
                    Some(location) => Some(self.location(item, location)?),
                    None => None,
                },
                occurred_at: request.started_at,
                ended_at: request.ended_at.max(request.started_at),
                stop_reason: None,
                skill_id: None,
                effort: request.effort.clone(),
                context_tokens: None,
                source_item_id: item.id,
                source_position: position,
                purpose: Some(request.purpose.name().to_owned()),
                request_turn: request.turn.clone(),
            },
        })
    }

    fn describe_model_calls(&mut self, calls: &[ModelCall]) -> Result<Vec<model_call::Facts>, WriteError> {
        calls.iter().map(|call| self.describe_model_call(call)).collect()
    }

    fn owner(&self, item_id: i64) -> Result<Owner, WriteError> {
        let owner = self.find(
            "SELECT source.name, source_item.name, parser_version, expired
             FROM source_item JOIN source ON source.id = source_id WHERE source_item.id = ?1",
            [item_id],
            |row| {
                Ok(Owner {
                    source: row.get(0)?,
                    name: row.get(1)?,
                    parser_version: row.get(2)?,
                    expired: row.get(3)?,
                })
            },
        )?;
        owner.ok_or(WriteError::UnknownSourceItem)
    }

    fn insert_message(&self, external_id: &str, described: &Described) -> Result<i64, WriteError> {
        self.save_message(self.changes.next(), external_id, described)?;
        Ok(self.connection.last_insert_rowid())
    }

    fn save_message(&self, change_number: i64, external_id: &str, described: &Described) -> Result<(), WriteError> {
        let facts = &described.facts;
        self.execute(
            "INSERT INTO message (change_number, external_id, thread_id, turn_id, location_id, occurred_at, ended_at,
                                  stop_reason, skill_id, effort, context_tokens, source_item_id, source_position,
                                  last_source_position, reading, purpose, request_turn)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT (external_id) DO UPDATE SET
                 change_number = excluded.change_number, thread_id = excluded.thread_id, turn_id = excluded.turn_id,
                 location_id = excluded.location_id, occurred_at = excluded.occurred_at,
                 ended_at = excluded.ended_at, stop_reason = excluded.stop_reason, skill_id = excluded.skill_id,
                 effort = excluded.effort, context_tokens = excluded.context_tokens,
                 source_item_id = excluded.source_item_id, source_position = excluded.source_position,
                 last_source_position = excluded.last_source_position, reading = excluded.reading,
                 purpose = excluded.purpose, request_turn = excluded.request_turn",
            params![
                change_number,
                external_id,
                facts.thread_id,
                facts.turn_id,
                facts.location_id,
                facts.occurred_at,
                facts.ended_at,
                facts.stop_reason,
                facts.skill_id,
                facts.effort,
                facts.context_tokens,
                facts.source_item_id,
                facts.source_position,
                described.last_position,
                described.reading,
                facts.purpose,
                facts.request_turn
            ],
        )
    }
}
