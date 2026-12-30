use std::{
    error::Error,
    time::{Duration, Instant},
};

use lustrum_app::navigation::Page;

use crate::{app::App, measured::Launch, watched::What};

/// When `main` began, and how long after the process was started.
#[derive(Clone, Copy)]
pub struct Beginning {
    pub main_at: Instant,
    pub until_main: Duration,
    /// When GPUI had started.
    pub begun_at: Instant,
}

impl Beginning {
    fn until(&self, at: Instant) -> Duration {
        self.until_main + at.duration_since(self.main_at)
    }
}

pub async fn measure(app: &mut App<'_>, beginning: Beginning, window_at: Instant) -> Result<Launch, Box<dyn Error>> {
    let mut events = Vec::new();
    let (answered_at, answered) = loop {
        let event = app.next().await?;
        match event.what {
            What::Answered(answered) if answered.page == Page::Overview => break (event.at, answered),
            _ => events.push(event),
        }
    };
    let drawn_at = app.show(&[answered]).await?;
    let first = |what: &What| events.iter().find(|event| event.what == *what).map(|event| event.at);
    let step = |what: &What| {
        let at = first(what).ok_or_else(|| format!("the launch had no step {what:?}"))?;
        Ok::<_, Box<dyn Error>>(beginning.until(at))
    };
    Ok(Launch {
        main: beginning.until_main,
        begun: beginning.until(beginning.begun_at),
        window: beginning.until(window_at),
        // An answer that came sooner than it is already in it.
        first_frame: beginning.until(first(&What::Presented).unwrap_or(drawn_at)),
        connected: step(&What::Connected)?,
        asked: step(&What::Asked)?,
        answered: beginning.until(answered_at),
        drawn: beginning.until(drawn_at),
    })
}
