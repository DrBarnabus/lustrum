#[cfg(test)]
mod tests;

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use futures_lite::future;
use gpui_kit::{App, Context, Entity, Subscription, Task};
use jiff::Timestamp;
use lustrum_model::Filter;
use lustrum_protocol::{Answer, ClientError, Fresh, Freshness, FromAnswer};

use super::{
    connection::{ANSWERS_WITHIN, Connection, ConnectionEvent},
    filter::{FilterChanged, SharedFilter},
    pause::Pause,
    question::{Question, Renewal},
    shown::{Place, Shown},
    trouble::Trouble,
};

/// How long an answer may take before what is there instead looks different, so that a quick one never flickers.
pub(super) const MOMENT: Duration = Duration::from_millis(200);
/// As long as the command line tool. Analytics that are only being prepared are ready before that.
const WORTH_SAYING: Duration = Duration::from_secs(5);
/// How many times as long as its last answer took a panel rests before it asks for newer data. Otherwise the service would
/// never rest while sessions run.
const RESTS_TIMES: u32 = 4;
const LONGEST_REST: Duration = Duration::from_secs(10);

/// Something that is asked of the service, and kept up to date for as long as it can be seen.
///
/// What it asks can depend on the filter. A changed question takes the place of the one before, whose answer is never
/// shown any more. Changed data only leads to one more question once the present one is answered, and after a rest.
pub struct Panel<Q: Question> {
    question: Box<dyn Fn(&Filter) -> Q>,
    place: Place,
    connection: Entity<Connection>,
    filter: Entity<SharedFilter>,
    shown: Entity<Shown>,

    /// What the answer should be to. `None` until there is a filter.
    wanted: Option<Q>,
    answer: Option<Answered<Q>>,
    attempt: Attempt,
    /// What was told while an answer was under way, which may not include it.
    told: Option<Freshness>,
    /// What is wanted isn't asked again before that.
    rests_until: Option<Instant>,
    failing_since: Option<Instant>,
    trouble: Option<Trouble>,
    pause: Pause,
    waiting: Waiting,
    is_held: bool,
    _asking_again: Task<()>,
    _subscriptions: [Subscription; 3],
}

struct Answered<Q: Question> {
    question: Rc<Q>,
    value: Rc<Q::Answer>,
    freshness: Freshness,
    is_outdated: bool,
}

enum Attempt {
    None,
    UnderWay {
        as_of: Option<Freshness>,
        since: Instant,
        _task: Task<()>,
    },
    Pausing {
        _task: Task<()>,
    },
    /// It would fail in the same way again, unless the data has changed since.
    GivenUp {
        as_of: Option<Freshness>,
    },
}

/// Whether there is something to wait for that isn't shown in the meantime.
enum Waiting {
    No,
    Yes { _task: Task<()> },
    ForLong,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content<'a, Q: Question> {
    /// Not even an older value. It is `slow` once it has taken so long that the emptiness needs a word.
    Nothing {
        is_slow: bool,
    },
    Failed(&'a Trouble),
    Value {
        /// What the value answers. For a moment, or longer if the answer takes a while, it isn't what the panel asks now.
        question: &'a Rc<Q>,
        value: &'a Rc<Q::Answer>,
        freshness: Freshness,
        /// It belongs to an older question, and the answer to the new one takes a while.
        is_dimmed: bool,
        /// Why there is no newer value.
        trouble: Option<&'a Trouble>,
    },
}

impl<Q: Question> Panel<Q> {
    pub(super) fn new(
        place: Place,
        connection: &Entity<Connection>,
        filter: &Entity<SharedFilter>,
        shown: &Entity<Shown>,
        question: impl Fn(&Filter) -> Q + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.subscribe(connection, |panel, _, event, cx| panel.follow_connection(*event, cx)),
            cx.subscribe(filter, |panel, _, _: &FilterChanged, cx| panel.look(cx)),
            cx.observe(shown, |panel, _, cx| panel.look(cx)),
        ];
        let mut panel = Self {
            question: Box::new(question),
            place,
            connection: connection.clone(),
            filter: filter.clone(),
            shown: shown.clone(),
            wanted: None,
            answer: None,
            attempt: Attempt::None,
            told: None,
            rests_until: None,
            failing_since: None,
            trouble: None,
            pause: Pause::default(),
            waiting: Waiting::No,
            is_held: false,
            _asking_again: Task::ready(()),
            _subscriptions: subscriptions,
        };
        panel.look(cx);
        panel
    }

    /// Asks something else from now on, such as for another order of the same rows.
    pub fn change_question(&mut self, question: impl Fn(&Filter) -> Q + 'static, cx: &mut Context<Self>) {
        self.question = Box::new(question);
        self.is_held = false;
        self.look(cx);
    }

    /// Asks nothing more until [`change_question`](Self::change_question), for a question that is only known once
    /// something else has been answered. Until then, what is there counts as the value of an older question.
    pub fn hold(&mut self, cx: &mut Context<Self>) {
        self.is_held = true;
        self.attempt = Attempt::None;
        self.look(cx);
    }

    /// Asks the same once more, as soon as the panel can be seen and nothing is under way.
    pub fn ask_again(&mut self, cx: &mut Context<Self>) {
        self.connection.update(cx, Connection::try_again);
        self.pause = Pause::default();
        self.rests_until = None;
        self.renew(cx);
    }

    pub fn content<'a>(&'a self, cx: &'a App) -> Content<'a, Q> {
        let connection = self.connection.read(cx);
        let is_missing = self.needs_answer();
        let trouble = connection.trouble().filter(|_| is_missing).or(self.trouble.as_ref());
        match (&self.answer, trouble) {
            (Some(answer), trouble) => Content::Value {
                question: &answer.question,
                value: &answer.value,
                freshness: answer.freshness,
                is_dimmed: self.is_waiting_for_long(),
                trouble,
            },
            (None, Some(trouble)) => Content::Failed(trouble),
            (None, None) => Content::Nothing {
                is_slow: self.is_waiting_for_long(),
            },
        }
    }

    fn is_waiting_for_long(&self) -> bool {
        matches!(self.waiting, Waiting::ForLong)
    }

    fn follow_connection(&mut self, event: ConnectionEvent, cx: &mut Context<Self>) {
        match event {
            ConnectionEvent::Connected {
                freshness,
                is_other_program,
            } => {
                self.attempt = Attempt::None;
                self.failing_since = None;
                self.trouble = None;
                self.told = None;
                self.rests_until = None;
                if let Some(answer) = &mut self.answer {
                    answer.is_outdated |= is_other_program || answer.is_changed_by(freshness);
                }
                self.look(cx);
            }
            ConnectionEvent::Lost => {
                self.attempt = Attempt::None;
                self.told = None;
            }
            ConnectionEvent::Changed(freshness) => self.follow_change(freshness, cx),
        }
    }

    fn follow_change(&mut self, freshness: Freshness, cx: &mut Context<Self>) {
        if Q::RENEWAL == Renewal::WhenTold {
            return;
        }
        if let Some(answer) = &mut self.answer {
            // Even if something else is asked at the moment, because this can be wanted again.
            answer.is_outdated |= answer.is_changed_by(freshness);
        }
        match self.attempt {
            Attempt::UnderWay { .. } => self.told = Some(freshness),
            Attempt::GivenUp { as_of } if !is_news::<Q>(as_of, freshness) => {}
            _ if self.needs_answer() => {
                self.attempt = Attempt::None;
                self.look(cx);
            }
            _ => {}
        }
    }

    fn renew(&mut self, cx: &mut Context<Self>) {
        if let Some(answer) = &mut self.answer {
            answer.is_outdated = true;
        }
        if !matches!(self.attempt, Attempt::UnderWay { .. }) {
            self.attempt = Attempt::None;
        }
        self.look(cx);
    }

    /// Whether what it has, if anything, is older than the data or answers another question.
    pub fn needs_answer(&self) -> bool {
        self.wanted.is_some()
            && self
                .answer
                .as_ref()
                .is_none_or(|answer| answer.is_outdated || Some(&*answer.question) != self.wanted.as_ref())
    }

    /// Asks if there is a reason to, such as a changed filter, which a panel otherwise hears of by itself.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        let is_shown = self.shown.read(cx).shows(self.place, cx);
        if self.is_held {
            self.wait(is_shown, cx);
            return;
        }
        let Some(wanted) = self.filter.read(cx).filter().map(&self.question) else {
            return;
        };
        if self.wanted.as_ref() != Some(&wanted) {
            self.wanted = Some(wanted);
            self.attempt = Attempt::None;
            self.told = None;
            self.rests_until = None;
            self.failing_since = None;
            self.trouble = None;
            self.pause = Pause::default();
            cx.notify();
        }
        if is_shown && self.needs_answer() && matches!(self.attempt, Attempt::None) {
            let now = cx.background_executor().now();
            match self.rests_until.filter(|until| *until > now) {
                Some(until) => self.look_after(until.duration_since(now), cx),
                None => self.ask(cx),
            }
        }
        self.wait(is_shown, cx);
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let (Some(link), Some(question)) = (self.connection.read(cx).link(), self.wanted.clone()) else {
            return;
        };
        let slot = format!("panel {}", cx.entity_id());
        let answering = link.ask(question.request(Timestamp::now()), &slot);
        let limit = Q::IS_IN_MEMORY.then(|| cx.background_executor().timer(ANSWERS_WITHIN));
        let task = cx.spawn(async move |panel, cx| {
            let answer = future::or(async { Some(answering.await) }, async {
                match limit {
                    Some(limit) => limit.await,
                    None => future::pending().await,
                }
                None
            });
            let answer = answer.await;
            let _ = panel.update(cx, |panel, cx| match answer {
                Some(answer) => panel.receive(question, answer, cx),
                None => panel.connection.update(cx, Connection::give_up_waiting),
            });
        });
        let as_of = self.connection.read(cx).freshness();
        let since = cx.background_executor().now();
        self.attempt = Attempt::UnderWay {
            as_of,
            since,
            _task: task,
        };
    }

    fn receive(&mut self, question: Q, answer: Result<Fresh<Answer>, ClientError>, cx: &mut Context<Self>) {
        let answer = answer.and_then(|Fresh { freshness, value }| {
            let value = Q::Answer::from_answer(value).ok_or(ClientError::InvalidAnswer)?;
            Ok(Fresh { freshness, value })
        });
        let told = self.told.take();
        if answer.as_ref().err().is_none_or(|error| !error.is_retryable()) {
            self.rest(cx);
        }
        match answer {
            Ok(Fresh { freshness, value }) => {
                self.attempt = Attempt::None;
                self.failing_since = None;
                self.trouble = None;
                self.pause = Pause::default();
                if let Some(time) = Q::asks_again_after(&value) {
                    self.ask_again_after(time, cx);
                }
                let mut answer = Answered {
                    question: Rc::new(question),
                    value: Rc::new(value),
                    freshness,
                    is_outdated: false,
                };
                answer.is_outdated = told.is_some_and(|told| answer.is_changed_by(told));
                self.answer = Some(answer);
            }
            Err(error) => self.fail(&error, told, cx),
        }
        cx.notify();
        self.look(cx);
    }

    fn rest(&mut self, cx: &Context<Self>) {
        if let Attempt::UnderWay { since, .. } = self.attempt {
            let now = cx.background_executor().now();
            let took = now.duration_since(since);
            self.rests_until = Some(now + took.saturating_mul(RESTS_TIMES).min(LONGEST_REST));
        }
    }

    fn fail(&mut self, error: &ClientError, told: Option<Freshness>, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let since = *self.failing_since.get_or_insert(now);
        if !error.is_retryable() {
            self.trouble = Some(Trouble::with_answer(error));
            let as_of = match self.attempt {
                Attempt::UnderWay { as_of, .. } => as_of,
                _ => None,
            };
            self.attempt = if told.is_some_and(|told| is_news::<Q>(as_of, told)) {
                Attempt::None
            } else {
                Attempt::GivenUp { as_of }
            };
            return;
        }
        if now.duration_since(since) >= WORTH_SAYING {
            self.trouble = Some(Trouble::with_answer(error));
        }
        let pause = self.pause.next();
        self.look_after(pause, cx);
    }

    fn look_after(&mut self, pause: Duration, cx: &mut Context<Self>) {
        let pause = cx.background_executor().timer(pause);
        let task = cx.spawn(async move |panel, cx| {
            pause.await;
            let _ = panel.update(cx, |panel, cx| {
                panel.attempt = Attempt::None;
                panel.look(cx);
            });
        });
        self.attempt = Attempt::Pausing { _task: task };
    }

    fn ask_again_after(&mut self, time: Duration, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(time);
        self._asking_again = cx.spawn(async move |panel, cx| {
            wait.await;
            let _ = panel.update(cx, Self::renew);
        });
    }

    /// An answer that is only outdated is as good as it was a moment ago, so nothing is said of waiting for a newer one.
    fn wait(&mut self, is_shown: bool, cx: &mut Context<Self>) {
        let answered = self.answer.as_ref().map(|answer| &*answer.question);
        let is_answered = !self.is_held && answered.is_some() && answered == self.wanted.as_ref();
        if !is_shown || is_answered {
            self.waiting = Waiting::No;
        } else if matches!(self.waiting, Waiting::No) {
            let moment = cx.background_executor().timer(MOMENT);
            let task = cx.spawn(async move |panel, cx| {
                moment.await;
                let _ = panel.update(cx, |panel, cx| {
                    panel.waiting = Waiting::ForLong;
                    cx.notify();
                });
            });
            self.waiting = Waiting::Yes { _task: task };
        }
    }
}

impl<Q: Question> Answered<Q> {
    fn is_changed_by(&self, told: Freshness) -> bool {
        is_news::<Q>(Some(self.freshness), told)
    }
}

fn is_news<Q: Question>(as_of: Option<Freshness>, told: Freshness) -> bool {
    match Q::RENEWAL {
        Renewal::WhenDataChanges => as_of != Some(told),
        Renewal::WhenAnythingChanges => true,
        Renewal::WhenTold => false,
    }
}
