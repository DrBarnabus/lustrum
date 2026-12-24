use lustrum_model::Timestamp;

use crate::{
    DAY_MS, Spec, proportions,
    sample::{self, Rng},
};

const SHAPES: u64 = 1;
const STARTS: u64 = 2;
const YEARS_MS: i64 = 1_096 * DAY_MS;

/// The number of tool calls of each message in a thread, turn by turn.
pub type Turns = Vec<Vec<u8>>;

pub struct Shape {
    pub main: Turns,
    /// A subagent has only the one turn.
    pub subagents: Vec<Vec<u8>>,
    /// Where the session sits among sessions by size.
    pub size: f64,
}

fn messages_with_tools(rng: &mut Rng, messages: usize) -> Vec<u8> {
    let mut tools: Vec<u8> = (1..messages).map(|_| tool_calls(rng)).collect();
    tools.push(0);
    tools
}

fn tool_calls(rng: &mut Rng) -> u8 {
    let mut count = rng.weighted(proportions::TOOL_CALLS_IN_A_MESSAGE).copied().unwrap_or(1);
    if count == 5 {
        while count < proportions::MOST_TOOL_CALLS_IN_A_MESSAGE && rng.chance(0.65) {
            count += 1;
        }
    }
    count
}

pub fn shape(seed: u64, index: u64) -> Shape {
    let rng = &mut Rng::new(seed, SHAPES, index);
    let size = rng.unit();
    let rank = if rng.chance(proportions::FOLLOWS_SIZE) {
        size
    } else {
        rng.unit()
    };
    let subagents = if rank < proportions::SESSIONS_WITHOUT_SUBAGENTS {
        0
    } else {
        sample::quantile(proportions::SUBAGENTS, rank)
    };
    let subagents = (0..subagents)
        .map(|_| {
            let messages = rng.draw(proportions::SUBAGENT_MESSAGES) as usize;
            messages_with_tools(rng, messages.max(1))
        })
        .collect();
    let main = main_turns(rng, size);
    Shape { main, subagents, size }
}

fn main_turns(rng: &mut Rng, size: f64) -> Turns {
    let messages = sample::quantile(proportions::MAIN_MESSAGES, size) as usize;
    let rank = if rng.chance(proportions::FOLLOWS_SIZE) {
        size
    } else {
        rng.unit()
    };
    let turns = (sample::quantile(proportions::TURNS, rank) as usize).clamp(1, messages.max(1));
    let weights: Vec<u64> = (0..turns).map(|_| rng.draw(proportions::TURN_MESSAGES)).collect();
    let total: u64 = weights.iter().sum();
    let spare = (messages.max(turns) - turns) as u64;
    let mut weighed = 0;
    let mut given = 0;
    weights
        .iter()
        .map(|&weight| {
            weighed += weight;
            let due = spare * weighed / total.max(1);
            let length = 1 + (due - given) as usize;
            given = due;
            messages_with_tools(rng, length)
        })
        .collect()
}

fn events_of(tools: &[u8]) -> u64 {
    tools.iter().map(|&count| 1 + u64::from(count)).sum()
}

impl Shape {
    pub fn events(&self) -> u64 {
        self.main
            .iter()
            .chain(&self.subagents)
            .map(|tools| events_of(tools))
            .sum()
    }

    fn truncate(&mut self, events: u64) {
        let mut left = events;
        for tools in self.main.iter_mut().chain(&mut self.subagents) {
            let mut kept = 0;
            for count in tools.iter_mut() {
                if left == 0 {
                    break;
                }
                let calls = u64::from(*count).min(left - 1);
                *count = calls as u8;
                left -= 1 + calls;
                kept += 1;
            }
            tools.truncate(kept);
        }
        self.main.retain(|tools| !tools.is_empty());
        self.subagents.retain(|tools| !tools.is_empty());
    }
}

/// Which sessions the dataset has. The first is the latest to start.
pub struct Plan {
    seed: u64,
    starts: Vec<Timestamp>,
    events_in_oldest: u64,
}

impl Plan {
    /// Every session starting within moments of the others, this long before the end, so that they all overlap.
    #[cfg(test)]
    pub fn crowded(spec: &Spec, before_end: i64) -> Self {
        let mut plan = Self::new(spec);
        for (behind, start) in (0..).zip(&mut plan.starts) {
            *start = spec.end - before_end - behind * 1_000;
        }
        plan
    }

    pub fn new(spec: &Spec) -> Self {
        let mut events = 0;
        let mut sessions = 0;
        let mut events_in_oldest = 0;
        while events < spec.events {
            events_in_oldest = shape(spec.seed, sessions).events().min(spec.events - events);
            events += events_in_oldest;
            sessions += 1;
        }
        let rng = &mut Rng::new(spec.seed, STARTS, 0);
        let mut starts: Vec<Timestamp> = (0..sessions).map(|_| start(rng, spec.end)).collect();
        starts.sort_unstable_by(|one, other| other.cmp(one));
        Self {
            seed: spec.seed,
            starts,
            events_in_oldest,
        }
    }

    pub fn sessions(&self) -> u64 {
        self.starts.len() as u64
    }

    pub fn session(&self, index: u64) -> Option<(Shape, Timestamp)> {
        let start = *self.starts.get(usize::try_from(index).ok()?)?;
        let mut shape = shape(self.seed, index);
        if index + 1 == self.sessions() {
            shape.truncate(self.events_in_oldest);
        }
        Some((shape, start))
    }
}

/// A moment in the three years up to the end, drawn again if it would fall after it.
pub fn start(rng: &mut Rng, end: Timestamp) -> Timestamp {
    loop {
        let start = moment(rng, end);
        if start <= end {
            return start;
        }
    }
}

fn moment(rng: &mut Rng, end: Timestamp) -> Timestamp {
    let heaviest = proportions::WEEKDAY_WEIGHTS.iter().copied().fold(0.0, f64::max);
    let last_day = end.div_euclid(DAY_MS);
    let days = (YEARS_MS / DAY_MS) as usize;
    let day = loop {
        let day = last_day - rng.below(days) as i64;
        let weekday = (day + 3).rem_euclid(7) as usize;
        let weight = proportions::WEEKDAY_WEIGHTS.get(weekday).copied().unwrap_or_default();
        if rng.chance(weight / heaviest) {
            break day;
        }
    };
    let hour = rng.weighted(proportions::HOUR_WEIGHTS).copied().unwrap_or(12);
    let within_hour = rng.below(3_600_000) as i64;
    day * DAY_MS + hour * 3_600_000 + within_hour
}
