//! What the line says, and what of it gives way when there is less room.

use lustrum_format::{counted, duration, exact_count, one_line};
use lustrum_model::SessionKey;

use super::board::{Call, Running, State};
use crate::wording::UNTITLED;

pub const MOST_NAMES: usize = 3;

pub fn title(session: &Running) -> String {
    session
        .title
        .as_deref()
        .map_or_else(|| UNTITLED.to_owned(), |title| one_line(title).into_owned())
}

pub fn state(state: State) -> &'static str {
    match state {
        State::Waiting => "Waits for you",
        State::Busy => "Busy",
        State::Background => "In the background",
        State::Idle => "Idle",
        State::NotKnown => "Not known",
    }
}

/// Goes on after a number, or after the name of the only session.
fn in_line(state: State) -> &'static str {
    match state {
        State::Waiting => "waiting",
        State::Busy => "busy",
        State::Background => "in the background",
        State::Idle => "idle",
        State::NotKnown => "not known",
    }
}

fn with_subagents(what: String, subagents: u64) -> String {
    match subagents {
        0 => what,
        subagents => format!("{what} with {}", counted(subagents, "subagent")),
    }
}

/// In whole seconds, unlike other durations, because it is seen counting.
pub fn call(call: &Call) -> String {
    let name = &call.name;
    match call.seconds {
        None => name.clone(),
        Some(seconds @ ..60) => format!("{name}, {seconds}s"),
        Some(seconds) => format!("{name}, {}", duration(seconds.saturating_mul(1000))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Nothing,
    /// A session on its own, of which the line has everything.
    One {
        session: SessionKey,
        title: String,
        state: State,
        /// Empty if it waits.
        doing: String,
        spoken: String,
    },
    Many(Many),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Many {
    pub count: String,
    pub waiting: Option<Waiting>,
    /// How many of the others there are of each state. Empty if there are none.
    pub others: String,
    pub others_in_short: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub words: String,
    pub sessions: Vec<(SessionKey, String)>,
}

impl Line {
    pub fn new(sessions: &[Running]) -> Self {
        match sessions {
            [] => Self::Nothing,
            [only] => Self::one(only),
            sessions => Self::Many(Many::new(sessions)),
        }
    }

    fn one(only: &Running) -> Self {
        let state = with_subagents(in_line(only.state).to_owned(), only.subagents);
        let state = if only.state == State::NotKnown {
            format!("state {state}")
        } else {
            state
        };
        let with_call = |name: Option<String>| match name {
            Some(name) => format!("{state}, {name}"),
            None => state.clone(),
        };
        let is_waiting = only.state == State::Waiting;
        Self::One {
            session: only.session.clone(),
            title: title(only),
            state: only.state,
            doing: if is_waiting {
                String::new()
            } else {
                with_call(only.call.as_ref().map(call))
            },
            spoken: if is_waiting {
                "Waits for you".to_owned()
            } else {
                with_call(only.call.as_ref().map(|call| call.name.clone()))
            },
        }
    }

    /// For a screen reader, without what changes every second.
    pub fn spoken(&self) -> String {
        match self {
            Self::Nothing => "Nothing is running".to_owned(),
            Self::One { title, spoken, .. } => format!("1 running: {title}, {spoken}"),
            Self::Many(many) => {
                let waiting = many.waiting.as_ref().map(|waiting| waiting.words.trim_end_matches(':'));
                let others = Some(many.others.as_str()).filter(|others| !others.is_empty());
                let parts = [Some(many.count.as_str()), waiting, others];
                parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
            }
        }
    }
}

impl Many {
    fn new(sessions: &[Running]) -> Self {
        let waiting = sessions.iter().filter(|session| session.state == State::Waiting);
        let waiting: Vec<_> = waiting
            .map(|session| (session.session.clone(), title(session)))
            .collect();
        let others = State::ALL.into_iter().filter(|state| *state != State::Waiting);
        let others = others.filter_map(|state| {
            let of_state = || sessions.iter().filter(|session| session.state == state);
            let count = of_state().count();
            let subagents = of_state().map(|session| session.subagents).fold(0, u64::saturating_add);
            (count > 0).then(|| with_subagents(format!("{} {}", exact_count(count as u64), in_line(state)), subagents))
        });
        let others = others.collect::<Vec<_>>().join(", ");
        Self {
            count: format!("{} running", exact_count(sessions.len() as u64)),
            others,
            others_in_short: match sessions.len() - waiting.len() {
                0 => String::new(),
                count => counted(count as u64, "other"),
            },
            waiting: (!waiting.is_empty()).then(|| Waiting {
                words: match waiting.len() {
                    1 => "1 waits for you:".to_owned(),
                    count => format!("{} wait for you:", exact_count(count as u64)),
                },
                sessions: waiting,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fitted {
    pub names: usize,
    pub are_others_in_short: bool,
}

/// How wide the parts of a line are that has sessions waiting.
#[derive(Debug, Clone)]
pub struct Widths {
    pub fixed: f32,
    /// With the gap before each, like all others.
    pub names: Vec<f32>,
    /// Of "and 3 more", by how many names come before it.
    pub more: Vec<f32>,
    pub others: f32,
    pub others_in_short: f32,
}

impl Many {
    pub fn more(&self, names: usize) -> Option<String> {
        let waiting = self.waiting.as_ref()?.sessions.len();
        let unnamed = waiting.checked_sub(names).filter(|unnamed| *unnamed > 0)?;
        Some(format!("and {} more", exact_count(unnamed as u64)))
    }
}

impl Widths {
    /// First the others become one number, then names go from the end. What is left of the last name is cut if it still
    /// doesn't fit.
    pub fn fit(&self, room: f32) -> Fitted {
        let most = self.names.len();
        let width = |names: usize, others: f32| {
            let named: f32 = self.names.iter().take(names).sum();
            self.fixed + named + self.more.get(names).copied().unwrap_or(0.) + others
        };
        if width(most, self.others) <= room {
            return Fitted {
                names: most,
                are_others_in_short: false,
            };
        }
        let fitting = (1..=most)
            .rev()
            .find(|names| width(*names, self.others_in_short) <= room);
        Fitted {
            names: fitting.unwrap_or(1).min(most),
            are_others_in_short: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(title: &str, state: State, subagents: u64) -> Running {
        Running {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: title.to_owned(),
            },
            state,
            title: Some(title.to_owned()),
            project: None,
            call: None,
            subagents,
            context_tokens: None,
            cost: None,
        }
    }

    fn running(name: &str, seconds: Option<u64>) -> Option<Call> {
        Some(Call {
            name: name.to_owned(),
            seconds,
        })
    }

    #[test]
    fn a_session_on_its_own_says_everything() {
        let doing = |session: Running| match Line::new(&[session]) {
            Line::One { doing, spoken, .. } => [doing, spoken],
            other => panic!("{other:?}"),
        };
        let busy = Running {
            call: running("cargo test", Some(72)),
            ..session("a", State::Busy, 2)
        };
        assert_eq!(
            doing(busy),
            [
                "busy with 2 subagents, cargo test, 1m 12s",
                "busy with 2 subagents, cargo test"
            ]
        );
        assert_eq!(doing(session("a", State::Busy, 1))[0], "busy with 1 subagent");
        assert_eq!(doing(session("a", State::Background, 0))[0], "in the background");
        assert_eq!(doing(session("a", State::NotKnown, 0))[0], "state not known");
        assert_eq!(doing(session("a", State::Waiting, 0)), ["", "Waits for you"]);
        assert_eq!(Line::new(&[]).spoken(), "Nothing is running");
    }

    #[test]
    fn those_that_wait_are_named_and_the_others_counted() {
        let sessions = [
            session("Fix pairing", State::Waiting, 0),
            session("a", State::Busy, 20),
            session("b", State::Busy, 1),
            session("c", State::Background, 0),
            session("d", State::Idle, 0),
            session("e", State::NotKnown, 0),
        ];
        let Line::Many(many) = Line::new(&sessions) else {
            panic!("there are many");
        };
        assert_eq!(many.count, "6 running");
        let waiting = many.waiting.as_ref().unwrap();
        assert_eq!(waiting.words, "1 waits for you:");
        assert_eq!(waiting.sessions[0].1, "Fix pairing");
        assert_eq!(
            many.others,
            "2 busy with 21 subagents, 1 in the background, 1 idle, 1 not known"
        );
        assert_eq!(many.others_in_short, "5 others");
        assert_eq!(
            Line::new(&sessions).spoken(),
            "6 running, 1 waits for you, 2 busy with 21 subagents, 1 in the background, 1 idle, 1 not known"
        );

        let Line::Many(waiting) = Line::new(&sessions[..2]) else {
            panic!("there are two");
        };
        assert_eq!(waiting.others_in_short, "1 other");
        let Line::Many(nobody) = Line::new(&sessions[1..]) else {
            panic!("there are five");
        };
        assert_eq!(nobody.waiting, None);
    }

    #[test]
    fn a_call_counts_in_whole_seconds() {
        let written = |seconds| call(&running("cargo test", seconds).unwrap());
        assert_eq!(written(None), "cargo test");
        assert_eq!(written(Some(3)), "cargo test, 3s");
        assert_eq!(written(Some(59)), "cargo test, 59s");
        assert_eq!(written(Some(60)), "cargo test, 1m 0s");
        assert_eq!(written(Some(3_725)), "cargo test, 1h 2m");
    }

    #[test]
    fn what_matters_least_gives_way_first() {
        let widths = Widths {
            fixed: 200.,
            names: vec![100., 100., 100.],
            more: vec![0., 60., 60., 0.],
            others: 150.,
            others_in_short: 50.,
        };
        let fit = |room| {
            let fitted = widths.fit(room);
            (fitted.names, fitted.are_others_in_short)
        };
        assert_eq!(fit(650.), (3, false));
        assert_eq!(fit(649.), (3, true));
        assert_eq!(fit(550.), (3, true));
        assert_eq!(fit(549.), (2, true));
        assert_eq!(fit(509.), (1, true));
        assert_eq!(fit(100.), (1, true));
    }
}
