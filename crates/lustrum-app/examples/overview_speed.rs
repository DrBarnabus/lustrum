//! Measures the Overview with made-up numbers and nine running sessions, in a window that never shows. It takes some
//! seconds.
//!
//! ```sh
//! cargo run --release -p lustrum-app --example overview_speed
//! ```
//!
//! A frame is everything the UI thread does for it. The made-up service answers at once, so how long a query takes isn't
//! in any number.

mod frames;
mod made_up_charts;
#[expect(dead_code, reason = "shared with the pictures, which use all of it")]
mod made_up_service;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use frames::{count, draw, fail, measure_app, measure_whole_page, pause, point_at, print, print_head, update};
use futures_lite::future::yield_now;
use gpui_kit::{
    AnyWindowHandle, AsyncApp, Bounds, Role, Window, point,
    test::{TestQueryExt, TestWindowExt},
};
use lustrum_app::{
    data::{Data, Surroundings},
    navigation::Page,
};
use lustrum_model::ProjectKey;

const FRAMES: usize = 600;
const ANSWERS: usize = 200;
const LONGEST_WAIT: Duration = Duration::from_secs(5);
const CHARTS: [&str; 3] = ["cost-over-time", "activity-by-hour", "sessions-at-once"];

fn main() {
    measure_app(surroundings(), Page::Overview, measure);
}

/// Those of the made-up service, whose clock stands still, with one that goes on from there.
fn surroundings() -> Surroundings {
    let surroundings = made_up_service::surroundings(&["nine".to_owned()], None);
    let start = (surroundings.instant)();
    let started_at = Instant::now();
    Surroundings {
        instant: Arc::new(move || start.checked_add(started_at.elapsed()).unwrap_or(start)),
        ..surroundings
    }
}

fn has_table(name: &str, window: &mut Window) -> bool {
    let tables = window.find_all_by_role(Role::Table);
    tables.iter().any(|table| table.label() == Some(name))
}

async fn measure(window: AnyWindowHandle, data: Data, cx: &mut AsyncApp) {
    update(window, cx, |window, cx| {
        draw(window, cx);
        if !has_table("By project", window) {
            fail(&"the page has no numbers");
        }
        print_head(window);
    });

    measure_whole_page(window, FRAMES, cx);

    for chart in CHARTS {
        let mut frames = Vec::new();
        for frame in 0..count(FRAMES) {
            let share = 0.05 + 0.9 * (frame % 97) as f32 / 97.;
            frames.push(update(window, cx, |window, cx| {
                let started_at = Instant::now();
                let Bounds { origin, size } = window.find(chart).bounds();
                point_at(origin + point(size.width * share, size.height * 0.6), window, cx);
                draw(window, cx);
                started_at.elapsed()
            }));
        }
        print(&format!("pointing at {chart}"), frames);
    }

    answers(window, &data, cx).await;
}

/// Goes back and forth between all projects and one, which has its branches.
async fn answers(window: AnyWindowHandle, data: &Data, cx: &mut AsyncApp) {
    let project = ProjectKey {
        root_path: r"C:\work\tidewater".to_owned(),
        host: None,
    };
    let (mut frames, mut all) = (Vec::new(), Vec::new());
    for change in 0..count(ANSWERS) {
        let (projects, table) = if change % 2 == 0 {
            (vec![Some(project.clone())], "By branch")
        } else {
            (Vec::new(), "By project")
        };
        let started_at = Instant::now();
        data.filter
            .update(cx, |filter, cx| filter.change(|chosen| chosen.projects = projects, cx));
        let frame = loop {
            let (frame, is_there) = update(window, cx, |window, cx| (draw(window, cx), has_table(table, window)));
            if is_there {
                break frame;
            }
            if started_at.elapsed() > LONGEST_WAIT {
                fail(&"no answer came");
            }
            yield_now().await;
        };
        all.push(started_at.elapsed());
        frames.push(frame);
        pause(Duration::from_millis(5), cx).await;
    }
    print("the frame with a new answer", frames);
    print("from a filter to its page", all);
}
