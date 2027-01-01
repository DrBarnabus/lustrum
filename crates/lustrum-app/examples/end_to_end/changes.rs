use std::{error::Error, time::Instant};

use lustrum_app::navigation::Page;

use crate::{
    app::App,
    measured::{Change, Kind},
    watched::What,
};

struct Rotation {
    /// Three, so that each of them comes up on both pages of a pair in turn.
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

/// The app begins on the first of them.
const PAIRS: [[Page; 2]; 2] = [[Page::Overview, Page::Sessions], [Page::Tools, Page::Efficiency]];

pub async fn measure(app: &mut App<'_>, is_trial: bool) -> Result<Vec<Change>, Box<dyn Error>> {
    while !matches!(app.next().await?.what, What::Answered(_)) {}
    let mut changes = Vec::new();
    for pair in PAIRS {
        let [first, _] = pair;
        if app.data.navigation.read_with(app.cx, |navigation, _| navigation.page()) != first {
            let clicked_at = app.open_page(&first.name()).await?;
            follow(app, clicked_at, first, Kind::Opening, "").await?;
        }
        for Rotation {
            dates,
            measured,
            samples,
        } in ROTATIONS
        {
            // Everything is asked once before, so that no time includes reading the copy from the disk.
            rotate(app, pair, dates, 1).await?;
            let samples = if is_trial { 1 } else { samples };
            let rotated = rotate(app, pair, dates, samples).await?;
            changes.extend(
                rotated
                    .into_iter()
                    .filter(|change| measured.contains(&change.dates.as_str())),
            );
        }
    }
    Ok(changes)
}

/// Chooses other dates on the page that is open, and then opens the other page, which has only seen older dates.
async fn rotate(
    app: &mut App<'_>,
    pair: [Page; 2],
    dates: [&str; 3],
    samples: usize,
) -> Result<Vec<Change>, Box<dyn Error>> {
    let mut changes = Vec::new();
    let turns = pair.into_iter().zip(pair.into_iter().rev()).cycle();
    for (dates, (page, other)) in dates.repeat(2 * samples).into_iter().zip(turns) {
        let clicked_at = app.choose_dates(dates).await?;
        changes.push(follow(app, clicked_at, page, Kind::OtherDates, dates).await?);
        let clicked_at = app.open_page(&other.name()).await?;
        changes.push(follow(app, clicked_at, other, Kind::Opening, dates).await?);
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
    let mut answers = Vec::new();
    let answered_at = loop {
        let event = app.next().await?;
        if let What::Answered(answered) = event.what
            && (answered.page, answered.dates) == (page, range)
        {
            answers.push(answered);
            if answers.len() == questions_of(page) {
                break event.at;
            }
        }
    };
    let drawn_at = app.show(&answers).await?;
    app.check_focus()?;
    app.pause().await;
    Ok(Change {
        page: page.name().to_string(),
        kind,
        dates: dates.to_owned(),
        answered: answered_at.duration_since(clicked_at),
        drawn: drawn_at.duration_since(clicked_at),
    })
}

/// How many answers the page needs until all of it is there.
fn questions_of(page: Page) -> usize {
    match page {
        // Its table, and the chosen tool.
        Page::Tools => 2,
        Page::Overview | Page::Live | Page::Sessions | Page::Efficiency => 1,
    }
}
