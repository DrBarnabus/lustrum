//! Measures the app with the real service, from the start of the process or from a click to the frame with the new
//! numbers. `just bench-app` starts it, with a service of its own on the standard dataset.
//!
//! The system draws no window that is hidden, so this draws it. What is left out is what follows: showing the window,
//! handing the frame to the graphics card, and waiting until the screen is refreshed.

mod app;
mod changes;
mod following;
mod launch;
mod measured;
mod watched;

use std::{
    collections::VecDeque,
    error::Error,
    io, process,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use clap::{Parser, Subcommand};
use gpui_kit::{WindowOptions, assets::Assets};
use jiff::ZonedDateTime;
use lustrum_app::{
    data::{Data, EarlyConnection},
    init, window,
};
use lustrum_protocol::Home;

use app::App;
use following::Followed;
use launch::Beginning;
use watched::{Clock, Notes, What};

#[derive(Parser)]
struct Arguments {
    /// The present moment for the app, such as `2026-12-31T18:00:00+00:00[Europe/London]`.
    now: ZonedDateTime,
    #[command(subcommand)]
    mode: Mode,
}

#[derive(Subcommand)]
enum Mode {
    Launch {
        /// When the process was started, in microseconds since 1970.
        started_at: u64,
        #[arg(long)]
        visible: bool,
    },
    Changes {
        /// Each change only once, to see whether everything works.
        #[arg(long)]
        trial: bool,
        #[arg(long)]
        visible: bool,
    },
    /// Shows a page while sessions go on, until its input ends.
    Follow {
        /// Since when the clock goes on from the present moment, in microseconds since 1970.
        since: u64,
        page: Followed,
        /// How many days the page is about, unless it is all time.
        #[arg(long)]
        days: Option<u16>,
        #[arg(long)]
        visible: bool,
    },
}

fn main() {
    let (main_at, main_time) = (Instant::now(), SystemTime::now());
    let arguments = Arguments::parse();
    // A release build would otherwise find an installed copy.
    if !Home::read().is_ok_and(|home| home.lustrum.is_some()) {
        fail("LUSTRUM_HOME must be set to a folder for this".into());
    }
    let (sender, events) = async_channel::unbounded();
    let notes = Notes(sender);
    // In the order in which the app itself does it.
    let clock = Clock {
        start: arguments.now,
        goes_since: match arguments.mode {
            Mode::Follow { since, .. } => Some(UNIX_EPOCH + Duration::from_micros(since)),
            Mode::Launch { .. } | Mode::Changes { .. } => None,
        },
    };
    let surroundings = watched::surroundings(clock, notes.clone());
    let early = EarlyConnection::begin(&surroundings.connector);
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        let begun_at = Instant::now();
        let is_visible = matches!(
            arguments.mode,
            Mode::Launch { visible: true, .. }
                | Mode::Changes { visible: true, .. }
                | Mode::Follow { visible: true, .. }
        );
        let data = Data::with_early_connection(surroundings, early, cx);
        init(cx);
        let options = window::options(cx);
        let size = options.window_bounds.map(|bounds| bounds.get_bounds().size);
        let options = WindowOptions {
            show: is_visible,
            focus: is_visible,
            ..options
        };
        let first_frame = notes.clone();
        let opening = window::open(options, data.clone(), move || first_frame.add(What::Presented), cx);
        cx.spawn(async move |cx| {
            let measuring = async {
                let (window, _) = opening.await?;
                let window_at = Instant::now();
                let mut app = App {
                    window,
                    data,
                    is_visible,
                    notes,
                    events,
                    missed: VecDeque::new(),
                    clicks: 0,
                    cx,
                };
                if !is_visible {
                    let size = size.ok_or("the app opens its window without a size")?;
                    app.prepare_hidden(size).await?;
                }
                match arguments.mode {
                    Mode::Launch { started_at, .. } => {
                        let started_at = UNIX_EPOCH + Duration::from_micros(started_at);
                        let beginning = Beginning {
                            main_at,
                            until_main: main_time.duration_since(started_at)?,
                            begun_at,
                        };
                        let launch = launch::measure(&mut app, beginning, window_at).await?;
                        serde_json::to_writer(io::stdout(), &launch)?;
                    }
                    Mode::Changes { trial, .. } => {
                        let changes = changes::measure(&mut app, trial).await?;
                        serde_json::to_writer(io::stdout(), &changes)?;
                    }
                    Mode::Follow { page, days, .. } => following::follow(&mut app, page, days).await?,
                }
                Ok::<_, Box<dyn Error>>(())
            };
            match measuring.await {
                Ok(()) => process::exit(0),
                Err(error) => fail(error),
            }
        })
        .detach();
    });
}

fn fail(error: Box<dyn Error>) -> ! {
    eprintln!("could not measure: {error}");
    process::exit(1);
}
