//! Any number or mark of the Overview, Tools, Efficiency and Live can be followed to what is behind it, by mouse and by
//! keyboard alone.
//!
//! The analytics are the real ones. What has to be behind each number is a condition on the made-up history, so that a
//! filter which lets too much or too little through is noticed.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod analytics;
mod app;
mod cases;
mod efficiency;
#[path = "../../../lustrum-format/src/problems/healthy.rs"]
mod healthy;
mod history;
mod live;
mod records;
mod service;
mod tools;
mod walk;

use gpui_kit::{ElementId, TestAppContext};
use lustrum_model::{ActivityHeatmap, BreakdownRow, ConcurrentSessions, CostSeries, Overview, Totals, Usage};

use app::{Hand, name};
use cases::Case;
use walk::Walk;

async fn follow(hand: Hand, cases: Vec<Case>, cx: &mut TestAppContext) {
    let mut walk = Walk::begin(hand, cx).await;
    for case in &cases {
        walk.follow(case);
    }
}

#[gpui_kit::test]
async fn headline_numbers_by_mouse(cx: &mut TestAppContext) {
    follow(Hand::Mouse, cases::headline_numbers(), cx).await;
}

#[gpui_kit::test]
async fn headline_numbers_by_keyboard(cx: &mut TestAppContext) {
    follow(Hand::Keyboard, cases::headline_numbers(), cx).await;
}

#[gpui_kit::test]
async fn costs_over_time_by_mouse(cx: &mut TestAppContext) {
    follow(Hand::Mouse, cases::costs(), cx).await;
}

#[gpui_kit::test]
async fn costs_over_time_by_keyboard(cx: &mut TestAppContext) {
    follow(Hand::Keyboard, cases::costs(), cx).await;
}

#[gpui_kit::test]
async fn activity_by_mouse(cx: &mut TestAppContext) {
    follow(Hand::Mouse, cases::activity(), cx).await;
}

#[gpui_kit::test]
async fn activity_by_keyboard(cx: &mut TestAppContext) {
    follow(Hand::Keyboard, cases::activity(), cx).await;
}

#[gpui_kit::test]
async fn breakdowns_by_mouse(cx: &mut TestAppContext) {
    follow(Hand::Mouse, cases::breakdowns(), cx).await;
}

#[gpui_kit::test]
async fn breakdowns_by_keyboard(cx: &mut TestAppContext) {
    follow(Hand::Keyboard, cases::breakdowns(), cx).await;
}

#[gpui_kit::test]
async fn what_is_not_known_by_mouse(cx: &mut TestAppContext) {
    follow(Hand::Mouse, cases::not_known(), cx).await;
}

#[gpui_kit::test]
async fn what_is_not_known_by_keyboard(cx: &mut TestAppContext) {
    follow(Hand::Keyboard, cases::not_known(), cx).await;
}

#[gpui_kit::test]
async fn edges_by_mouse(cx: &mut TestAppContext) {
    follow(Hand::Mouse, cases::edges(), cx).await;
}

#[gpui_kit::test]
async fn edges_by_keyboard(cx: &mut TestAppContext) {
    follow(Hand::Keyboard, cases::edges(), cx).await;
}

#[gpui_kit::test]
async fn running_sessions_by_mouse(cx: &mut TestAppContext) {
    follow(Hand::Mouse, cases::running(), cx).await;
}

#[gpui_kit::test]
async fn running_sessions_by_keyboard(cx: &mut TestAppContext) {
    follow(Hand::Keyboard, cases::running(), cx).await;
}

#[gpui_kit::test]
async fn tools_by_mouse(cx: &mut TestAppContext) {
    tools::follow(Hand::Mouse, cx).await;
}

#[gpui_kit::test]
async fn tools_by_keyboard(cx: &mut TestAppContext) {
    tools::follow(Hand::Keyboard, cx).await;
}

#[gpui_kit::test]
async fn efficiency_by_mouse(cx: &mut TestAppContext) {
    efficiency::follow(Hand::Mouse, cx).await;
}

#[gpui_kit::test]
async fn efficiency_by_keyboard(cx: &mut TestAppContext) {
    efficiency::follow(Hand::Keyboard, cx).await;
}

#[gpui_kit::test]
async fn live_by_mouse(cx: &mut TestAppContext) {
    live::follow(Hand::Mouse, cx).await;
}

#[gpui_kit::test]
async fn live_by_keyboard(cx: &mut TestAppContext) {
    live::follow(Hand::Keyboard, cx).await;
}

/// Notices a new headline number, a new table or chart, and a new field of the answer. It doesn't notice a new number in
/// something that has a case already, nor one that no screen reader is told of, such as the most active time in the
/// legend of the heatmap, which can't be clicked.
#[gpui_kit::test]
async fn no_number_is_without_a_case(cx: &mut TestAppContext) {
    let mut walk = Walk::begin(Hand::Mouse, cx).await;
    let all = [
        cases::headline_numbers(),
        cases::costs(),
        cases::activity(),
        cases::breakdowns(),
        cases::running(),
    ];
    let filter_bar = ElementId::from("filter-bar");
    let elements = walk.app.elements_in("page").into_iter();
    let numbers: Vec<_> = elements
        .filter(|element| name(element).contains(|letter: char| letter.is_ascii_digit()))
        .filter(|element| !element.path().contains(&filter_bar))
        .collect();
    assert!(!numbers.is_empty());
    let is_followed = |element: &_| all.iter().flatten().any(|case| case.from.stands_for(element));
    let forgotten: Vec<_> = numbers
        .iter()
        .filter(|element| !is_followed(element))
        .map(name)
        .collect();
    assert_eq!(forgotten, Vec::<String>::new());

    // Whoever adds a field decides here whether it is a number that needs a case.
    let Overview {
        period: _,
        totals:
            Totals {
                usage: Usage { cost: _, tokens: _ },
                sessions: _,
                active_ms: _,
            },
        // Only beside the headline numbers, which lead to the present period.
        previous: _,
        cost_over_time:
            CostSeries {
                bucket_size: _,
                buckets: _,
                stacks: _,
            },
        by_project,
        by_model: _,
        by_subagent: _,
        activity: ActivityHeatmap { active_ms: _ },
        concurrent_sessions: ConcurrentSessions {
            bucket_size: _,
            peaks: _,
        },
    } = walk.analytics.overview();
    for BreakdownRow {
        group: _,
        usage: _,
        sessions: _,
    } in by_project
    {}
}
