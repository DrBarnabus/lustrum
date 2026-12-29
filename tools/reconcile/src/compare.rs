use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use lustrum_model::{Measure, Price, StartedBy, Timestamp};
use lustrum_store::{
    ReadError, Snapshot,
    comparison::{Computed, Recorded, RecordedUsage, SessionComparison, Subject},
    rows,
};

const TOKENS_PER_RATE: i128 = 1_000_000;
/// Why the model stopped if it had nothing more to do.
const FINISHED: &str = "end_turn";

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
    pub partial: usize,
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

#[derive(Default)]
struct Session {
    has_turn_of_sdk: bool,
    has_turn_of_person: bool,
    finished_context: i128,
    on_main_thread: BTreeSet<Subject>,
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

pub fn compare(snapshot: &Snapshot<'_>, prices: &[Price]) -> Result<Comparison, ReadError> {
    let mut result = Comparison::default();
    for (id, session) in read_sessions(snapshot)? {
        result.sessions += 1;
        let (latest_message_at, models) = match snapshot.compare_with_total(id)? {
            SessionComparison::WithoutTotal => {
                result.without_total += 1;
                continue;
            }
            SessionComparison::Outdated => {
                result.outdated += 1;
                continue;
            }
            SessionComparison::Partial => {
                result.partial += 1;
                continue;
            }
            SessionComparison::Current {
                latest_message_at,
                models,
            } => (latest_message_at, models),
        };
        let at = latest_message_at.unwrap_or(Timestamp::MAX);
        let models = models.into_iter().map(|(subject, (computed, recorded))| Compared {
            recorded_usage_cost: recorded
                .usage
                .and_then(|usage| cost_of_recorded(&usage, &computed, price_of(&subject, prices, at))),
            is_on_main_thread: session.on_main_thread.contains(&subject),
            subject,
            computed,
            recorded,
        });
        result.compared.push(ComparedSession {
            is_sdk: session.has_turn_of_sdk && !session.has_turn_of_person,
            finished_context: session.finished_context,
            models: models.collect(),
        });
    }
    Ok(result)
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
        if on_main_threads.contains(&call.message_id) {
            let session = sessions.entry(call.session_id).or_default();
            session.on_main_thread.insert(model(call.model_id));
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
    Ok(sessions)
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
