use std::{path::PathBuf, time::Duration};

use gpui_kit::TestAppContext;
use lustrum_protocol::{ClientError, Hello, PROTOCOL_VERSION, ServiceError};

use super::{
    stand_in::{StandIn, as_of, pass},
    *,
};

fn connect(service: &StandIn, cx: &TestAppContext) -> Data {
    let data = cx.update(|cx| service.data(cx));
    cx.run_until_parked();
    data
}

fn state(data: &Data, cx: &TestAppContext) -> String {
    data.connection.read_with(cx, |connection, _| match connection.state() {
        ConnectionState::Connecting => "connecting".to_owned(),
        ConnectionState::Connected => "connected".to_owned(),
        ConnectionState::Missing(None) => "missing".to_owned(),
        ConnectionState::Missing(Some(trouble)) => format!("missing: {}", trouble.what),
        ConnectionState::OtherVersion(trouble) => format!("other version: {}", trouble.what),
    })
}

fn other_version(protocol_version: u32) -> ServiceError {
    ClientError::OtherVersion(Hello {
        protocol_version,
        program_version: "9.9.9".to_owned(),
    })
    .into()
}

const KEEPS_STOPPING: &str = "missing: Lustrum's service keeps stopping";
const NO_ANSWER: &str = "missing: Lustrum's service doesn't answer";

#[gpui_kit::test]
fn the_app_connects_by_itself_and_wakes_the_analytics(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);

    assert_eq!(state(&data, cx), "connected");
    assert_eq!(service.slots(), ["analytics"]);
}

#[gpui_kit::test]
fn a_slow_start_is_only_worth_saying_after_a_while(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.be_slow_to_connect();
    let data = connect(&service, cx);

    assert_eq!(state(&data, cx), "connecting");
    pass(Duration::from_millis(999), cx);
    assert_eq!(state(&data, cx), "connecting");
    pass(Duration::from_millis(1), cx);
    assert_eq!(state(&data, cx), "missing");

    service.let_connect();
    cx.run_until_parked();
    assert_eq!(state(&data, cx), "connected");
}

#[gpui_kit::test]
fn a_service_that_never_comes_is_tried_again_with_pauses_that_grow(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.go_away();
    let data = connect(&service, cx);
    assert_eq!(service.attempts(), 1);
    assert_eq!(state(&data, cx), NO_ANSWER);

    for (attempts, pause) in [
        (2, 100),
        (3, 200),
        (4, 400),
        (5, 800),
        (6, 1600),
        (7, 3200),
        (8, 5000),
        (9, 5000),
    ] {
        pass(Duration::from_millis(pause - 1), cx);
        assert_eq!(service.attempts(), attempts - 1);
        pass(Duration::from_millis(1), cx);
        assert_eq!(service.attempts(), attempts);
    }
    assert_eq!(state(&data, cx), NO_ANSWER);
}

#[gpui_kit::test]
fn a_service_that_restarts_is_found_again_without_a_word(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);

    service.restart();
    cx.run_until_parked();
    assert_eq!(state(&data, cx), "connecting");
    pass(Duration::from_millis(100), cx);

    assert_eq!(state(&data, cx), "connected");
}

#[gpui_kit::test]
fn pauses_start_afresh_once_the_service_has_worked_for_a_while(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let _data = connect(&service, cx);
    let lose_and_find = |pause: u64| {
        let attempts = service.attempts();
        service.restart();
        pass(Duration::from_millis(pause - 1), cx);
        assert_eq!(service.attempts(), attempts);
        pass(Duration::from_millis(1), cx);
        assert_eq!(service.attempts(), attempts + 1);
    };

    lose_and_find(100);
    lose_and_find(200);
    lose_and_find(400);
    pass(Duration::from_secs(5), cx);
    lose_and_find(100);
}

#[gpui_kit::test]
fn a_service_that_accepts_connections_but_does_not_answer_is_missed(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.fall_silent();
    let data = connect(&service, cx);
    pass(Duration::from_millis(4999), cx);
    assert_eq!(state(&data, cx), "missing");

    for _ in 0..20 {
        pass(Duration::from_secs(1), cx);
        assert_eq!(state(&data, cx), NO_ANSWER);
    }
    assert!(service.attempts() > 2);

    service.speak_again();
    pass(Duration::from_secs(10), cx);
    assert_eq!(state(&data, cx), "connected");
}

#[gpui_kit::test]
fn a_service_that_no_longer_gives_its_status_is_taken_for_lost(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    pass(Duration::from_mins(10), cx);

    service.fall_silent();
    service.tell(as_of(1));
    pass(Duration::from_millis(4999), cx);
    assert_eq!(state(&data, cx), "connected");

    pass(Duration::from_millis(1), cx);
    assert_eq!(state(&data, cx), NO_ANSWER);
    service.speak_again();
    pass(Duration::from_secs(10), cx);
    assert_eq!(state(&data, cx), "connected");
}

#[gpui_kit::test]
fn a_service_that_keeps_stopping_is_said_to_until_it_works(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    pass(Duration::from_mins(10), cx);
    service.restart();
    pass(Duration::from_millis(100), cx);
    for pause in [200, 400] {
        assert_eq!(state(&data, cx), "connected");
        service.restart();
        pass(Duration::from_millis(pause), cx);
    }
    assert_eq!(state(&data, cx), "connected");

    service.restart();
    cx.run_until_parked();
    assert_eq!(state(&data, cx), KEEPS_STOPPING);
    pass(Duration::from_millis(800), cx);
    assert_eq!(service.attempts(), 5);
    assert_eq!(state(&data, cx), KEEPS_STOPPING);

    pass(Duration::from_millis(4999), cx);
    assert_eq!(state(&data, cx), KEEPS_STOPPING);
    pass(Duration::from_millis(1), cx);
    assert_eq!(state(&data, cx), "connected");
}

#[gpui_kit::test]
fn another_version_is_not_tried_again_unless_a_person_asks(cx: &mut TestAppContext) {
    for (version, state_then) in [
        (PROTOCOL_VERSION + 1, "other version: Lustrum has been updated"),
        (
            PROTOCOL_VERSION - 1,
            "other version: Lustrum's service has another version",
        ),
    ] {
        let service = StandIn::default();
        service.refuse_to_connect(move || other_version(version));
        let data = connect(&service, cx);

        pass(Duration::from_mins(10), cx);
        assert_eq!(state(&data, cx), state_then);
        assert_eq!(service.attempts(), 1);

        data.connection.update(cx, Connection::try_again);
        cx.run_until_parked();
        assert_eq!(state(&data, cx), "connected");
    }
}

#[gpui_kit::test]
fn a_person_need_not_wait_for_the_next_attempt(cx: &mut TestAppContext) {
    let service = StandIn::default();
    service.go_away();
    let data = connect(&service, cx);
    pass(Duration::from_secs(10), cx);
    let attempts = service.attempts();
    service.come_back();

    data.connection.update(cx, Connection::try_again);
    cx.run_until_parked();

    assert_eq!(service.attempts(), attempts + 1);
    assert_eq!(state(&data, cx), "connected");
}

#[gpui_kit::test]
fn a_window_that_cannot_be_seen_does_not_start_the_service_again(cx: &mut TestAppContext) {
    let service = StandIn::default();
    let data = connect(&service, cx);
    show_window(&data, false, cx);
    service.restart();

    pass(Duration::from_mins(10), cx);
    assert_eq!(service.attempts(), 1);

    show_window(&data, true, cx);
    assert_eq!(service.attempts(), 2);
    assert_eq!(state(&data, cx), "connected");
}

fn show_window(data: &Data, is_visible: bool, cx: &TestAppContext) {
    data.shown
        .update(&mut cx.to_async(), |shown, cx| shown.set_window_visible(is_visible, cx));
    cx.run_until_parked();
}

#[test]
fn every_failure_to_connect_says_what_to_do() {
    let logs = PathBuf::from("logs");
    for (error, is_in_log, next_step) in [
        (
            ServiceError::Failed { logs },
            true,
            "It stopped as soon as it was started.",
        ),
        (
            ServiceError::Unreachable,
            true,
            "Another lustrumd is running, but can't be",
        ),
        (ClientError::TimedOut.into(), false, "The service doesn't respond."),
        (
            ServiceError::Missing(PathBuf::from("lustrumd")),
            false,
            "lustrumd isn't beside this program, at lustrumd. Install Lustrum again.",
        ),
    ] {
        let trouble = Trouble::with_connection(&error);

        assert_eq!(trouble.is_in_log, is_in_log);
        assert!(trouble.next_step.starts_with(next_step), "{trouble:?}");
        assert!(trouble.next_step.ends_with('.'), "{trouble:?}");
    }
}

/// The real client, over a real pipe or socket.
mod link {
    use std::thread;

    use futures_lite::{StreamExt, future::block_on};
    use lustrum_model::LiveUpdate;
    use lustrum_protocol::{
        Answer, Client, ClientMessage, Request, ServiceMessage,
        connection::Listener,
        frame::{self, Frame},
    };

    use super::*;

    #[test]
    fn a_client_answers_and_tells_until_the_service_goes() {
        let folder = tempfile::tempdir().unwrap();
        let listener = Listener::open(folder.path()).unwrap();
        let conversation = thread::spawn(move || {
            let stream = listener.accept().unwrap();
            Hello::exchange(&stream).unwrap();
            for _ in 0..4 {
                let ClientMessage { id, request, .. } = frame::read(&mut &stream).unwrap().unwrap();
                let (freshness, update) = (as_of(7), LiveUpdate::default());
                let message = match request {
                    Request::Projects => ServiceMessage::Answer {
                        id,
                        freshness,
                        answer: Answer::Projects(Vec::new()),
                    },
                    Request::SubscribeToChanges => ServiceMessage::Answer {
                        id,
                        freshness,
                        answer: Answer::Subscribed,
                    },
                    Request::SubscribeToLive => ServiceMessage::Live { id, update },
                    // Whoever lets go of the running sessions says so.
                    _ => ServiceMessage::Stopping { id },
                };
                Frame::new(&message).unwrap().write(&mut &stream).unwrap();
            }
        });
        let link: Arc<dyn Link> = Arc::new(Client::connect(folder.path()).unwrap());

        block_on(async {
            let mut changes = link.changes();
            let mut live = link.live();
            let answer = link.ask(Request::Projects, "names").await.unwrap();
            assert_eq!(
                (answer.value, answer.freshness),
                (Answer::Projects(Vec::new()), as_of(7))
            );
            assert_eq!(changes.next().await.unwrap().unwrap(), as_of(7));
            assert_eq!(live.next().await.unwrap().unwrap(), LiveUpdate::default());
            drop(live);

            assert!(changes.next().await.unwrap().is_err());
            assert!(changes.next().await.is_none());
        });
        conversation.join().unwrap();
        assert!(block_on(link.changes().next()).unwrap().is_err());
        assert!(block_on(link.ask(Request::Projects, "names")).is_err());
    }
}

mod early {
    use super::*;
    use crate::data::early;

    /// Leaves out only the thread, for which no test may wait in the time of GPUI.
    fn connect_early(service: &StandIn, cx: &TestAppContext) -> Data {
        let surroundings = service.surroundings();
        let early = EarlyConnection(early::connect(&surroundings.connector));
        let data = cx.update(|cx| Data::with_early_connection(surroundings, Some(early), cx));
        cx.run_until_parked();
        data
    }

    #[gpui_kit::test]
    fn an_early_connection_is_the_only_one(cx: &mut TestAppContext) {
        let service = StandIn::default();
        let data = connect_early(&service, cx);

        pass(Duration::from_mins(10), cx);
        assert_eq!(state(&data, cx), "connected");
        assert_eq!(service.attempts(), 1);
        assert_eq!(service.slots(), ["analytics"]);
    }

    #[gpui_kit::test]
    fn one_that_is_slower_than_the_window_is_waited_for(cx: &mut TestAppContext) {
        let service = StandIn::default();
        service.be_slow_to_connect();
        let data = connect_early(&service, cx);
        assert_eq!(state(&data, cx), "connecting");
        pass(Duration::from_secs(1), cx);
        assert_eq!(state(&data, cx), "missing");

        service.let_connect();
        cx.run_until_parked();
        assert_eq!(state(&data, cx), "connected");
        assert_eq!(service.attempts(), 1);
    }

    #[gpui_kit::test]
    fn one_that_failed_is_followed_by_others(cx: &mut TestAppContext) {
        let service = StandIn::default();
        service.go_away();
        let data = connect_early(&service, cx);
        assert_eq!(state(&data, cx), NO_ANSWER);
        assert_eq!(service.attempts(), 1);

        service.come_back();
        pass(Duration::from_millis(100), cx);
        assert_eq!(state(&data, cx), "connected");
        assert_eq!(service.attempts(), 2);
    }

    #[gpui_kit::test]
    fn one_that_was_lost_before_the_window_opened_is_replaced_without_a_word(cx: &mut TestAppContext) {
        let service = StandIn::default();
        let surroundings = service.surroundings();
        let connected = futures_lite::future::block_on(early::connect(&surroundings.connector));
        service.restart();
        let early = EarlyConnection(Box::pin(std::future::ready(connected)));

        let data = cx.update(|cx| Data::with_early_connection(surroundings, Some(early), cx));
        cx.run_until_parked();
        assert_eq!(state(&data, cx), "connecting");
        pass(Duration::from_millis(100), cx);
        assert_eq!(state(&data, cx), "connected");
        assert_eq!(service.attempts(), 2);
    }

    #[gpui_kit::test]
    fn one_to_another_version_is_said_and_not_tried_again(cx: &mut TestAppContext) {
        let service = StandIn::default();
        service.refuse_to_connect(|| other_version(PROTOCOL_VERSION + 1));
        let data = connect_early(&service, cx);

        pass(Duration::from_mins(10), cx);
        assert_eq!(state(&data, cx), "other version: Lustrum has been updated");
        assert_eq!(service.attempts(), 1);
    }
}
