use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};

use lustrum_model::{Price, StartedBy, Timestamp};
use lustrum_store::{ReadError, Snapshot, rows};

const TOKENS_PER_RATE: i128 = 1_000_000;
/// Why the model stopped if it had nothing more to do.
const FINISHED: &str = "end_turn";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    Input,
    Output,
    CacheRead,
    CacheWrite,
    WebSearches,
    Cost,
}

impl Measure {
    pub const ALL: [Self; 6] = [
        Self::Input,
        Self::Output,
        Self::CacheRead,
        Self::CacheWrite,
        Self::WebSearches,
        Self::Cost,
    ];
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Computed {
    pub input: i128,
    pub output: i128,
    pub cache_read: i128,
    pub cache_write_5m: i128,
    pub cache_write_1h: i128,
    pub web_searches: i128,
    /// In nano-dollars, without the calls that have no price.
    pub cost: i128,
    pub unpriced_calls: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Recorded {
    /// `None` if only a cost was recorded.
    pub usage: Option<RecordedUsage>,
    /// In nano-dollars.
    pub cost: Option<i128>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecordedUsage {
    pub input: i128,
    pub output: i128,
    pub cache_read: i128,
    pub cache_write: i128,
    /// Already counted in `cache_write`, and `None` if lifetimes weren't recorded.
    pub cache_write_1h: Option<i128>,
    pub web_searches: i128,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
    Model(String),
    UnnamedModel,
    /// Everything in a session whose recorded total names no model.
    WholeSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparedSession {
    /// Whether it was run through the SDK, and no turn of its main thread was started by a person.
    pub is_sdk: bool,
    /// What the context held each time that the main thread finished, all added up.
    pub finished_context: i128,
    pub models: Vec<Compared>,
}

/// One model of one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compared {
    pub subject: Subject,
    /// Whether it wrote a message on the main thread.
    pub is_on_main_thread: bool,
    pub computed: Computed,
    pub recorded: Recorded,
    /// What the recorded usage costs at Lustrum's prices, or `None` if a price that it needs is missing.
    pub recorded_usage_cost: Option<i128>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comparison {
    pub sessions: usize,
    pub without_total: usize,
    pub outdated: usize,
    pub compared: Vec<ComparedSession>,
}

impl Comparison {
    pub fn with_total(&self) -> usize {
        self.sessions - self.without_total
    }

    /// Every model of every session.
    pub fn models(&self) -> impl Iterator<Item = &Compared> {
        self.compared.iter().flat_map(|session| &session.models)
    }
}

/// Orders the records of a session. The last part only picks one copy of a record that is stored under two sources.
type RecordKey = (Option<Timestamp>, i64, Reverse<i64>);

struct Total {
    key: RecordKey,
    by_model: BTreeMap<Subject, Recorded>,
}

#[derive(Default)]
struct Session {
    last_message_ended_at: Option<Timestamp>,
    has_turn_of_sdk: bool,
    has_turn_of_person: bool,
    finished_context: i128,
    on_main_thread: BTreeSet<Subject>,
    computed: BTreeMap<Subject, Computed>,
    total: Option<Total>,
}

impl Computed {
    fn of(&self, measure: Measure) -> i128 {
        match measure {
            Measure::Input => self.input,
            Measure::Output => self.output,
            Measure::CacheRead => self.cache_read,
            Measure::CacheWrite => self.cache_write_5m + self.cache_write_1h,
            Measure::WebSearches => self.web_searches,
            Measure::Cost => self.cost,
        }
    }

    fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write_5m += other.cache_write_5m;
        self.cache_write_1h += other.cache_write_1h;
        self.web_searches += other.web_searches;
        self.cost += other.cost;
        self.unpriced_calls += other.unpriced_calls;
    }
}

impl From<&rows::ModelCall> for Computed {
    fn from(call: &rows::ModelCall) -> Self {
        Self {
            input: call.input_tokens.into(),
            output: call.output_tokens.into(),
            cache_read: call.cache_read_tokens.into(),
            cache_write_5m: call.cache_write_5m_tokens.into(),
            cache_write_1h: call.cache_write_1h_tokens.into(),
            web_searches: call.web_searches.into(),
            cost: call.cost_nanodollars.unwrap_or(0).into(),
            unpriced_calls: usize::from(call.cost_nanodollars.is_none()),
        }
    }
}

impl Recorded {
    fn nothing() -> Self {
        Self {
            usage: Some(RecordedUsage::default()),
            cost: Some(0),
        }
    }

    fn of(&self, measure: Measure) -> Option<i128> {
        match measure {
            Measure::Input => Some(self.usage?.input),
            Measure::Output => Some(self.usage?.output),
            Measure::CacheRead => Some(self.usage?.cache_read),
            Measure::CacheWrite => Some(self.usage?.cache_write),
            Measure::WebSearches => Some(self.usage?.web_searches),
            Measure::Cost => self.cost,
        }
    }
}

impl From<&rows::RecordedTotal> for Recorded {
    fn from(total: &rows::RecordedTotal) -> Self {
        Self {
            usage: Some(RecordedUsage {
                input: total.input_tokens.into(),
                output: total.output_tokens.into(),
                cache_read: total.cache_read_tokens.into(),
                cache_write: total.cache_write_tokens.into(),
                cache_write_1h: total.cache_write_1h_tokens.map(i128::from),
                web_searches: total.web_searches.into(),
            }),
            cost: total.cost_nanodollars.map(i128::from),
        }
    }
}

impl Compared {
    /// The computed and the recorded number, if there is a recorded one.
    pub fn numbers(&self, measure: Measure) -> Option<(i128, i128)> {
        Some((self.computed.of(measure), self.recorded.of(measure)?))
    }

    /// What Claude Code says that the recorded usage costs, if it recorded both.
    pub fn cost_of_usage(&self) -> Option<i128> {
        self.recorded.usage.and(self.recorded.cost)
    }
}

impl Session {
    fn add_recorded(&mut self, model: Subject, row: &rows::RecordedTotal) {
        let key = (row.latest_message_at, row.source_position, Reverse(row.source_item_id));
        let total = self.total.get_or_insert_with(|| Total {
            key,
            by_model: BTreeMap::new(),
        });
        if key > total.key {
            total.key = key;
            total.by_model.clear();
        }
        if key == total.key {
            total.by_model.insert(model, row.into());
        }
    }
}

impl Total {
    fn cost_without_usage(&self) -> Option<Option<i128>> {
        let unnamed = self.by_model.get(&Subject::UnnamedModel)?;
        let is_all_there_is = self.by_model.len() == 1 && unnamed.usage == Some(RecordedUsage::default());
        is_all_there_is.then_some(unnamed.cost)
    }
}

pub fn compare(snapshot: &Snapshot<'_>, prices: &[Price]) -> Result<Comparison, ReadError> {
    let mut comparison = Comparison::default();
    for session in read_sessions(snapshot)?.into_values() {
        comparison.sessions += 1;
        let Some(total) = session.total else {
            comparison.without_total += 1;
            continue;
        };
        let (latest_message_at, ..) = total.key;
        if session.last_message_ended_at > latest_message_at {
            comparison.outdated += 1;
            continue;
        }
        let at = latest_message_at.unwrap_or(Timestamp::MAX);
        let models = side_by_side(session.computed, total).into_iter();
        let models = models.map(|(subject, (computed, recorded))| Compared {
            recorded_usage_cost: recorded
                .usage
                .and_then(|usage| cost_of_recorded(&usage, &computed, price_of(&subject, prices, at))),
            is_on_main_thread: session.on_main_thread.contains(&subject),
            subject,
            computed,
            recorded,
        });
        comparison.compared.push(ComparedSession {
            is_sdk: session.has_turn_of_sdk && !session.has_turn_of_person,
            finished_context: session.finished_context,
            models: models.collect(),
        });
    }
    Ok(comparison)
}

fn read_sessions(snapshot: &Snapshot<'_>) -> Result<BTreeMap<i64, Session>, ReadError> {
    let mut models = BTreeMap::new();
    snapshot.all(|model: rows::Model| {
        models.insert(model.id, model.name.map_or(Subject::UnnamedModel, Subject::Model));
        Ok::<_, ReadError>(())
    })?;
    let model = |id: Option<i64>| {
        let known = id.and_then(|id| models.get(&id));
        known.cloned().unwrap_or(Subject::UnnamedModel)
    };

    let mut sessions: BTreeMap<i64, Session> = BTreeMap::new();
    snapshot.all(|session: rows::Session| {
        sessions.entry(session.id).or_default();
        Ok::<_, ReadError>(())
    })?;
    let mut main_threads = HashSet::new();
    snapshot.all(|thread: rows::Thread| {
        if thread.is_main {
            main_threads.insert(thread.id);
        }
        Ok::<_, ReadError>(())
    })?;
    snapshot.all(|turn: rows::Turn| {
        if main_threads.contains(&turn.thread_id) {
            let session = sessions.entry(turn.session_id).or_default();
            session.has_turn_of_sdk |= turn.started_by.as_deref() == Some(StartedBy::Sdk.name());
            session.has_turn_of_person |= turn.started_by.as_deref() == Some(StartedBy::Person.name());
        }
        Ok::<_, ReadError>(())
    })?;
    let mut finished = HashSet::new();
    snapshot.all(|message: rows::MessageStop| {
        if message.stop_reason.as_deref() == Some(FINISHED) {
            finished.insert(message.message_id);
        }
        Ok::<_, ReadError>(())
    })?;
    let mut on_main_threads = HashSet::new();
    snapshot.all(|message: rows::Message| {
        let session = sessions.entry(message.session_id).or_default();
        session.last_message_ended_at = session.last_message_ended_at.max(Some(message.ended_at));
        if main_threads.contains(&message.thread_id) {
            on_main_threads.insert(message.id);
        }
        Ok::<_, ReadError>(())
    })?;
    let mut last_calls: HashMap<i64, rows::ModelCall> = HashMap::new();
    snapshot.all(|call: rows::ModelCall| {
        if call.withdrawn {
            return Ok(());
        }
        let session = sessions.entry(call.session_id).or_default();
        let subject = model(call.model_id);
        session
            .computed
            .entry(subject.clone())
            .or_default()
            .add(&(&call).into());
        if on_main_threads.contains(&call.message_id) {
            session.on_main_thread.insert(subject);
            let is_last = last_calls
                .get(&call.message_id)
                .is_none_or(|last| last.position < call.position);
            if is_last && !call.is_advisor && finished.contains(&call.message_id) {
                last_calls.insert(call.message_id, call);
            }
        }
        Ok::<_, ReadError>(())
    })?;
    for call in last_calls.into_values() {
        let context = call.cache_read_tokens + call.cache_write_5m_tokens + call.cache_write_1h_tokens;
        sessions.entry(call.session_id).or_default().finished_context += i128::from(context);
    }
    snapshot.all(|total: rows::RecordedTotal| {
        let session = sessions.entry(total.session_id).or_default();
        session.add_recorded(model(Some(total.model_id)), &total);
        Ok::<_, ReadError>(())
    })?;
    Ok(sessions)
}

fn side_by_side(computed: BTreeMap<Subject, Computed>, total: Total) -> BTreeMap<Subject, (Computed, Recorded)> {
    if let Some(cost) = total.cost_without_usage() {
        let mut sum = Computed::default();
        computed.values().for_each(|computed| sum.add(computed));
        return [(Subject::WholeSession, (sum, Recorded { usage: None, cost }))].into();
    }
    let mut sides: BTreeMap<_, _> = computed
        .into_iter()
        .map(|(model, computed)| (model, (computed, Recorded::nothing())))
        .collect();
    for (model, recorded) in total.by_model {
        sides.entry(model).or_default().1 = recorded;
    }
    sides
}

/// The one in force then, or the first if that was before all of them.
fn price_of<'a>(subject: &Subject, prices: &'a [Price], at: Timestamp) -> Option<&'a Price> {
    let Subject::Model(name) = subject else {
        return None;
    };
    let of_model = || prices.iter().filter(|price| price.model == *name);
    of_model()
        .filter(|price| price.starts_at <= at)
        .max_by_key(|price| price.starts_at)
        .or_else(|| of_model().min_by_key(|price| price.starts_at))
}

/// Whether a call has a long context, and what day's price it has, is only known for each call. So the calls count at
/// their own cost, and what is recorded beyond them at the ordinary rates of `price`. If those are also the rates of
/// every call, that is the same as pricing the recorded tokens.
///
/// Cache writes of an unrecorded lifetime count as 5-minute ones. If no lifetime was recorded at all, as many count as
/// 1-hour ones as in the calls.
fn cost_of_recorded(recorded: &RecordedUsage, computed: &Computed, price: Option<&Price>) -> Option<i128> {
    if computed.unpriced_calls > 0 {
        return None;
    }
    let written_1h = recorded.cache_write_1h.unwrap_or(computed.cache_write_1h);
    let written_5m = recorded.cache_write - written_1h;
    let rates = price.map(|price| &price.rates);
    let charge = |beyond_calls: i128, rate: Option<u64>| match beyond_calls {
        0 => Some(0),
        _ => rate.map(|rate| beyond_calls * i128::from(rate)),
    };
    let tokens = [
        charge(recorded.input - computed.input, rates.map(|rates| rates.input)),
        charge(recorded.output - computed.output, rates.map(|rates| rates.output)),
        charge(
            recorded.cache_read - computed.cache_read,
            rates.and_then(|rates| rates.cache_read),
        ),
        charge(
            written_5m - computed.cache_write_5m,
            rates.and_then(|rates| rates.cache_write_5m),
        ),
        charge(
            written_1h - computed.cache_write_1h,
            rates.and_then(|rates| rates.cache_write_1h),
        ),
    ]
    .into_iter()
    .sum::<Option<i128>>()?;
    let web_searches = charge(
        recorded.web_searches - computed.web_searches,
        price.and_then(|price| price.web_search_nanodollars),
    )?;
    Some(computed.cost + tokens / TOKENS_PER_RATE + web_searches)
}
