use lustrum_collect::claude_code::{Finished, Launch};
use lustrum_model::{
    Batch, LivePicture, LiveSession, LiveState, LiveUpdate, Message, ModelCall, ModelCallKind, Outcome, Positions,
    Price, PriceOrigin, SourceMode, SourceState, ThreadKey, TokenRates, Tokens, Tool, ToolCall, ToolKind, ToolResult,
};
use lustrum_protocol::connection::{Listener, Stream};
use lustrum_store::Store;
use tempfile::TempDir;

use super::*;
use crate::{
    captured_log::CapturedLog,
    server::{Connection, Known},
};

const PATIENCE: Duration = Duration::from_secs(60);
const AGENT: &str = "agent-a";

/// A tracker that hears only what the test tells it.
struct Service {
    tracker: LiveTracker,
    feed: Arc<LiveFeed>,
    store: Store,
    folder: TempDir,
    subscriber: Subscriber,
}

fn key(id: &str) -> SessionKey {
    SessionKey {
        agent_type: AGENT.to_owned(),
        id: id.to_owned(),
    }
}

fn thread_of(session: &str, subagent: Option<&str>) -> ThreadKey {
    ThreadKey {
        session: session.to_owned(),
        thread: subagent.map_or(ThreadId::Main, |id| ThreadId::Subagent(id.to_owned())),
    }
}

/// A process of this machine has it open.
fn open(id: &str) -> RunningSession {
    RunningSession {
        id: id.to_owned(),
        state: Some(LiveState::Busy),
        since: Some(1),
        sign_of_life: SignOfLife::Process,
    }
}

/// Nobody here can check its process.
fn elsewhere(id: &str, written_at: Timestamp) -> RunningSession {
    RunningSession {
        sign_of_life: SignOfLife::File {
            written_at,
            noticed_at: written_at,
        },
        ..open(id)
    }
}

fn in_state(state: Option<LiveState>, session: RunningSession) -> RunningSession {
    RunningSession { state, ..session }
}

/// A message with a call that hasn't ended.
fn message(id: &str, thread: ThreadKey, at: Timestamp) -> Item {
    let batch = Batch {
        source: "home".to_owned(),
        item: format!("{}/{:?}", thread.session, thread.thread),
        parser_version: 1,
        sessions: vec![lustrum_model::Session {
            id: thread.session.clone(),
            holds_main_thread: thread.thread == ThreadId::Main,
            last_position: 0,
            first_event_at: Some(at),
            last_event_at: Some(at),
            project: None,
            guessed_project: None,
            start_directory: None,
            entrypoint: None,
            title: Some("Pears".to_owned()),
            client_version: None,
        }],
        messages: vec![Message {
            id: id.to_owned(),
            thread,
            positions: Positions { first: 0, last: 0 },
            occurred_at: at,
            ended_at: at,
            turn: None,
            location: None,
            stop_reason: None,
            skill: None,
            effort: None,
            context_tokens: Some(1_250),
            model_calls: vec![ModelCall {
                kind: ModelCallKind::Message,
                model: Some("model-a".to_owned()),
                speed: None,
                inference_region: None,
                web_searches: 0,
                tokens: Tokens {
                    input: 1_250,
                    output: 50,
                    ..Tokens::default()
                },
            }],
            tool_calls: Vec::new(),
        }],
        ..Batch::default()
    };
    Item {
        batch,
        report: Default::default(),
        modified_at: at,
        finished: None,
        prompted_at: None,
        launches: Vec::new(),
    }
}

fn with_call(mut item: Item, call: &str) -> Item {
    let message = &mut item.batch.messages[0];
    message.tool_calls.push(ToolCall {
        id: call.to_owned(),
        position: 0,
        called_at: message.occurred_at,
        tool: Tool {
            name: "tool-shell".to_owned(),
            kind: ToolKind::Shell,
            mcp_server: None,
        },
        descriptor: Some("prune trees".to_owned()),
        input_bytes: None,
    });
    item
}

fn finished(mut item: Item) -> Item {
    item.finished = Some(Finished {
        thread: item.batch.messages[0].thread.clone(),
        at: item.modified_at,
    });
    item
}

fn store_in(folder: &TempDir) -> Store {
    let mut store = Store::open(folder.path().join("lustrum.db")).unwrap();
    store
        .register_source(&Source {
            name: "home".to_owned(),
            path: "/home/sam/.agent".to_owned(),
            agent_type: AGENT.to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        })
        .unwrap();
    store
}

/// A client that is subscribed for as long as this is kept.
struct Subscriber {
    connection: Arc<Connection>,
    _client: Stream,
    _folder: TempDir,
}

impl Subscriber {
    fn to(feed: &LiveFeed) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let listener = Listener::open(folder.path()).unwrap();
        let path = folder.path().to_owned();
        let client = thread::spawn(move || Stream::connect(&path).unwrap());
        let connection = Arc::new(Connection::new(1, listener.accept().unwrap()));
        feed.subscribe(&connection, 1, None);
        Self {
            connection,
            _client: client.join().unwrap(),
            _folder: folder,
        }
    }

    fn has_begun(&self) -> bool {
        !self.connection.is_waiting_for_live()
    }
}

fn picture_of(feed: &LiveFeed) -> LiveUpdate {
    feed.update(&mut Known::default())
}

fn shown_by(feed: &LiveFeed) -> Vec<LiveSession> {
    let sessions = picture_of(feed).sessions.into_iter();
    sessions.map(|session| session.summary).collect()
}

fn ids(shown: &[LiveSession]) -> Vec<&str> {
    shown.iter().map(|session| session.session.id.as_str()).collect()
}

fn unpriced_tokens(session: &LiveSession) -> Option<u64> {
    session.cost.map(|cost| cost.unpriced_tokens)
}

/// What the tracker does, at the times that the test says.
struct Desk {
    tracking: Tracking,
    now: Now,
    store: Store,
    folder: TempDir,
    subscriber: Option<Subscriber>,
}

const MINUTE: Timestamp = 60_000;
const HOUR: Timestamp = 60 * MINUTE;

impl Desk {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let store = store_in(&folder);
        let feed = Arc::<LiveFeed>::default();
        let subscriber = Some(Subscriber::to(&feed));
        let mut tracking = Tracking::new(folder.path().join("lustrum.db"), feed);
        tracking.has_newcomers = true;
        Self {
            tracking,
            now: Now {
                at: Instant::now(),
                date: 1_000 * HOUR,
            },
            store,
            folder,
            subscriber,
        }
    }

    fn tell(&mut self, source: SourceId, sessions: &[RunningSession]) {
        let open = OpenSessions {
            name: format!("source-{source}"),
            agent_type: AGENT.to_owned(),
            sessions: sessions.to_vec(),
        };
        self.tracking.replace(source, Some(open), self.now);
    }

    fn collect(&mut self, items: &[Item]) {
        self.collect_during(items, false);
    }

    fn collect_during(&mut self, items: &[Item], can_be_old: bool) {
        self.store.apply_all(items.iter().map(|item| &item.batch)).unwrap();
        self.tracking.note_stored(News::of(AGENT, items, can_be_old), self.now);
    }

    fn pass(&mut self, ms: Timestamp) {
        self.now.date += ms;
        self.now.at += Duration::from_millis(ms.unsigned_abs());
    }

    fn forget_rests(&mut self) {
        self.tracking.rested_at = None;
        for tracked in self.tracking.sessions.values_mut() {
            tracked.rested_at = None;
        }
    }

    /// Reads whatever has to be, however long reading took before.
    fn shown(&mut self) -> Vec<LiveSession> {
        self.forget_rests();
        self.tracking.catch_up(self.now);
        shown_by(&self.tracking.feed)
    }

    fn newcomer(&mut self) -> Subscriber {
        self.tracking.has_newcomers = true;
        Subscriber::to(&self.tracking.feed)
    }

    fn has_begun(&self) -> bool {
        self.subscriber.as_ref().unwrap().has_begun()
    }

    fn active_subagents(&mut self) -> u64 {
        self.shown()[0].active_subagents
    }
}

impl Service {
    fn start() -> Self {
        let service = Self::before_its_sources(false);
        service.tracker.welcome_subscribers();
        service
    }

    /// Its subscriber comes before the tracker or after it.
    fn before_its_sources(is_early: bool) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let database = folder.path().join("lustrum.db");
        let store = store_in(&folder);
        let feed = Arc::<LiveFeed>::default();
        let early = is_early.then(|| Subscriber::to(&feed));
        let tracker = LiveTracker::start(database, Arc::clone(&feed)).unwrap();
        Self {
            subscriber: early.unwrap_or_else(|| Subscriber::to(&feed)),
            tracker,
            feed,
            store,
            folder,
        }
    }

    fn tell(&self, source: SourceId, name: &str, sessions: &[RunningSession]) {
        let open = OpenSessions {
            name: name.to_owned(),
            agent_type: AGENT.to_owned(),
            sessions: sessions.to_vec(),
        };
        self.tracker.events.send(Event::Open(source, open)).unwrap();
    }

    fn collect(&mut self, items: &[Item]) {
        self.store.apply_all(items.iter().map(|item| &item.batch)).unwrap();
        self.tracker.note_stored(AGENT, items, false);
    }

    fn shown(&self) -> Vec<LiveSession> {
        shown_by(&self.feed)
    }

    /// Waits until the running sessions are shown like that.
    #[track_caller]
    fn until(&self, what: &str, is_awaited: impl Fn(&[LiveSession]) -> bool) -> Vec<LiveSession> {
        let started = Instant::now();
        loop {
            let shown = self.shown();
            if is_awaited(&shown) {
                return shown;
            }
            assert!(started.elapsed() < PATIENCE, "still waiting: {what}: {shown:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    fn until_begun(&self) {
        self.until("the subscriber begins", |_| self.subscriber.has_begun());
    }

    #[track_caller]
    fn until_running(&self, expected: &[&str]) {
        self.until(&format!("{expected:?}"), |shown| ids(shown) == expected);
    }
}

#[test]
fn a_session_is_shown_before_anything_is_known_of_it_and_filled_in_later() {
    let mut service = Service::start();
    service.tell(1, "home", &[open("session-1")]);
    let empty = service.until("session-1", |shown| shown.len() == 1).remove(0);
    let presence = Presence {
        sources: vec!["home".to_owned()],
        state: Some(LiveState::Busy),
        since: Some(1),
    };
    assert_eq!(empty, describe_unread(key("session-1"), presence).session);

    let now = Now::read().date;
    let item = with_call(message("msg_1", thread_of("session-1", None), now), "toolu_1");
    service.collect(&[item, message("msg_2", thread_of("session-2", None), now)]);

    let full = service
        .until("the title", |shown| shown[0].title.as_deref() == Some("Pears"))
        .remove(0);
    let mut database = ReadOnlyStore::open(service.folder.path().join("lustrum.db")).unwrap();
    let snapshot = database.snapshot().unwrap();
    let id = snapshot.find_session("session-1", None).unwrap().unwrap();
    let detail = snapshot.session(id).unwrap();
    assert_eq!(full.cost, Some(detail.summary.usage.cost));
    assert_eq!(unpriced_tokens(&full), Some(1_300));
    assert_eq!(full.context_tokens, Some(1_250));
    assert_eq!(
        (&full.title, full.context_tokens),
        (&detail.summary.title, detail.context_tokens)
    );
    assert_eq!(full.model.as_deref(), Some("model-a"));
    assert_eq!(full.started_at, Some(now));
    let open_call = full.at_work.first[0].open_call.as_ref();
    assert_eq!(open_call, detail.threads[0].tool_calls.first());
    assert!(open_call.is_some());
    assert_eq!(service.shown().len(), 1, "session-2 isn't running");
}

#[test]
fn a_session_runs_until_the_last_of_its_processes_has_ended() {
    let service = Service::start();
    let state = |state| in_state(state, open("session-1"));
    service.tell(
        1,
        "home",
        &[state(Some(LiveState::Waiting)), state(Some(LiveState::Busy))],
    );
    service.tell(2, "pi", &[state(None), open("session-2")]);
    let shown = service.until("both sources", |shown| {
        shown.len() == 2 && shown[0].sources == ["home", "pi"]
    });
    assert_eq!(shown[0].state, Some(LiveState::Waiting), "it needs a person");

    service.tell(
        1,
        "home",
        &[state(Some(LiveState::Background)), state(Some(LiveState::Idle))],
    );
    service.until("in the background", |shown| {
        shown[0].state == Some(LiveState::Background)
    });
    service.tell(
        1,
        "home",
        &[state(Some(LiveState::Background)), state(Some(LiveState::Busy))],
    );
    service.until("busy", |shown| shown[0].state == Some(LiveState::Busy));
    service.tell(1, "home", &[]);
    service.until("one source", |shown| {
        shown[0].sources == ["pi"] && shown[0].state.is_none()
    });
    service.tell(2, "pi", &[open("session-3")]);
    service.until_running(&["session-3"]);
    service.tracker.events.send(Event::Left(2)).unwrap();
    service.until_running(&[]);
}

#[test]
fn a_silent_session_that_should_make_progress_ends_after_5_minutes_and_any_other_after_24_hours() {
    for (state, has_open_call, limit) in [
        (Some(LiveState::Busy), false, 5 * MINUTE),
        (None, false, 5 * MINUTE),
        (Some(LiveState::Idle), false, 24 * HOUR),
        (Some(LiveState::Background), false, 24 * HOUR),
        (Some(LiveState::Waiting), false, 24 * HOUR),
        (Some(LiveState::Busy), true, 24 * HOUR),
        (None, true, 24 * HOUR),
    ] {
        let mut desk = Desk::new();
        let at = desk.now.date;
        let item = message("msg_1", thread_of("session-1", None), at - MINUTE);
        let item = if has_open_call {
            with_call(item, "toolu_1")
        } else {
            item
        };
        desk.collect(&[item]);
        desk.tell(1, &[in_state(state, elsewhere("session-1", at))]);

        assert_eq!(desk.shown().len(), 1, "{state:?} {has_open_call}");
        assert_eq!(desk.tracking.sessions[&key("session-1")].changes_at, Some(at + limit));
        desk.pass(limit - 1);
        assert_eq!(desk.shown().len(), 1, "{state:?} {has_open_call}");
        desk.pass(1);
        assert_eq!(desk.shown(), [], "{state:?} {has_open_call}");
    }
}

#[test]
fn a_session_with_a_subagent_in_a_long_call_is_silent_for_a_good_reason() {
    let mut desk = Desk::new();
    let at = desk.now.date;
    let item = message("msg_1", thread_of("session-1", Some("pear")), at);
    desk.collect(&[with_call(item, "toolu_1")]);
    desk.tell(1, &[elsewhere("session-1", at)]);

    desk.pass(HOUR - 1);
    assert_eq!(desk.active_subagents(), 1);
    desk.pass(1);
    assert_eq!(desk.shown(), []);
}

#[test]
fn a_silent_session_is_back_as_soon_as_something_happens_in_it() {
    let mut desk = Desk::new();
    let at = desk.now.date;
    desk.collect(&[message("msg_1", thread_of("session-1", None), at - HOUR)]);
    desk.tell(1, &[elsewhere("session-1", at - HOUR)]);
    assert_eq!(desk.shown(), []);

    desk.collect(&[message("msg_2", thread_of("session-1", None), at)]);
    assert_eq!(desk.shown().len(), 1);
}

#[test]
fn growth_is_noticed_by_the_local_clock() {
    for error in [-2 * HOUR, 2 * HOUR] {
        let mut desk = Desk::new();
        let there = desk.now.date + error;
        desk.collect(&[message("msg_1", thread_of("session-1", None), there)]);
        let sign_of_life = SignOfLife::File {
            written_at: there,
            noticed_at: there.min(desk.now.date),
        };
        let session = RunningSession {
            sign_of_life,
            ..open("session-1")
        };
        desk.tell(1, &[session]);
        desk.shown();

        desk.pass(MINUTE);
        desk.collect(&[message("msg_2", thread_of("session-1", None), there + MINUTE)]);

        assert_eq!(desk.shown().len(), 1, "{error}");
        desk.pass(5 * MINUTE - 1);
        assert_eq!(desk.shown().len(), 1, "{error}");
        desk.pass(1);
        assert_eq!(desk.shown(), [], "{error}");
    }
}

#[test]
fn what_an_import_finds_is_no_sign_of_life() {
    let mut desk = Desk::new();
    let long_ago = desk.now.date - 30 * HOUR;
    desk.tell(1, &[in_state(Some(LiveState::Idle), elsewhere("session-1", long_ago))]);
    for number in 0..3 {
        let item = message(
            &number.to_string(),
            thread_of("session-1", None),
            long_ago + number * MINUTE,
        );
        desk.collect_during(&[item], true);
        assert_eq!(desk.shown(), []);
    }
}

#[test]
fn of_several_files_that_cannot_be_checked_only_the_last_one_counts() {
    let mut desk = Desk::new();
    let at = desk.now.date;
    let subagent = message("msg_1", thread_of("session-1", Some("pear")), at - 2 * HOUR);
    desk.collect(&[with_call(subagent, "toolu_1")]);
    let left_behind = elsewhere("session-1", at - 2 * HOUR);
    let resumed = RunningSession {
        since: Some(at - MINUTE),
        ..in_state(Some(LiveState::Idle), elsewhere("session-1", at - MINUTE))
    };
    desk.tell(1, &[left_behind.clone(), resumed.clone()]);
    desk.collect(&[message("msg_2", thread_of("session-1", None), at)]);

    let shown = desk.shown().remove(0);
    assert_eq!((shown.state, shown.active_subagents), (Some(LiveState::Idle), 0));

    // What happens in the session is a sign of the process that is known to run, and of no other.
    let checked = in_state(Some(LiveState::Idle), open("session-1"));
    desk.tell(1, &[left_behind, checked]);
    assert_eq!(desk.shown()[0].state, Some(LiveState::Idle));
}

#[test]
fn a_subagent_stops_counting_when_it_finishes_or_falls_silent() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    let at = desk.now.date;
    let of = |subagent| thread_of("session-1", Some(subagent));
    desk.collect(&[
        message("msg_1", of("pear"), at),
        message("msg_2", of("plum"), at - 2 * MINUTE),
        finished(message("msg_3", of("quince"), at)),
    ]);
    assert_eq!(desk.active_subagents(), 2);
    desk.pass(3 * MINUTE - 1);
    assert_eq!(desk.active_subagents(), 2);
    desk.pass(1);
    assert_eq!(desk.active_subagents(), 1, "plum is silent");

    desk.collect(&[finished(message("msg_4", of("pear"), desk.now.date))]);
    assert_eq!(desk.active_subagents(), 0);
    desk.pass(1);
    desk.collect(&[message("msg_5", of("quince"), desk.now.date)]);
    assert_eq!(desk.active_subagents(), 1, "quince went on");
}

#[test]
fn a_subagent_goes_by_the_local_clock_as_well() {
    for error in [-2 * HOUR, 2 * HOUR] {
        let mut desk = Desk::new();
        desk.tell(1, &[open("session-1")]);
        let there = desk.now.date + error;
        let of_pear = |id, at| message(id, thread_of("session-1", Some("pear")), at);
        desk.collect(&[of_pear("msg_1", there)]);
        desk.pass(MINUTE);
        desk.collect(&[of_pear("msg_2", there + MINUTE)]);

        assert_eq!(desk.active_subagents(), 1, "{error}");
        desk.pass(5 * MINUTE - 1);
        assert_eq!(desk.active_subagents(), 1, "{error}");
        assert_eq!(
            desk.tracking.sessions[&key("session-1")].changes_at,
            Some(desk.now.date + 1)
        );
        desk.pass(1);
        assert_eq!(desk.active_subagents(), 0, "{error}");
    }
}

#[test]
fn a_first_event_from_a_clock_that_is_ahead_already_says_so() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    let there = desk.now.date + 2 * HOUR;
    desk.collect(&[message("msg_1", thread_of("session-1", Some("pear")), there)]);

    desk.pass(5 * MINUTE - 1);
    assert_eq!(desk.active_subagents(), 1);
    desk.pass(1);
    assert_eq!(desk.active_subagents(), 0);
}

#[test]
fn an_event_that_is_noticed_late_does_not_wake_a_silent_subagent() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    for (number, subagent) in ["pear", "plum"].into_iter().enumerate() {
        let id = format!("msg_{number}");
        desk.pass(1);
        desk.collect(&[message(&id, thread_of("session-1", Some(subagent)), desk.now.date)]);
    }
    let at = desk.now.date;
    desk.pass(5 * MINUTE);
    assert_eq!(desk.active_subagents(), 0);

    desk.collect(&[message("late", thread_of("session-1", None), at + 1)]);

    assert_eq!(desk.active_subagents(), 0);
}

#[test]
fn an_agent_that_was_only_launched_is_at_work() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    let at = desk.now.date;
    let main = with_call(message("msg_1", thread_of("session-1", None), at - 20), "toolu_1");
    let mut agent = message("msg_2", thread_of("session-1", Some("pear")), at - 10);
    agent.batch.threads.push(lustrum_model::Thread {
        key: thread_of("session-1", Some("pear")),
        subagent_type: None,
        model: None,
        effort: None,
        depth: None,
        parent: Some(ThreadId::Main),
        spawning_tool_call: Some("toolu_1".to_owned()),
    });
    let mut answer = message("msg_3", thread_of("session-1", None), at - 5);
    answer.batch.tool_results.push(ToolResult {
        tool_call: "toolu_1".to_owned(),
        ended_at: at - 5,
        outcome: Outcome::Succeeded,
        result_bytes: None,
    });
    desk.collect(&[main.clone(), agent.clone(), answer.clone()]);
    assert_eq!(desk.active_subagents(), 0, "the answer was all that it had to say");

    answer.launches.push(Launch {
        tool_call: "toolu_1".to_owned(),
        at: at - 5,
    });
    desk.collect(&[answer]);
    assert_eq!(desk.active_subagents(), 1);

    desk.collect(&[message("msg_4", thread_of("session-1", None), at)]);
    assert_eq!(desk.active_subagents(), 1, "whatever else happens");
}

#[test]
fn threads_at_work_are_told_in_the_order_they_began_and_only_once() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    let at = desk.now.date;
    let of = |subagent| thread_of("session-1", Some(subagent));
    desk.collect(&[
        message("msg_1", of("quince"), at - 10),
        message("msg_2", of("plum"), at - 10),
        message("msg_3", of("apple"), at - 5),
        message("msg_4", of("sloe"), at - 20),
        with_call(message("msg_5", thread_of("session-1", None), at), "toolu_1"),
    ]);

    let shown = desk.shown().remove(0);

    let threads = shown.at_work.first.into_iter().map(|thread| thread.thread);
    let expected = [None, Some("sloe"), Some("plum"), Some("quince"), Some("apple")];
    let expected = expected.map(|subagent| thread_of("session-1", subagent).thread);
    assert_eq!(threads.collect::<Vec<_>>(), expected);

    let mut known = Known::default();
    desk.tracking.feed.update(&mut known);
    desk.tracking.note_new_prices(desk.now);
    desk.shown();
    assert_eq!(desk.tracking.feed.update(&mut known), LiveUpdate::default());
}

#[test]
fn a_main_thread_has_finished_however_long_its_subagents_go_on() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    let main = || thread_of("session-1", None);
    let pear = || thread_of("session-1", Some("pear"));
    let at_work = |desk: &mut Desk| {
        let threads = desk.shown().remove(0).at_work.first.into_iter();
        threads.map(|thread| thread.thread).collect::<Vec<_>>()
    };
    desk.collect(&[
        finished(message("msg_1", main(), desk.now.date)),
        message("msg_2", pear(), desk.now.date),
    ]);
    assert_eq!(at_work(&mut desk), [pear().thread]);

    desk.pass(2 * HOUR);
    desk.collect(&[message("msg_3", pear(), desk.now.date)]);
    assert_eq!(at_work(&mut desk), [pear().thread]);

    desk.collect(&[message("msg_4", main(), desk.now.date)]);
    assert_eq!(at_work(&mut desk), [ThreadId::Main, pear().thread]);
}

#[test]
fn the_latest_final_reply_and_the_latest_prompt_count_in_whatever_order_they_are_read() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    let at = desk.now.date;
    let main = |id, at| message(id, thread_of("session-1", None), at);
    let prompted = |mut item: Item, at| {
        item.prompted_at = Some(at);
        item
    };
    desk.collect(&[
        message("msg_1", thread_of("session-1", Some("pear")), at),
        prompted(finished(main("msg_2", at - 10)), at - 20),
    ]);
    assert_eq!(desk.shown()[0].at_work.total, 1);
    desk.collect(&[prompted(finished(main("msg_3", at - 30)), at - 40)]);
    assert_eq!(desk.shown()[0].at_work.total, 1, "an older transcript");

    let mut prompt = main("msg_4", at - 30);
    prompt.batch.messages.clear();
    desk.collect(&[prompted(prompt, at - 5)]);
    assert_eq!(desk.shown()[0].at_work.total, 2);
    desk.collect(&[finished(main("msg_5", at - 15))]);
    assert_eq!(desk.shown()[0].at_work.total, 2, "a final reply from before the prompt");
}

#[test]
fn a_type_that_becomes_known_later_is_told_with_every_event_of_its_thread() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    let at = desk.now.date;
    let pear = || thread_of("session-1", Some("pear"));
    desk.collect(&[
        with_call(message("msg_1", thread_of("session-1", None), at - 10), "toolu_1"),
        with_call(message("msg_2", pear(), at - 5), "toolu_2"),
    ]);
    desk.shown();
    let mut known = Known::default();
    let mut picture = LivePicture::default();
    picture.apply(desk.tracking.feed.update(&mut known));

    let mut described = message("msg_3", pear(), at);
    described.batch.threads.push(lustrum_model::Thread {
        key: pear(),
        subagent_type: Some("picker".to_owned()),
        model: None,
        effort: None,
        depth: None,
        parent: None,
        spawning_tool_call: None,
    });
    desk.collect(&[described]);
    desk.shown();

    let update = desk.tracking.feed.update(&mut known);
    let told = &update.sessions[0];
    assert!(!told.replaces_events);
    let threads: Vec<_> = told.events.iter().map(|event| &event.thread).collect();
    assert_eq!(threads, [&pear().thread; 2], "its start and its call");
    let types = told.events.iter().map(|event| event.subagent_type.as_deref());
    assert!(types.eq([Some("picker"); 2]));
    picture.apply(update);
    let mut fresh = LivePicture::default();
    fresh.apply(picture_of(&desk.tracking.feed));
    assert_eq!(picture, fresh);
}

#[test]
fn nothing_is_read_while_nobody_is_subscribed() {
    let mut desk = Desk::new();
    desk.subscriber = None;
    desk.tell(1, &[open("session-1"), elsewhere("session-2", desk.now.date)]);
    desk.collect(&[message("msg_1", thread_of("session-1", None), desk.now.date)]);

    assert_eq!(desk.tracking.wait(desk.now), None);
    desk.tracking.read_next(desk.now);
    assert!(desk.tracking.store.is_none());
    assert_eq!(shown_by(&desk.tracking.feed), []);

    desk.pass(HOUR);
    desk.subscriber = Some(Subscriber::to(&desk.tracking.feed));
    desk.tracking.catch_up(desk.now);

    let shown = shown_by(&desk.tracking.feed);
    assert_eq!(ids(&shown), ["session-1"]);
    assert_eq!(unpriced_tokens(&shown[0]), Some(1_300));

    desk.subscriber = None;
    desk.collect(&[message("msg_2", thread_of("session-1", None), desk.now.date)]);
    desk.pass(HOUR);
    desk.subscriber = Some(Subscriber::to(&desk.tracking.feed));
    desk.tracking.catch_up(desk.now);

    let shown = shown_by(&desk.tracking.feed);
    assert_eq!(unpriced_tokens(&shown[0]), Some(2_600), "it was read before");
}

#[test]
fn a_subscriber_waits_until_the_sources_are_known_even_if_there_are_none() {
    for is_early in [false, true] {
        let service = Service::before_its_sources(is_early);
        service.tell(1, "home", &[open("session-1")]);
        service.until_running(&["session-1"]);
        assert!(!service.subscriber.has_begun(), "early: {is_early}");

        service.tracker.welcome_subscribers();
        service.until_begun();

        let service = Service::before_its_sources(is_early);
        service.tracker.welcome_subscribers();
        service.until_begun();
        assert_eq!(service.shown(), []);
    }
}

#[test]
fn a_subscriber_that_still_waits_is_told_nothing_when_the_tracker_stops() {
    let service = Service::start();
    service.tracker.events.send(Event::Followed(1)).unwrap();
    service.tell(2, "away", &[open("session-2")]);
    let newcomer = Subscriber::to(&service.feed);
    service.until_running(&["session-2"]);
    assert!(!newcomer.has_begun());

    drop(service.tracker);

    assert!(!newcomer.has_begun());
    assert!(!Subscriber::to(&service.feed).has_begun());
}

#[test]
fn a_first_picture_has_the_sessions_of_every_source() {
    let mut desk = Desk::new();
    desk.tracking.wait_for(1, desk.now);
    desk.tracking.wait_for(2, desk.now);
    desk.tracking.settle(desk.now);
    assert!(!desk.has_begun());
    desk.tell(1, &[open("session-1")]);
    desk.tracking.settle(desk.now);
    assert!(!desk.has_begun());

    desk.tell(2, &[open("session-2")]);
    desk.tracking.settle(desk.now);

    assert!(desk.has_begun());
    assert_eq!(ids(&shown_by(&desk.tracking.feed)), ["session-1", "session-2"]);
}

#[test]
fn a_source_that_says_nothing_holds_up_nobody_for_long() {
    let limit = Timestamp::try_from(LONGEST_WAIT_FOR_SOURCE.as_millis()).unwrap();
    let mut desk = Desk::new();
    desk.tracking.wait_for(1, desk.now);
    desk.tracking.wait_for(2, desk.now);
    desk.tell(1, &[open("session-1")]);
    desk.tracking.read_next(desk.now);
    desk.pass(limit - 1);
    desk.tracking.settle(desk.now);
    assert!(!desk.has_begun());
    assert_eq!(desk.tracking.wait(desk.now), Some(Duration::from_millis(1)));

    desk.pass(1);
    desk.tracking.settle(desk.now);

    assert!(desk.has_begun());
    assert_eq!(ids(&shown_by(&desk.tracking.feed)), ["session-1"]);
    assert_eq!(desk.tracking.wait(desk.now), None);
    let next = desk.newcomer();
    desk.tracking.settle(desk.now);
    assert!(next.has_begun(), "it is given up only once");
    desk.tell(2, &[open("session-2")]);
    assert_eq!(ids(&desk.shown()), ["session-1", "session-2"]);
}

#[test]
fn a_source_that_is_added_later_holds_up_only_new_subscribers() {
    let mut desk = Desk::new();
    desk.tracking.settle(desk.now);
    assert!(desk.has_begun());

    desk.tracking.wait_for(1, desk.now);
    assert_eq!(desk.tracking.wait(desk.now), None, "nobody waits");
    let newcomer = desk.newcomer();
    desk.tracking.settle(desk.now);
    assert!(desk.has_begun() && !newcomer.has_begun());

    desk.tracking.let_go(1);
    desk.tracking.settle(desk.now);
    assert!(newcomer.has_begun(), "the source is gone");
}

#[test]
fn a_source_that_is_followed_anew_ends_only_what_no_longer_runs() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1"), open("session-2")]);
    assert_eq!(desk.shown().len(), 2);

    desk.tracking.wait_for(2, desk.now);
    desk.tracking.let_go(1);
    let newcomer = desk.newcomer();
    desk.tracking.settle(desk.now);
    assert_eq!(ids(&shown_by(&desk.tracking.feed)), ["session-1", "session-2"]);

    desk.tell(2, &[open("session-1")]);
    desk.tracking.settle(desk.now);

    assert!(newcomer.has_begun());
    assert_eq!(ids(&shown_by(&desk.tracking.feed)), ["session-1"]);
}

#[test]
fn a_source_that_is_removed_goes_at_once_or_when_no_other_is_awaited() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    desk.tell(2, &[open("session-2")]);
    assert_eq!(desk.shown().len(), 2);
    desk.tracking.let_go(1);
    desk.tracking.settle(desk.now);
    assert_eq!(ids(&shown_by(&desk.tracking.feed)), ["session-2"]);

    desk.tracking.wait_for(3, desk.now);
    desk.tracking.let_go(2);
    desk.tracking.settle(desk.now);
    assert_eq!(ids(&shown_by(&desk.tracking.feed)), ["session-2"]);
    assert_eq!(desk.tracking.wait(desk.now), Some(LONGEST_WAIT_FOR_SOURCE));

    desk.now.at += LONGEST_WAIT_FOR_SOURCE;
    desk.tracking.settle(desk.now);
    assert_eq!(shown_by(&desk.tracking.feed), []);
}

#[test]
fn new_prices_concern_every_running_session() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1"), open("session-2")]);
    for session in ["session-1", "session-2"] {
        desk.collect(&[message(session, thread_of(session, None), desk.now.date)]);
    }
    let costs = |shown: Vec<LiveSession>| {
        let costs = shown.into_iter().map(|session| session.cost.unwrap().nanodollars);
        costs.collect::<Vec<_>>()
    };
    assert_eq!(costs(desk.shown()), [None, None]);

    let price = Price {
        model: "model-a".to_owned(),
        starts_at: 0,
        rates: TokenRates {
            input: 1_000_000_000,
            output: 2_000_000_000,
            cache_read: None,
            cache_write_5m: None,
            cache_write_1h: None,
        },
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    };
    desk.store.replace_prices(PriceOrigin::Override, &[price]).unwrap();
    assert_eq!(costs(desk.shown()), [None, None], "nobody has said so");
    desk.tracking.note_new_prices(desk.now);

    // 1,250 at $1 and 50 at $2 a million.
    assert_eq!(costs(desk.shown()), [Some(1_350_000); 2]);
}

#[test]
fn all_sessions_share_the_time_for_reading() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1"), open("session-2")]);
    desk.shown();
    let rested_at = desk.tracking.rested_at.unwrap();
    assert!(rested_at > desk.now.at);
    desk.now.at = rested_at + SHORTEST_REST * 100;
    for number in 1..3 {
        let session = format!("session-{number}");
        desk.collect(&[message(&session, thread_of(&session, None), desk.now.date)]);
    }
    let count_read = |desk: &Desk| {
        let shown = shown_by(&desk.tracking.feed);
        shown.iter().filter(|session| session.title.is_some()).count()
    };

    desk.tracking.read_next(desk.now);
    desk.tracking.read_next(desk.now);
    assert_eq!(count_read(&desk), 1);
    let rested_at = desk.tracking.rested_at.unwrap();
    let wait = desk.tracking.wait(desk.now).unwrap();
    assert_eq!(wait, rested_at - desk.now.at);

    desk.now.at = rested_at;
    desk.tracking.read_next(desk.now);
    assert_eq!(count_read(&desk), 2);
}

#[test]
fn a_session_that_changes_all_the_time_is_not_read_all_the_time() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("session-1")]);
    let mut known = Known::default();
    let mut changes = 0;
    for number in 0..150 {
        let id = format!("msg_{number}");
        desk.collect(&[message(&id, thread_of("session-1", None), desk.now.date)]);
        desk.tracking.rested_at = None;
        desk.tracking.read_next(desk.now);
        if desk.tracking.feed.update(&mut known) != LiveUpdate::default() {
            changes += 1;
        }
        desk.pass(10);
    }

    // How long reading really takes can only make them fewer.
    assert!((1..=6).contains(&changes), "{changes} changes");
    assert_eq!(unpriced_tokens(&desk.shown()[0]), Some(150 * 1_300));
}

#[test]
fn reading_takes_a_fifth_of_the_time_at_most() {
    let mut desk = Desk::new();
    let ms = Duration::from_millis;
    desk.tracking.rest_after(ms(100), desk.now);
    desk.tracking.rest_after(ms(50), desk.now);
    assert_eq!(desk.tracking.rested_at, Some(desk.now.at + ms(5 * 150)));

    desk.pass(1_000);
    desk.tracking.rest_after(ms(100), desk.now);
    assert_eq!(desk.tracking.rested_at, Some(desk.now.at + ms(5 * 100)));
}

#[test]
fn a_session_whose_time_has_come_is_not_held_back_by_one_that_always_changes() {
    let mut desk = Desk::new();
    desk.tell(1, &[open("busy"), elsewhere("over", desk.now.date)]);
    assert_eq!(ids(&desk.shown()), ["busy", "over"]);
    desk.pass(5 * MINUTE);

    for number in 0..2 {
        let id = format!("msg_{number}");
        desk.collect(&[message(&id, thread_of("busy", None), desk.now.date)]);
        desk.pass(1_000);
        desk.forget_rests();
        desk.tracking.read_next(desk.now);
    }

    let shown = shown_by(&desk.tracking.feed);
    assert_eq!(ids(&shown), ["busy"]);
    assert!(unpriced_tokens(&shown[0]).is_some(), "it had its turn as well");
}

#[test]
fn a_machine_that_was_asleep_soon_looks_at_the_clock_again() {
    let mut desk = Desk::new();
    let now = desk.now;
    assert_eq!(desk.tracking.wait(now), None);
    let mut wait = |is_outdated: bool, rest: u64, changes_in: Option<Timestamp>| {
        let tracked = Tracked {
            outdated_since: is_outdated.then_some(now.at),
            rested_at: Some(now.at + Duration::from_secs(rest)),
            changes_at: changes_in.map(|ms| now.date + ms),
            ..Tracked::new(now)
        };
        desk.tracking.sessions.insert(key("session-1"), tracked);
        desk.tracking.wait(now).map(|wait| wait.as_secs())
    };

    assert_eq!(wait(false, 0, None), None);
    assert_eq!(wait(false, 0, Some(5 * MINUTE)), Some(30));
    assert_eq!(wait(false, 0, Some(20_000)), Some(20));
    assert_eq!(wait(false, 9, Some(-1)), Some(9));
    assert_eq!(wait(true, 60, Some(0)), Some(60));
    assert_eq!(wait(true, 0, None), Some(0));
}

#[test]
fn it_leaves_the_log_of_the_database_to_the_writer_when_it_stops() {
    let service = Service::start();
    service.tell(1, "home", &[open("session-1")]);
    service.until_running(&["session-1"]);

    drop(service.tracker);

    drop(service.store);
    assert!(!service.folder.path().join("lustrum.db-wal").exists());
}

#[test]
fn a_session_that_cannot_be_read_is_logged_once_however_often_it_is_tried() {
    let mut desk = Desk::new();
    desk.tracking.database = desk.folder.path().join("missing.db");
    desk.tell(1, &[open("session-1")]);
    let log = CapturedLog::default();

    for _ in 0..3 {
        assert_eq!(log.during(|| desk.shown()), []);
        assert_eq!(log.count("a running session could not be read"), 1);
    }
}

#[test]
fn a_database_that_cannot_be_read_is_tried_again() {
    let folder = tempfile::tempdir().unwrap();
    let database = folder.path().join("lustrum.db");
    let feed = Arc::<LiveFeed>::default();
    let tracker = LiveTracker::start(database.clone(), Arc::clone(&feed)).unwrap();
    let _subscriber = Subscriber::to(&feed);
    let event = Event::Open(
        1,
        OpenSessions {
            name: "home".to_owned(),
            agent_type: AGENT.to_owned(),
            sessions: vec![open("session-1")],
        },
    );
    tracker.events.send(event).unwrap();
    thread::sleep(Duration::from_millis(100));
    assert_eq!(picture_of(&feed), LiveUpdate::default());

    drop(Store::open(&database).unwrap());

    let started = Instant::now();
    while picture_of(&feed).sessions.is_empty() {
        assert!(started.elapsed() < PATIENCE);
        thread::sleep(Duration::from_millis(5));
    }
}
