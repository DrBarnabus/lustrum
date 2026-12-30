use std::{
    error::Error,
    io::{self, Write},
    process, thread,
    time::{SystemTime, UNIX_EPOCH},
};

use clap::ValueEnum;
use lustrum_app::{data::Dates, navigation::Page};

use crate::{
    app::App,
    measured::{Seen, SeenCall},
    watched::What,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Followed {
    Live,
    Overview,
}

/// Prints every frame that has something new of the running sessions. On Live, that is a row for a call, or the time that
/// the call took in its row.
pub async fn follow(app: &mut App<'_>, followed: Followed, days: Option<u16>) -> Result<(), Box<dyn Error>> {
    // Whoever started this can end without telling.
    thread::spawn(|| {
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        process::exit(0);
    });
    let page = match followed {
        Followed::Live => Page::Live,
        Followed::Overview => Page::Overview,
    };
    // What was chosen the last time would otherwise count more.
    while app.data.filter.read_with(app.cx, |filter, _| filter.filter().is_none()) {
        app.pause().await;
    }
    let dates = days.map_or(Dates::AllTime, Dates::LastDays);
    let range = app.data.filter.update(app.cx, |filter, cx| {
        filter.change(|chosen| chosen.dates = dates, cx);
        filter.filter().map(|filter| filter.dates)
    });
    app.data
        .navigation
        .update(app.cx, |navigation, cx| navigation.open_page(page, cx));

    // The activity is about one session, whose calls have rows.
    let mut listed: Option<String> = None;
    let mut waiting = Vec::new();
    loop {
        let news = app.news().await;
        let drawn_at = app.present().await?;
        let mut seen = Seen {
            at: (SystemTime::now() - drawn_at.elapsed()).duration_since(UNIX_EPOCH)?,
            ..Seen::default()
        };
        let mut answers = Vec::new();
        for event in news {
            match event.what {
                What::Told(calls) if followed == Followed::Live => waiting.extend(calls),
                What::Answered(answered)
                    if followed == Followed::Overview && (answered.page, Some(answered.dates)) == (page, range) =>
                {
                    answers = vec![answered];
                }
                _ => {}
            }
        }
        if let Some(answered) = answers.first() {
            app.check(&answers)?;
            seen.tokens = answered.tokens;
        }
        if let Some(listed) = &listed {
            waiting.retain(|call| call.session == *listed);
        }
        if !waiting.is_empty() {
            let rows = app.rows_of_calls()?;
            let is_there = |call: &SeenCall| rows.iter().any(|row| row.shows(call));
            (seen.calls, waiting) = waiting.into_iter().partition(is_there);
            if listed.is_none() {
                let session = seen.calls.first().map(|call| call.session.clone());
                listed = Some(session.ok_or("the page lists no calls")?);
                // Its older calls are further up.
                waiting.clear();
            }
        }
        if seen.tokens.is_some() || !seen.calls.is_empty() {
            let mut output = io::stdout().lock();
            serde_json::to_writer(&mut output, &seen)?;
            writeln!(output)?;
        }
    }
}
