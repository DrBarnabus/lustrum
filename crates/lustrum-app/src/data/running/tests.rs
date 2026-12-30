use std::time::Duration;

use gpui_kit::{AppContext, Entity, TestAppContext};
use lustrum_model::{FirstOf, LiveSession, LiveSessionUpdate, LiveUpdate, SessionKey};

use super::*;
use crate::{
    data::{
        Data, Surroundings,
        stand_in::{NOON, SetClock, StandIn, pass},
    },
    navigation::Page,
};

struct Line;

const NOBODY: [&str; 0] = [];

fn runs(id: &str) -> LiveUpdate {
    let summary = LiveSession {
        session: key(id),
        sources: Vec::new(),
        state: None,
        title: None,
        project: None,
        started_at: None,
        model: None,
        cost: None,
        context_tokens: None,
        active_subagents: 0,
        at_work: FirstOf::default(),
    };
    LiveUpdate {
        sessions: vec![LiveSessionUpdate {
            summary,
            events: Vec::new(),
            replaces_events: true,
        }],
        ended: Vec::new(),
    }
}

fn ends(id: &str) -> LiveUpdate {
    LiveUpdate {
        sessions: Vec::new(),
        ended: vec![key(id)],
    }
}

fn key(id: &str) -> SessionKey {
    SessionKey {
        agent_type: "claude-code".to_owned(),
        id: id.to_owned(),
    }
}

fn running(data: &Data, cx: &TestAppContext) -> Option<Vec<String>> {
    data.running.read_with(cx, |running, _| {
        let picture = running.picture()?;
        Some(picture.sessions.keys().map(|key| key.id.clone()).collect())
    })
}

fn is_dimmed(data: &Data, cx: &TestAppContext) -> bool {
    data.running.read_with(cx, |running, _| running.is_dimmed())
}

fn is_recent(data: &Data, cx: &TestAppContext) -> bool {
    data.running
        .read_with(cx, |running, _| running.recent_picture().is_some())
}

fn show_window(data: &Data, is_visible: bool, cx: &mut TestAppContext) {
    data.shown
        .update(cx, |shown, cx| shown.set_window_visible(is_visible, cx));
    cx.run_until_parked();
}

fn connect(service: &StandIn, cx: &TestAppContext) -> Data {
    let data = cx.update(|cx| service.data(cx));
    cx.run_until_parked();
    data
}

fn follow(data: &Data, cx: &mut TestAppContext) -> Entity<Line> {
    let line = cx.new(|_| Line);
    data.running.update(cx, |running, cx| {
        running.follow_for(&line, Place::Page(Page::Overview), cx);
    });
    cx.run_until_parked();
    line
}

#[gpui_kit::test]
fn sessions_are_only_followed_while_something_shows_them(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    assert_eq!(service.followers_of_live(), 0);

    let line = follow(&data, cx);
    assert_eq!(service.followers_of_live(), 1);

    let go_to = |page, cx: &mut TestAppContext| {
        data.navigation
            .update(cx, |navigation, cx| navigation.open_page(page, cx));
        cx.run_until_parked();
        service.followers_of_live()
    };
    assert_eq!(go_to(Page::Sessions, cx), 0);
    assert_eq!(go_to(Page::Overview, cx), 1);

    for (is_visible, followers) in [(false, 0), (true, 1)] {
        show_window(&data, is_visible, cx);
        assert_eq!(service.followers_of_live(), followers);
    }

    cx.update(|_| drop(line));
    cx.run_until_parked();
    assert_eq!(service.followers_of_live(), 0);
}

#[gpui_kit::test]
fn the_picture_is_put_together_and_begun_anew_with_every_subscription(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    let _line = follow(&data, cx);
    assert_eq!(running(&data, cx).unwrap(), NOBODY);

    for id in ["pear", "plum"] {
        service.tell_live(&runs(id));
    }
    service.tell_live(&ends("pear"));
    cx.run_until_parked();
    assert_eq!(running(&data, cx).unwrap(), ["plum"]);

    show_window(&data, false, cx);
    service.tell_live(&ends("plum"));
    service.tell_live(&runs("fig"));
    show_window(&data, true, cx);
    assert_eq!(running(&data, cx).unwrap(), ["fig"]);
}

#[gpui_kit::test]
fn a_picture_from_before_is_dimmed_if_no_other_comes(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    let _line = follow(&data, cx);
    service.tell_live(&runs("pear"));
    cx.run_until_parked();
    show_window(&data, false, cx);

    service.fall_silent();
    show_window(&data, true, cx);
    pass(Duration::from_millis(199), cx);
    assert!(!is_dimmed(&data, cx));
    pass(Duration::from_millis(1), cx);
    assert!(is_dimmed(&data, cx));
    assert!(!is_recent(&data, cx));
    assert_eq!(running(&data, cx).unwrap(), ["pear"]);

    show_window(&data, false, cx);
    assert!(!is_dimmed(&data, cx), "nobody waits for it now");
}

#[gpui_kit::test]
fn sessions_are_followed_again_if_only_that_ends(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    let _line = follow(&data, cx);
    service.tell_live(&runs("pear"));
    cx.run_until_parked();

    service.end_live();
    service.tell_live(&runs("fig"));
    pass(Duration::from_millis(100), cx);

    assert_eq!(service.attempts(), 1);
    assert_eq!(service.followers_of_live(), 1);
    assert_eq!(running(&data, cx).unwrap(), ["fig", "pear"]);
}

#[gpui_kit::test]
fn a_picture_is_dimmed_no_later_if_following_ends_once_more(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    let _line = follow(&data, cx);
    service.tell_live(&runs("pear"));
    cx.run_until_parked();

    service.fall_silent();
    service.end_live();
    pass(Duration::from_millis(100), cx);
    assert_eq!(service.followers_of_live(), 1);
    service.end_live();
    pass(Duration::from_millis(99), cx);
    assert!(!is_dimmed(&data, cx));
    pass(Duration::from_millis(1), cx);
    assert!(is_dimmed(&data, cx));
}

#[gpui_kit::test]
fn without_the_service_the_last_picture_stays_and_its_time_stands_still(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let clock = SetClock::at(NOON);
    let surroundings = Surroundings {
        instant: clock.instant(),
        ..service.surroundings()
    };
    let data = cx.update(|cx| Data::new(surroundings, cx));
    cx.run_until_parked();
    let _line = follow(&data, cx);
    service.tell_live(&runs("pear"));
    cx.run_until_parked();

    let now = |cx: &TestAppContext| data.running.read_with(cx, |running, _| running.now());
    let is_followed = |cx: &TestAppContext| data.running.read_with(cx, |running, _| running.is_followed());
    let noon = now(cx);
    clock.advance(Duration::from_secs(1));
    assert_eq!(now(cx), noon + 1000);
    assert!(is_followed(cx) && is_recent(&data, cx));

    service.go_away();
    cx.run_until_parked();
    assert!(!is_followed(cx) && !is_recent(&data, cx));
    clock.advance(Duration::from_mins(1));
    for is_visible in [false, true] {
        show_window(&data, is_visible, cx);
        assert_eq!(now(cx), noon + 1000, "nothing newer has come");
    }
    pass(Duration::from_millis(200), cx);
    assert_eq!(running(&data, cx).unwrap(), ["pear"]);
    assert!(is_dimmed(&data, cx));
    assert_eq!(now(cx), noon + 1000);

    service.come_back();
    service.tell_live(&ends("pear"));
    pass(Duration::from_secs(5), cx);
    assert_eq!(service.followers_of_live(), 1);
    assert_eq!(running(&data, cx).unwrap(), NOBODY);
    assert!(!is_dimmed(&data, cx));
    assert!(is_followed(cx) && is_recent(&data, cx));
    assert_eq!(now(cx), noon + 61_000);
}

#[gpui_kit::test]
fn a_connection_that_is_soon_back_dims_nothing(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    let _line = follow(&data, cx);
    service.tell_live(&runs("pear"));
    cx.run_until_parked();

    service.restart();
    pass(Duration::from_millis(100), cx);
    assert_eq!(service.followers_of_live(), 1);
    pass(Duration::from_millis(200), cx);
    assert!(!is_dimmed(&data, cx));
}
