use std::{error::Error, time::Instant};

use lustrum_app::navigation::Page;

use crate::{
    app::{App, not_measured},
    measured::{Change, Kind},
    watched::What,
};

struct Rotation {
    /// Three, so that each of them comes up on both pages in turn.
    dates: [&'static str; 3],
    measured: &'static [&'static str],
    /// Of each kind of change, for each of the dates.
    samples: usize,
}

const ROTATIONS: [Rotation; 2] = [
    Rotation {
        dates: ["Last 7 days", "Last 30 days", "Today"],
        measured: &["Last 7 days", "Last 30 days"],
        samples: 20,
    },
    Rotation {
        dates: ["All time", "Last 7 days", "Today"],
        measured: &["All time"],
        samples: 5,
    },
];

pub async fn measure(app: &mut App<'_>) -> Result<Vec<Change>, Box<dyn Error>> {
    while !matches!(app.next().await?.what, What::Answered(_)) {}
    let mut changes = Vec::new();
    for Rotation {
        dates,
        measured,
        samples,
    } in ROTATIONS
    {
        // Everything is asked once before, so that no time includes reading the copy from the disk.
        rotate(app, dates, 1).await?;
        let rotated = rotate(app, dates, samples).await?;
        changes.extend(
            rotated
                .into_iter()
                .filter(|change| measured.contains(&change.dates.as_str())),
        );
    }
    Ok(changes)
}

/// Chooses other dates on the page that is open, and then opens the other page, which has only seen older dates.
async fn rotate(app: &mut App<'_>, dates: [&str; 3], samples: usize) -> Result<Vec<Change>, Box<dyn Error>> {
    let mut changes = Vec::new();
    for dates in dates.repeat(2 * samples) {
        let page = app.data.navigation.read_with(app.cx, |navigation, _| navigation.page());
        let (other, choosing, opening) = match page {
            Page::Overview => (Page::Sessions, Kind::DatesOnOverview, Kind::OpeningSessions),
            Page::Sessions => (Page::Overview, Kind::DatesOnSessions, Kind::OpeningOverview),
            Page::Live | Page::Tools | Page::Efficiency => return Err(not_measured(page)),
        };
        let clicked_at = app.choose_dates(dates).await?;
        changes.push(follow(app, clicked_at, page, choosing, dates).await?);
        let clicked_at = app.open_page(&other.name()).await?;
        changes.push(follow(app, clicked_at, other, opening, dates).await?);
    }
    Ok(changes)
}

async fn follow(
    app: &mut App<'_>,
    clicked_at: Instant,
    page: Page,
    kind: Kind,
    dates: &str,
) -> Result<Change, Box<dyn Error>> {
    let filter = app.data.filter.read_with(app.cx, |filter, _| filter.filter().cloned());
    let range = filter.ok_or("the app has no filter")?.dates;
    let (answered_at, answered) = loop {
        let event = app.next().await?;
        match event.what {
            What::Answered(answered) if (answered.page, answered.dates) == (page, range) => {
                break (event.at, answered);
            }
            _ => {}
        }
    };
    let drawn_at = app.show(answered).await?;
    app.pause().await;
    Ok(Change {
        kind,
        dates: dates.to_owned(),
        answered: answered_at.duration_since(clicked_at),
        drawn: drawn_at.duration_since(clicked_at),
    })
}
