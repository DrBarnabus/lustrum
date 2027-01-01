//! The window, and what a person does in it.

use std::{
    collections::VecDeque,
    error::Error,
    f64::consts::GOLDEN_RATIO,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use futures_lite::future;
use gpui_kit::{
    AnyWindowHandle, App as Context, AsyncApp, ElementId, InputEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Size, Window, px, test::TestQueryExt,
};
use lustrum_app::data::Data;

use crate::measured::SeenCall;
use crate::watched::{Answered, Event, Notes, What};

const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// Long enough for whatever follows an answer to be over.
const PAUSE: Duration = Duration::from_millis(50);
/// Of a screen with 60 Hz.
const TIME_BETWEEN_REFRESHES: Duration = Duration::from_micros(16_667);

pub struct App<'a> {
    pub window: AnyWindowHandle,
    pub data: Data,
    pub is_visible: bool,
    pub notes: Notes,
    pub events: Receiver<Event>,
    /// What happened while a frame was waited for.
    pub missed: VecDeque<Event>,
    pub clicks: u32,
    pub cx: &'a mut AsyncApp,
}

impl App<'_> {
    fn update<T>(&mut self, update: impl FnOnce(&mut Window, &mut Context) -> T) -> Result<T, Box<dyn Error>> {
        Ok(self.window.update(self.cx, |_, window, cx| update(window, cx))?)
    }

    /// The system draws no hidden window, and tells the app that nobody sees it.
    pub async fn prepare_hidden(&mut self, size: Size<Pixels>) -> Result<(), Box<dyn Error>> {
        self.data
            .shown
            .update(self.cx, |shown, cx| shown.set_window_visible(true, cx));
        // It opens with a size that the system has chosen, and the system confirms the right one later.
        self.update(|window, _| window.resize(size))?;
        let asked_at = Instant::now();
        while !self.update(|window, _| has_size(window, size))? {
            if asked_at.elapsed() > LONGEST_WAIT {
                return Err("the window can't have the size that the app opens it with".into());
            }
            future::yield_now().await;
        }
        self.draw()?;
        self.notes.add(What::Presented);
        Ok(())
    }

    /// Draws only what has changed.
    fn draw(&mut self) -> Result<(), Box<dyn Error>> {
        self.update(|window, cx| window.draw(cx).clear(cx))
    }

    pub async fn next(&mut self) -> Result<Event, Box<dyn Error>> {
        let event = self.next_within(LONGEST_WAIT).await;
        event.ok_or_else(|| "nothing happened for too long".into())
    }

    async fn next_within(&mut self, time: Duration) -> Option<Event> {
        if let Some(event) = self.missed.pop_front() {
            return Some(event);
        }
        let limit = self.cx.background_executor().timer(time);
        let event = future::or(async { self.events.recv().await.ok() }, async {
            limit.await;
            None
        });
        event.await
    }

    /// Everything that has happened since the last time, or nothing once another second of the clock has begun, when
    /// durations change by themselves.
    pub async fn news(&mut self) -> Vec<Event> {
        let into_second = self.data.now().rem_euclid(1000).unsigned_abs();
        let first = self
            .next_within(Duration::from_millis(1000 - into_second) + PAUSE)
            .await;
        let mut news: Vec<_> = first.into_iter().chain(self.missed.drain(..)).collect();
        while let Ok(event) = self.events.try_recv() {
            news.push(event);
        }
        news
    }

    /// Returns when a frame with everything up to now was there.
    pub async fn present(&mut self) -> Result<Instant, Box<dyn Error>> {
        if self.is_visible {
            let notes = self.notes.clone();
            // As the app does it for its first frame.
            self.update(|window, _| {
                window.on_next_frame(move |_, cx| cx.spawn(async move |_| notes.add(What::Presented)).detach());
            })?;
            let mut missed = VecDeque::new();
            loop {
                let event = self.next().await?;
                if event.what == What::Presented {
                    self.missed = missed;
                    return Ok(event.at);
                }
                missed.push_back(event);
            }
        }
        self.draw()?;
        Ok(Instant::now())
    }

    /// Returns when the frame with these answers was there.
    pub async fn show(&mut self, answers: &[Answered]) -> Result<Instant, Box<dyn Error>> {
        let at = self.present().await?;
        self.check(answers)?;
        Ok(at)
    }

    /// Fails if the last frame doesn't have what these answers say.
    pub fn check(&mut self, answers: &[Answered]) -> Result<(), Box<dyn Error>> {
        for Answered { says, .. } in answers {
            // More can be said beside it.
            let is_said = |name: &str| {
                let rests = name
                    .split(". ")
                    .filter_map(|sentence| sentence.strip_prefix(says.as_str()));
                rests.into_iter().any(|rest| rest.is_empty() || rest.starts_with(", "))
            };
            if self.find(is_said)?.is_none() {
                return Err("the frame doesn't have the numbers of the answer".into());
            }
        }
        Ok(())
    }

    /// Those of the activity that are in the last frame.
    pub fn rows_of_calls(&mut self) -> Result<Vec<Row>, Box<dyn Error>> {
        self.update(|window, _| {
            let elements = window.elements();
            let rows = elements.iter().filter_map(|element| match element.path().last()? {
                ElementId::Name(id) if id.contains("ToolCall") => Some(Row {
                    id: id.to_string(),
                    name: element.label()?.to_owned(),
                }),
                _ => None,
            });
            rows.collect()
        })
    }

    /// The middle of the first thing whose name is wanted.
    fn find(&mut self, is_wanted: impl Fn(&str) -> bool) -> Result<Option<Point<Pixels>>, Box<dyn Error>> {
        self.update(|window, _| {
            let elements = window.elements();
            let found = elements.iter().find(|element| element.label().is_some_and(&is_wanted));
            found.map(|element| element.bounds().center())
        })
    }

    /// Returns when the button was let go, which is what counts as the click.
    async fn click(&mut self, is_wanted: impl Fn(&str) -> bool) -> Result<Instant, Box<dyn Error>> {
        self.draw()?;
        let position = self.find(is_wanted)?.ok_or("what is to be clicked isn't there")?;
        let button = MouseButton::Left;
        let moved = MouseMoveEvent {
            position,
            ..MouseMoveEvent::default()
        };
        let pressed = MouseDownEvent {
            button,
            position,
            click_count: 1,
            ..MouseDownEvent::default()
        };
        let released = MouseUpEvent {
            button,
            position,
            click_count: 1,
            ..MouseUpEvent::default()
        };
        self.dispatch(moved)?;
        self.dispatch(pressed)?;
        self.pause().await;
        if self.is_visible {
            self.wait_into_refresh().await;
        }
        let at = Instant::now();
        self.dispatch(released)?;
        Ok(at)
    }

    fn dispatch(&mut self, event: impl InputEvent) -> Result<(), Box<dyn Error>> {
        self.update(|window, cx| window.dispatch_event(event.to_platform_input(), cx))?;
        self.draw()
    }

    /// Each click follows a frame, so without this all of them would come at the same point between two refreshes.
    async fn wait_into_refresh(&mut self) {
        self.clicks += 1;
        let part = (f64::from(self.clicks) * GOLDEN_RATIO).fract();
        let timer = self
            .cx
            .background_executor()
            .timer(TIME_BETWEEN_REFRESHES.mul_f64(part));
        timer.await;
    }

    /// Fails if the window shows without the focus, because it gets fewer frames then.
    pub fn check_focus(&mut self) -> Result<(), Box<dyn Error>> {
        if self.is_visible && !self.update(|window, _| window.is_window_active())? {
            return Err("the window doesn't have the focus, so it gets fewer frames".into());
        }
        Ok(())
    }

    pub async fn pause(&mut self) {
        self.cx.background_executor().timer(PAUSE).await;
    }

    pub async fn choose_dates(&mut self, dates: &str) -> Result<Instant, Box<dyn Error>> {
        self.click(|name| name.starts_with("Dates: ")).await?;
        self.pause().await;
        self.click(|name| name == dates).await
    }

    pub async fn open_page(&mut self, name: &str) -> Result<Instant, Box<dyn Error>> {
        self.click(|other| other == name).await
    }
}

pub struct Row {
    /// Has the call's own ID in quotes.
    id: String,
    name: String,
}

impl Row {
    /// Whether it says all that is known of the call. Before its last part, the time of day, a call that is over has how
    /// long it took.
    pub fn shows(&self, call: &SeenCall) -> bool {
        let says_how_long = || {
            let took = self.name.rsplit(", ").nth(1);
            took.is_some_and(|took| took.starts_with(|first: char| first.is_ascii_digit() || first == '<'))
        };
        self.id.contains(&format!("\"{}\"", call.id)) && (!call.is_over || says_how_long())
    }
}

/// Whole pixels of the screen can make a small difference.
fn has_size(window: &Window, size: Size<Pixels>) -> bool {
    let shown = window.viewport_size();
    (shown.width - size.width).abs() < px(1.) && (shown.height - size.height).abs() < px(1.)
}
