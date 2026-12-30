//! The window, and what a person does in it.

use std::{
    error::Error,
    time::{Duration, Instant},
};

use async_channel::Receiver;
use futures_lite::future;
use gpui_kit::{
    AnyWindowHandle, App as Context, AsyncApp, InputEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Size, Window, px, test::TestQueryExt,
};
use lustrum_app::{data::Data, navigation::Page};
use lustrum_format::{counted, exact_count};

use crate::watched::{Answered, Event, Notes, What};

const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// Long enough for whatever follows an answer to be over.
const PAUSE: Duration = Duration::from_millis(50);

pub struct App<'a> {
    pub window: AnyWindowHandle,
    pub data: Data,
    pub is_visible: bool,
    pub notes: Notes,
    pub events: Receiver<Event>,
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
        let limit = self.cx.background_executor().timer(LONGEST_WAIT);
        let event = future::or(async { self.events.recv().await.ok() }, async {
            limit.await;
            None
        });
        event.await.ok_or_else(|| "nothing happened for too long".into())
    }

    /// Returns when the frame with this answer was there.
    pub async fn show(&mut self, answered: Answered) -> Result<Instant, Box<dyn Error>> {
        let at = if self.is_visible {
            let notes = self.notes.clone();
            // As the app does it for its first frame.
            self.update(|window, _| {
                window.on_next_frame(move |_, cx| cx.spawn(async move |_| notes.add(What::Presented)).detach());
            })?;
            loop {
                let event = self.next().await?;
                if event.what == What::Presented {
                    break event.at;
                }
            }
        } else {
            self.draw()?;
            Instant::now()
        };
        let sessions = match answered.page {
            Page::Overview => format!("Sessions: {}", exact_count(answered.sessions)),
            Page::Sessions => counted(answered.sessions, "session"),
            page @ (Page::Live | Page::Tools | Page::Efficiency) => return Err(not_measured(page)),
        };
        // What it is compared with can follow.
        if self.find(|name| name.split(". ").next() == Some(&sessions))?.is_none() {
            return Err("the frame doesn't have the numbers of the answer".into());
        }
        Ok(at)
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
        let at = Instant::now();
        self.dispatch(released)?;
        Ok(at)
    }

    fn dispatch(&mut self, event: impl InputEvent) -> Result<(), Box<dyn Error>> {
        self.update(|window, cx| window.dispatch_event(event.to_platform_input(), cx))?;
        self.draw()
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

/// Whole pixels of the screen can make a small difference.
fn has_size(window: &Window, size: Size<Pixels>) -> bool {
    let shown = window.viewport_size();
    (shown.width - size.width).abs() < px(1.) && (shown.height - size.height).abs() < px(1.)
}

pub fn not_measured(page: Page) -> Box<dyn Error> {
    format!("{} isn't measured", page.name()).into()
}
