use std::time::Duration;

const LEAST: Duration = Duration::from_millis(100);
const MOST: Duration = Duration::from_secs(5);

/// The time before something is tried again, which grows with every attempt.
#[derive(Debug)]
pub struct Pause(Duration);

impl Default for Pause {
    fn default() -> Self {
        Self(LEAST)
    }
}

impl Pause {
    pub fn next(&mut self) -> Duration {
        let pause = self.0;
        self.0 = MOST.min(pause * 2);
        pause
    }
}
