use std::time::Duration;

use gpui_kit::{AppContext, Entity, TestAppContext};
use lustrum_model::{FirstOf, LiveSession, LiveSessionUpdate, LiveUpdate, SessionKey};

use super::*;
use crate::{
    data::{
        Data,
        stand_in::{StandIn, pass},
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
fn a_picture_from_before_is_forgotten_if_no_other_comes(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    let _line = follow(&data, cx);
    service.tell_live(&runs("pear"));
    cx.run_until_parked();
    show_window(&data, false, cx);

    service.fall_silent();
    show_window(&data, true, cx);
    pass(Duration::from_millis(199), cx);
    assert_eq!(running(&data, cx).unwrap(), ["pear"]);
    pass(Duration::from_millis(1), cx);
    assert_eq!(running(&data, cx), None);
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
fn nothing_is_known_to_run_without_the_service(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    let _line = follow(&data, cx);
    service.tell_live(&runs("pear"));
    cx.run_until_parked();

    service.go_away();
    cx.run_until_parked();
    assert_eq!(running(&data, cx), None);

    service.come_back();
    pass(Duration::from_millis(100), cx);
    assert_eq!(service.followers_of_live(), 1);
}
