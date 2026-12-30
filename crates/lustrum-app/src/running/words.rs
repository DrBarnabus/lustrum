//! How a running session is called wherever it is shown.

use lustrum_format::{duration, one_line};

use super::board::{Call, State};
use crate::wording::UNTITLED;

pub fn title(title: Option<&str>) -> String {
    title.map_or_else(|| UNTITLED.to_owned(), |title| one_line(title).into_owned())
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

pub fn call(call: &Call) -> String {
    let name = &call.name;
    match call.seconds {
        None => name.clone(),
        Some(seconds) => format!("{name}, {}", counting(seconds)),
    }
}

/// In whole seconds, unlike other durations, because it is seen counting.
pub fn counting(seconds: u64) -> String {
    match seconds {
        ..60 => format!("{seconds}s"),
        _ => duration(seconds.saturating_mul(1000)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_counts_in_whole_seconds() {
        let written = |seconds| {
            call(&Call {
                name: "cargo test".to_owned(),
                seconds,
            })
        };
        assert_eq!(written(None), "cargo test");
        assert_eq!(written(Some(3)), "cargo test, 3s");
        assert_eq!(written(Some(59)), "cargo test, 59s");
        assert_eq!(written(Some(60)), "cargo test, 1m 0s");
        assert_eq!(written(Some(3_725)), "cargo test, 1h 2m");
    }
}
