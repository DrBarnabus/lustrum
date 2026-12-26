use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    ops::RangeInclusive,
};

use lustrum_model::{
    Compaction, LongContext, Outcome, PriceOrigin, Project, RecordedTotal, RecordedUsage, StartedBy, ToolResult,
    ToolStart, Turn, TurnSpan,
};
use proptest::{
    collection::vec,
    option,
    prelude::*,
    sample::{Index, select},
};

use super::*;

const ITEMS: [(&str, &str); 4] = [
    ("home", "item-1"),
    ("home", "item-2"),
    ("work", "item-1"),
    ("work", "item-2"),
];

/// One line of a made-up source file. Positions are filled in from where it stands in the file.
#[derive(Debug, Clone)]
enum Record {
    Session(Session),
    Thread(Thread),
    Turn(Turn),
    TurnSpan(TurnSpan),
    Message(Message),
    ClientRequest(ClientRequest),
    ToolStart(ToolStart),
    ToolResult(ToolResult),
    Compaction(Compaction),
    RecordedTotal(RecordedTotal),
}

fn text(prefix: &'static str) -> impl Strategy<Value = String> {
    (0..3_u8).prop_map(move |n| format!("{prefix}-{n}"))
}

fn known(prefix: &'static str) -> impl Strategy<Value = Option<String>> {
    option::of(text(prefix))
}

fn time() -> impl Strategy<Value = i64> {
    0..6_i64
}

fn thread_id() -> impl Strategy<Value = ThreadId> {
    prop_oneof![Just(ThreadId::Main), text("agent").prop_map(ThreadId::Subagent)]
}

fn thread_key() -> impl Strategy<Value = ThreadKey> {
    (text("session"), thread_id()).prop_map(|(session, thread)| ThreadKey { session, thread })
}

fn tool_call_id() -> impl Strategy<Value = String> {
    (text("message"), text("call")).prop_map(|(message, call)| format!("{message}-{call}"))
}

fn any_session() -> impl Strategy<Value = Session> {
    let project = (text("/repo"), text("shop")).prop_map(|(root_path, display_name)| Project {
        root_path,
        host: None,
        display_name,
    });
    let guess = text("/guess").prop_map(|root_path| Project {
        display_name: root_path.clone(),
        root_path,
        host: None,
    });
    (
        (text("session"), any::<bool>()),
        option::of(time()),
        option::of(time()),
        (option::of(project), option::of(guess)),
        (known("/dir"), known("entry"), known("title"), known("version")),
    )
        .prop_map(
            |((id, holds_main_thread), first_event_at, last_event_at, (project, guessed_project), facts)| Session {
                holds_main_thread,
                first_event_at,
                last_event_at,
                project,
                guessed_project,
                start_directory: facts.0,
                entrypoint: facts.1,
                title: facts.2,
                client_version: facts.3,
                ..session(&id, 0)
            },
        )
}

fn any_thread() -> impl Strategy<Value = Thread> {
    (
        thread_key(),
        known("type"),
        known("model"),
        known("effort"),
        option::of(0..3_u32),
        option::of(thread_id()),
        option::of(tool_call_id()),
    )
        .prop_map(
            |(key, subagent_type, model, effort, depth, parent, spawning_tool_call)| Thread {
                key,
                subagent_type,
                model,
                effort,
                depth,
                parent,
                spawning_tool_call,
            },
        )
}

fn any_model_call() -> impl Strategy<Value = ModelCall> {
    (known("model"), known("speed"), 0..3_u64, 0..3_u64, 0..3_u64).prop_map(
        |(model, speed, web_searches, input, cache_read)| ModelCall {
            kind: ModelCallKind::Message,
            model,
            speed,
            inference_region: None,
            web_searches,
            tokens: Tokens {
                input: input * 1_000,
                cache_read,
                ..Tokens::default()
            },
        },
    )
}

fn any_tool_call() -> impl Strategy<Value = ToolCall> {
    (
        text("call"),
        text("tool"),
        select(vec![ToolKind::Shell, ToolKind::FileRead, ToolKind::Search]),
        known("server"),
        known("descriptor"),
        option::of(0..3_u64),
    )
        .prop_map(|(id, name, kind, mcp_server, descriptor, input_bytes)| ToolCall {
            tool: Tool { name, kind, mcp_server },
            descriptor,
            input_bytes,
            ..tool_call(&id, 0, 0)
        })
}

fn any_location() -> impl Strategy<Value = Location> {
    (text("/dir"), known("branch"), known("worktree"), known("/guess")).prop_map(
        |(directory, branch, worktree, guessed_worktree)| Location {
            host: None,
            directory,
            branch,
            worktree,
            guessed_worktree,
        },
    )
}

fn any_client_request() -> impl Strategy<Value = ClientRequest> {
    (
        (text("request"), thread_key(), select(RequestPurpose::ALL)),
        (time(), 0..3_i64),
        (known("turn"), option::of(any_location()), known("effort")),
        vec(any_model_call(), 0..3),
    )
        .prop_map(
            |((id, thread, purpose), (started_at, duration), (turn, location, effort), model_calls)| ClientRequest {
                thread,
                purpose,
                ended_at: started_at + duration,
                turn,
                location,
                effort,
                model_calls,
                ..client_request(&id, 0, started_at)
            },
        )
}

fn any_message() -> impl Strategy<Value = Message> {
    (
        (text("message"), thread_key(), time(), 0..3_i64),
        (known("turn"), option::of(any_location()), known("stop"), known("skill")),
        (known("effort"), option::of(0..3_u64)),
        vec(any_model_call(), 0..3),
        vec(any_tool_call(), 0..3),
    )
        .prop_map(|(place, facts, more, model_calls, mut tool_calls)| {
            let (id, thread, occurred_at, duration) = place;
            tool_calls.sort_by(|one, other| one.id.cmp(&other.id));
            tool_calls.dedup_by(|one, other| one.id == other.id);
            for call in &mut tool_calls {
                call.id = format!("{id}-{}", call.id);
                call.called_at = occurred_at;
            }
            Message {
                thread,
                ended_at: occurred_at + duration,
                turn: facts.0,
                location: facts.1,
                stop_reason: facts.2,
                skill: facts.3,
                effort: more.0,
                context_tokens: more.1,
                model_calls,
                tool_calls,
                ..message(&id, 0, occurred_at)
            }
        })
}

fn any_result() -> impl Strategy<Value = ToolResult> {
    let outcome = prop_oneof![Just(Outcome::Succeeded), Just(Outcome::Failed), Just(Outcome::Denied)];
    (tool_call_id(), time(), outcome, option::of(0..3_u64)).prop_map(|(tool_call, ended_at, outcome, result_bytes)| {
        ToolResult {
            tool_call,
            ended_at,
            outcome,
            result_bytes,
        }
    })
}

fn any_recorded_total() -> impl Strategy<Value = RecordedTotal> {
    (
        text("session"),
        option::of(time()),
        prop::collection::btree_map(known("model"), 0..3_u64, 1..3),
    )
        .prop_map(|(session, latest_message_at, models)| RecordedTotal {
            session,
            position: 0,
            latest_message_at,
            usage: models
                .into_iter()
                .map(|(model, input_tokens)| RecordedUsage {
                    model,
                    web_searches: 0,
                    input_tokens,
                    output_tokens: 0,
                    thinking_tokens: None,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    cache_write_5m_tokens: None,
                    cache_write_1h_tokens: None,
                    cost_nanodollars: None,
                })
                .collect(),
        })
}

fn any_record() -> impl Strategy<Value = Record> {
    let starter = option::of(select(StartedBy::ALL));
    let turn =
        (thread_key(), text("turn"), option::of(time()), starter).prop_map(|(thread, id, started_at, started_by)| {
            Turn {
                thread,
                id,
                started_at,
                started_by,
            }
        });
    let span = (thread_key(), text("turn"), text("span"), time(), 0..3_u64).prop_map(
        |(thread, turn, id, ended_at, duration_ms)| TurnSpan {
            thread,
            turn,
            id,
            ended_at,
            duration_ms,
        },
    );
    let start = (tool_call_id(), time()).prop_map(|(tool_call, started_at)| ToolStart { tool_call, started_at });
    let compaction = (
        thread_key(),
        text("compaction"),
        time(),
        known("trigger"),
        option::of(0..3_u64),
    )
        .prop_map(|(thread, id, occurred_at, triggered_by, tokens_before)| Compaction {
            thread,
            id,
            occurred_at,
            triggered_by,
            tokens_before,
            tokens_after: None,
            duration_ms: None,
        });
    prop_oneof![
        2 => any_session().prop_map(Record::Session),
        2 => any_thread().prop_map(Record::Thread),
        1 => turn.prop_map(Record::Turn),
        1 => span.prop_map(Record::TurnSpan),
        6 => any_message().prop_map(Record::Message),
        2 => any_client_request().prop_map(Record::ClientRequest),
        1 => start.prop_map(Record::ToolStart),
        2 => any_result().prop_map(Record::ToolResult),
        1 => compaction.prop_map(Record::Compaction),
        1 => any_recorded_total().prop_map(Record::RecordedTotal),
    ]
}

/// What a newer parser makes of the same line. It may understand anything differently but the ID and time of a message or
/// client request.
fn read_again(old: &Record, new: Record) -> Record {
    match (old, new) {
        (Record::Message(old), Record::Message(mut new)) => {
            let duration = new.ended_at - new.occurred_at;
            for call in &mut new.tool_calls {
                let name = call.id.strip_prefix(&new.id).unwrap_or_default();
                call.id = format!("{}{name}", old.id);
                call.called_at = old.occurred_at;
            }
            Record::Message(Message {
                id: old.id.clone(),
                occurred_at: old.occurred_at,
                ended_at: old.occurred_at + duration,
                ..new
            })
        }
        (Record::ClientRequest(old), Record::ClientRequest(new)) => Record::ClientRequest(ClientRequest {
            id: old.id.clone(),
            started_at: old.started_at,
            ended_at: old.started_at + new.ended_at - new.started_at,
            ..new
        }),
        (Record::Message(_) | Record::ClientRequest(_), _) | (_, Record::Message(_) | Record::ClientRequest(_)) => {
            old.clone()
        }
        (_, new) => new,
    }
}

#[derive(Debug, Clone)]
struct Reading {
    number: u32,
    parser_version: u32,
    /// Where the item ended when this reading of a known item began, which its first batch has to reach.
    known_end: Option<usize>,
    records: Vec<Record>,
}

impl Reading {
    fn new(earlier: &[Self], parser_version: u32, end: &Index, records: Vec<Record>) -> Self {
        Self {
            number: u32::try_from(earlier.len()).unwrap(),
            parser_version,
            known_end: (!earlier.is_empty()).then(|| records.len().min(end.index(records.len().max(1)) + 1)),
            records,
        }
    }
}

#[derive(Debug, Clone)]
struct File {
    readings: Vec<Reading>,
}

impl File {
    fn last_reading(&self) -> Self {
        Self {
            readings: self.readings.last().cloned().into_iter().collect(),
        }
    }
}

/// A file whose content may be replaced once, and which a newer parser may start to read at any point.
fn any_file(contents: RangeInclusive<usize>) -> impl Strategy<Value = File> {
    let lines = vec((any_record(), any_record()), 0..10);
    (vec(lines, contents), 0..5_usize, any::<Index>()).prop_map(|(contents, upgraded_at, end)| {
        let mut readings = Vec::new();
        for (index, lines) in contents.into_iter().enumerate() {
            if index <= upgraded_at {
                let records = lines.iter().map(|(old, _)| old.clone()).collect();
                readings.push(Reading::new(&readings, 1, &end, records));
            }
            if index >= upgraded_at {
                let records = lines.into_iter().map(|(old, new)| read_again(&old, new)).collect();
                readings.push(Reading::new(&readings, 2, &end, records));
            }
        }
        File { readings }
    })
}

fn any_files() -> impl Strategy<Value = Vec<File>> {
    vec(any_file(1..=2), 1..=ITEMS.len()).prop_map(settled)
}

/// Keeps to what the store relies on: a copy of a message always starts at the same time and with its earliest record,
/// and once two parser versions are involved, each reads the same from every record of the same thing.
fn settled(mut files: Vec<File>) -> Vec<File> {
    let has_two_versions = files
        .iter()
        .flat_map(|file| &file.readings)
        .any(|reading| reading.parser_version == 2);
    let mut agreed: HashMap<(u32, String), Record> = HashMap::new();
    let mut servers: HashMap<(u32, String), Option<String>> = HashMap::new();
    for file in &mut files {
        let mut starts: HashMap<String, i64> = HashMap::new();
        for reading in &mut file.readings {
            let version = reading.parser_version;
            let mut seen = HashSet::new();
            for record in &mut reading.records {
                if let Record::Message(message) = record {
                    let duration = message.ended_at - message.occurred_at;
                    let start = *starts.entry(message.id.clone()).or_insert(message.occurred_at);
                    message.occurred_at = if seen.insert(message.id.clone()) {
                        start
                    } else {
                        message.occurred_at.max(start)
                    };
                    message.ended_at = message.occurred_at + duration;
                    for call in &mut message.tool_calls {
                        call.called_at = message.occurred_at;
                        if has_two_versions {
                            let server = servers.entry((version, call.tool.name.clone()));
                            call.tool.mcp_server = server.or_insert_with(|| call.tool.mcp_server.clone()).clone();
                        }
                    }
                }
                if let Record::ClientRequest(request) = record {
                    let duration = request.ended_at - request.started_at;
                    let start = *starts.entry(request.id.clone()).or_insert(request.started_at);
                    request.started_at = if seen.insert(request.id.clone()) {
                        start
                    } else {
                        request.started_at.max(start)
                    };
                    request.ended_at = request.started_at + duration;
                }
                let key = match record {
                    Record::Turn(turn) => format!("{:?} {}", turn.thread, turn.id),
                    Record::Compaction(compaction) => format!("{:?} {}", compaction.thread, compaction.id),
                    Record::ToolResult(result) => result.tool_call.clone(),
                    _ => continue,
                };
                if has_two_versions {
                    *record = agreed.entry((version, key)).or_insert_with(|| record.clone()).clone();
                }
            }
        }
    }
    files
}

fn position(index: usize) -> u64 {
    u64::try_from(index).unwrap() * 10
}

fn read(item: usize, reading: &Reading, from: usize, to: usize, merges: bool) -> Batch {
    let (source, name) = ITEMS[item];
    let mut batch = Batch {
        source: source.to_owned(),
        parser_version: reading.parser_version,
        reading: reading.number,
        checkpoint: to.to_le_bytes().to_vec(),
        ..batch(name)
    };
    for (index, record) in reading.records.iter().enumerate().take(to).skip(from) {
        let position = position(index);
        match record.clone() {
            Record::Session(mut session) => {
                session.last_position = position;
                let known = batch.sessions.iter_mut().rfind(|known| known.id == session.id);
                match known.filter(|known| merges && agree(&known.project, &session.project)) {
                    Some(known) => merge_session(known, session),
                    None => batch.sessions.push(session),
                }
            }
            Record::Thread(thread) => batch.threads.push(thread),
            Record::Turn(turn) => batch.turns.push(turn),
            Record::TurnSpan(span) => batch.turn_spans.push(span),
            Record::Message(mut message) => {
                message.positions = at(position);
                for call in &mut message.tool_calls {
                    call.position = position;
                }
                let known = batch
                    .messages
                    .iter_mut()
                    .rfind(|known| known.id == message.id)
                    .filter(|known| merges && can_merge(known, &message));
                match known {
                    Some(known) => merge_message(known, message),
                    None => batch.messages.push(message),
                }
            }
            Record::ClientRequest(request) => batch.client_requests.push(ClientRequest { position, ..request }),
            Record::ToolStart(start) => batch.tool_starts.push(start),
            Record::ToolResult(result) => batch.tool_results.push(result),
            Record::Compaction(compaction) => batch.compactions.push(compaction),
            Record::RecordedTotal(total) => batch.recorded_totals.push(RecordedTotal { position, ..total }),
        }
    }
    batch
}

fn agree<T: PartialEq>(one: &Option<T>, other: &Option<T>) -> bool {
    one.is_none() || other.is_none() || one == other
}

/// Whether merging would drop a name, which the store would otherwise have kept a row for.
fn can_merge(known: &Message, next: &Message) -> bool {
    let models = |message: &Message| {
        message
            .model_calls
            .iter()
            .map(|call| call.model.clone())
            .collect::<Vec<_>>()
    };
    known.thread == next.thread
        && agree(&known.turn, &next.turn)
        && agree(&known.location, &next.location)
        && agree(&known.skill, &next.skill)
        && (known.model_calls.is_empty() || next.model_calls.is_empty() || models(known) == models(next))
        && known.tool_calls.iter().all(|known| {
            let same = next.tool_calls.iter().find(|next| next.id == known.id);
            same.is_none_or(|next| next.tool == known.tool && agree(&next.descriptor, &known.descriptor))
        })
}

fn merge_session(known: &mut Session, next: Session) {
    known.last_position = next.last_position;
    known.first_event_at = [known.first_event_at, next.first_event_at].into_iter().flatten().min();
    known.last_event_at = known.last_event_at.max(next.last_event_at);
    known.project = next.project.or(known.project.take());
    known.guessed_project = known.guessed_project.take().or(next.guessed_project);
    known.start_directory = known.start_directory.take().or(next.start_directory);
    known.entrypoint = known.entrypoint.take().or(next.entrypoint);
    known.title = next.title.or(known.title.take());
    known.client_version = next.client_version.or(known.client_version.take());
}

fn merge_message(known: &mut Message, next: Message) {
    known.thread = next.thread;
    known.positions.last = next.positions.last;
    known.occurred_at = known.occurred_at.min(next.occurred_at);
    known.ended_at = known.ended_at.max(next.ended_at);
    known.turn = next.turn.or(known.turn.take());
    known.location = next.location.or(known.location.take());
    known.stop_reason = next.stop_reason.or(known.stop_reason.take());
    known.skill = next.skill.or(known.skill.take());
    known.effort = next.effort.or(known.effort.take());
    known.context_tokens = next.context_tokens.or(known.context_tokens);
    if !next.model_calls.is_empty() {
        known.model_calls = next.model_calls;
    }
    for call in next.tool_calls {
        match known.tool_calls.iter_mut().find(|known| known.id == call.id) {
            Some(known) => {
                known.descriptor = known.descriptor.take().or(call.descriptor);
                known.input_bytes = known.input_bytes.or(call.input_bytes);
            }
            None => known.tool_calls.push(call),
        }
    }
}

fn priced_store() -> Store {
    let mut store = empty_store();
    let mut dear = price("model-0", 3);
    dear.rates.input *= 2;
    dear.speed_multipliers.insert("speed-0".to_owned(), 2_000_000);
    for (origin, price) in [
        (PriceOrigin::Bundled, price("model-0", 1)),
        (PriceOrigin::Downloaded, dear),
        (PriceOrigin::Override, price("model-1", 2)),
    ] {
        store.replace_prices(origin, &[price]).unwrap();
    }
    store
}

fn any_price() -> impl Strategy<Value = Price> {
    (
        (text("model"), time(), 1..4_u64),
        option::of(1..3_u64),
        option::of(1..3_u64),
        option::of(1..3_u64),
    )
        .prop_map(|((model, starts_at, dollars), web_search, speed, long)| {
            let mut price = with_input(price(&model, starts_at), dollars);
            price.web_search_nanodollars = web_search;
            price
                .speed_multipliers
                .extend(speed.map(|times| ("speed-0".to_owned(), times * 1_000_000)));
            price.long_context = long.map(|times| LongContext {
                threshold_tokens: 1_000,
                rates: with_input(price.clone(), dollars * times).rates,
            });
            price
        })
}

fn costs(store: &Store) -> Contents {
    let mut costs = contents(store);
    costs.retain(|(table, _)| *table == "model_call");
    costs
}

fn mixed(files: &[File], picks: &[(Index, usize)], merges: bool) -> Vec<Batch> {
    let mut waiting: Vec<VecDeque<Batch>> = Vec::new();
    let mut sizes = picks.iter().map(|(_, size)| *size).cycle();
    for (item, file) in files.iter().enumerate() {
        let mut batches = VecDeque::new();
        for reading in &file.readings {
            let mut from = 0;
            loop {
                let to = match reading.known_end {
                    Some(end) if from == 0 => end,
                    _ => reading.records.len().min(from + sizes.next().unwrap()),
                };
                batches.push_back(read(item, reading, from, to, merges));
                from = to;
                if from == reading.records.len() {
                    break;
                }
            }
        }
        waiting.push(batches);
    }
    let mut mixed = Vec::new();
    let mut picks = picks.iter().map(|(pick, _)| pick).cycle();
    while !waiting.is_empty() {
        let file = picks.next().unwrap().index(waiting.len());
        mixed.extend(waiting[file].pop_front());
        waiting.retain(|batches| !batches.is_empty());
    }
    mixed
}

fn whole(files: &[File]) -> Vec<Batch> {
    let mut batches = Vec::new();
    for (item, file) in files.iter().enumerate() {
        for reading in &file.readings {
            let known_end = reading.known_end.unwrap_or(0);
            if known_end > 0 {
                batches.push(read(item, reading, 0, known_end, true));
            }
            batches.push(read(item, reading, known_end, reading.records.len(), true));
        }
    }
    batches
}

/// Guesses are left out, because they depend on what was read first.
fn certain_contents(store: &Store) -> Contents {
    let is_guess = |value: &Value| matches!(value, Value::Text(text) if text.starts_with("/guess"));
    let mut contents = contents(store);
    contents.retain(|(table, values)| *table != "project" || !values.iter().any(is_guess));
    for value in contents.iter_mut().flat_map(|(_, values)| values) {
        if is_guess(value) {
            *value = Value::Null;
        }
    }
    contents
}

/// The first guess, if any, for each session whose project and each location whose worktree is never known.
fn unknown_places(batches: &[Batch]) -> BTreeMap<String, Option<String>> {
    let mut known = BTreeMap::new();
    let mut guesses = BTreeMap::new();
    let mut add = |place: String, certain: bool, guess: Option<&String>| {
        *known.entry(place.clone()).or_insert(false) |= certain;
        if let Some(guess) = guess {
            guesses.entry(place).or_insert_with(|| guess.clone());
        }
    };
    for batch in batches {
        for session in &batch.sessions {
            let guess = session.guessed_project.as_ref().map(|project| &project.root_path);
            add(session.id.clone(), session.project.is_some(), guess);
        }
        let of_messages = batch.messages.iter().map(|message| &message.location);
        let of_requests = batch.client_requests.iter().map(|request| &request.location);
        for location in of_messages.chain(of_requests).flatten() {
            let place = format!(
                "{} {}",
                location.directory,
                location.branch.as_deref().unwrap_or_default()
            );
            add(place, location.worktree.is_some(), location.guessed_worktree.as_ref());
        }
    }
    known
        .into_iter()
        .filter(|(_, is_known)| !is_known)
        .map(|(place, _)| (place.clone(), guesses.remove(&place)))
        .collect()
}

type Numbered = BTreeMap<String, (i64, Vec<Value>)>;

fn by_row(store: &Store) -> Numbered {
    let mut rows = BTreeMap::new();
    for table in [
        "source_item",
        "project",
        "model",
        "tool",
        "descriptor",
        "location",
        "session",
        "thread",
        "turn",
        "turn_span",
        "message",
        "model_call",
        "tool_call",
        "compaction",
        "recorded_total",
    ] {
        let bookkeeping: &[&str] = match table {
            "source_item" => &["checkpoint", "reading"],
            _ => &[
                "parser_version",
                "reading",
                "subagent_type_parser_version",
                "model_parser_version",
                "effort_parser_version",
                "depth_parser_version",
                "parent_parser_version",
                "spawning_parser_version",
                "last_source_position",
                "start_parser_version",
                "result_parser_version",
            ],
        };
        let mut statement = store
            .connection
            .prepare_cached(&format!("SELECT * FROM {table}"))
            .unwrap();
        let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
        let found = statement
            .query_map([], |row| {
                let number: i64 = row.get("change_number")?;
                let mut key = table.to_owned();
                let mut facts = Vec::new();
                for (index, column) in columns.iter().enumerate() {
                    let value: Value = row.get(index)?;
                    if index < 4 && column != "change_number" && is_key(table, column) {
                        key.push_str(&format!(" {value:?}"));
                    } else if column != "change_number" && !bookkeeping.contains(&column.as_str()) {
                        facts.push(value);
                    }
                }
                Ok((key, (number, facts)))
            })
            .unwrap();
        for row in found {
            let (key, row) = row.unwrap();
            assert!(rows.insert(key, row).is_none());
        }
    }
    rows
}

fn is_key(table: &str, column: &str) -> bool {
    match table {
        "turn_span" => matches!(column, "turn_id" | "external_id"),
        "compaction" => matches!(column, "thread_id" | "external_id"),
        "model_call" => matches!(column, "message_id" | "position"),
        "recorded_total" => matches!(column, "session_id" | "source_item_id" | "source_position" | "model_id"),
        _ => column == "id",
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn the_result_does_not_depend_on_batches_or_their_order(
        files in any_files(),
        picks in vec((any::<Index>(), 1..5_usize), 1..40),
        merges: bool,
    ) {
        let mut expected = priced_store();
        for batch in whole(&files) {
            expected.apply(&batch).unwrap();
        }
        let mut store = priced_store();
        for batch in mixed(&files, &picks, merges) {
            store.apply(&batch).unwrap();
        }
        prop_assert_eq!(certain_contents(&store), certain_contents(&expected));
    }

    #[test]
    fn every_cost_is_what_the_prices_give_whenever_they_arrived(
        files in any_files(),
        picks in vec((any::<Index>(), 1..5_usize), 1..40),
        lists in vec((any::<Index>(), select(PriceOrigin::ALL), vec(any_price(), 0..5)), 1..8),
    ) {
        let batches = mixed(&files, &picks, true);
        let mut store = empty_store();
        let mut final_lists = HashMap::new();
        for step in 0..=batches.len() {
            for (_, origin, prices) in lists.iter().filter(|(at, ..)| at.index(batches.len() + 1) == step) {
                let before = by_row(&store);
                store.replace_prices(*origin, prices).unwrap();
                for (key, (number, facts)) in by_row(&store) {
                    if let Some((old_number, old_facts)) = before.get(&key) {
                        prop_assert_eq!(number != *old_number, facts != *old_facts, "{}", key);
                    }
                }
                let stored = dump(&store);
                store.replace_prices(*origin, prices).unwrap();
                prop_assert_eq!(dump(&store), stored);
                final_lists.insert(origin.name(), (*origin, prices));
            }
            if let Some(batch) = batches.get(step) {
                store.apply(batch).unwrap();
            }
        }

        let mut expected = empty_store();
        for (origin, prices) in final_lists.into_values() {
            expected.replace_prices(origin, prices).unwrap();
        }
        for batch in &batches {
            expected.apply(batch).unwrap();
        }
        prop_assert_eq!(costs(&store), costs(&expected));
    }

    #[test]
    fn the_first_guess_counts_until_something_is_known(
        files in any_files(),
        picks in vec((any::<Index>(), 1..5_usize), 1..40),
        merges: bool,
    ) {
        let batches = mixed(&files, &picks, merges);
        let mut store = priced_store();
        for batch in &batches {
            store.apply(batch).unwrap();
        }
        for (place, guess) in unknown_places(&batches) {
            let stored: Option<String> = store
                .connection
                .query_row(
                    "SELECT root_path FROM session LEFT JOIN project ON project.id = project_id WHERE external_id = ?1
                     UNION ALL SELECT worktree FROM location WHERE directory || ' ' || branch = ?1",
                    [&place],
                    |row| row.get(0),
                )
                .unwrap();
            prop_assert_eq!(stored, guess, "{}", place);
        }
    }

    #[test]
    fn how_a_thread_was_started_does_not_depend_on_what_was_read_first(
        (told, shuffled) in vec((1..3_u32, option::of(thread_id()), option::of(tool_call_id())), 1..6)
            .prop_flat_map(|told| (Just(told.clone()), Just(told).prop_shuffle())),
    ) {
        let start_when_told = |told: &[(u32, Option<ThreadId>, Option<String>)]| {
            let mut store = empty_store();
            for (index, (parser_version, parent, spawning_tool_call)) in told.iter().cloned().enumerate() {
                let mut batch = Batch { parser_version, ..batch(&format!("item-{index}")) };
                batch.threads.push(Thread { parent, spawning_tool_call, ..thread("session-1", "agent-9") });
                store.apply(&batch).unwrap();
            }
            start_of(&store, "agent-9")
        };
        let (parent, call) = start_when_told(&told);
        prop_assert_eq!(start_when_told(&shuffled), (parent.clone(), call.clone()));

        let name = |parent: &ThreadId| match parent {
            ThreadId::Main => String::new(),
            ThreadId::Subagent(id) => id.clone(),
        };
        let mut pairs = told.iter().filter_map(|(_, parent, call)| parent.as_ref().map(name).zip(call.clone())).peekable();
        if pairs.peek().is_some() {
            let stored = parent.zip(call);
            prop_assert!(pairs.any(|pair| Some(&pair) == stored.as_ref()), "{:?}", stored);
        } else {
            prop_assert_eq!(parent.is_some(), told.iter().any(|(_, parent, _)| parent.is_some()));
            prop_assert_eq!(call.is_some(), told.iter().any(|(.., call)| call.is_some()));
        }
    }

    #[test]
    fn reading_everything_again_changes_nothing(
        files in any_files(),
        picks in vec((any::<Index>(), 1..5_usize), 1..40),
        again in vec((any::<Index>(), 1..5_usize), 1..40),
        merges: bool,
    ) {
        let mut store = priced_store();
        for batch in mixed(&files, &picks, merges) {
            store.apply(&batch).unwrap();
        }
        let before = numbered_contents(&store);
        let last_readings: Vec<_> = files.iter().map(File::last_reading).collect();
        for batch in mixed(&last_readings, &again, merges) {
            store.apply(&batch).unwrap();
        }
        prop_assert_eq!(numbered_contents(&store), before);
    }

    #[test]
    fn a_reader_finds_everything_that_changed_above_the_last_number_it_saw(
        files in any_files(),
        picks in vec((any::<Index>(), 1..5_usize), 1..40),
    ) {
        let mut store = priced_store();
        let mut before = by_row(&store);
        for batch in mixed(&files, &picks, true) {
            let seen = change_number(&store);
            let ids: HashSet<_> = batch.messages.iter().map(|message| &message.id).collect();
            let is_read_once = ids.len() == batch.messages.len() && files.iter().all(|file| file.readings.len() == 1);
            store.apply(&batch).unwrap();
            let after = by_row(&store);
            let latest = change_number(&store);
            for (key, (number, facts)) in &after {
                match before.get(key) {
                    Some((old_number, old_facts)) if old_facts == facts => {
                        if is_read_once {
                            prop_assert_eq!(number, old_number, "{} did not change", key);
                        }
                    }
                    _ => prop_assert!(*number > seen, "{} changed", key),
                }
                prop_assert!(*number <= latest);
            }
            before = after;
        }
    }
}
