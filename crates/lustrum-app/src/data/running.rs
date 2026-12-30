#[cfg(test)]
mod tests;

use std::rc::Rc;

use futures_lite::StreamExt;
use gpui_kit::{Context, Entity, EntityId, Subscription, Task};
use lustrum_model::{LivePicture, LiveUpdate, Timestamp};

use super::{
    Instants,
    connection::{Connection, ConnectionEvent},
    panel::MOMENT,
    pause::Pause,
    shown::{Place, Shown},
};

/// The sessions that are running. The service only follows them while something that shows them can be seen.
pub struct RunningSessions {
    connection: Entity<Connection>,
    shown: Entity<Shown>,
    instant: Instants,
    picture: Option<Rc<LivePicture>>,
    /// Until when the picture is known to have been right, unless it still is.
    right_until: Option<Timestamp>,
    is_lost: bool,
    is_dimmed: bool,
    subscriptions_begun: usize,
    viewers: Vec<Viewer>,
    following: Option<Task<()>>,
    /// While a picture from before is still there, until the first update of a new subscription.
    dimming: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

struct Viewer {
    id: EntityId,
    place: Place,
    _release: Subscription,
}

impl RunningSessions {
    pub(super) fn new(
        connection: Entity<Connection>,
        shown: Entity<Shown>,
        instant: Instants,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.subscribe(&connection, |running, _, event, cx| match event {
                ConnectionEvent::Connected { .. } => running.look(cx),
                ConnectionEvent::Lost => {
                    running.stop_following();
                    running.is_lost = true;
                    running.look(cx);
                    cx.notify();
                }
                ConnectionEvent::Changed(_) => {}
            }),
            cx.observe(&shown, |running, _, cx| running.look(cx)),
        ];
        Self {
            connection,
            shown,
            instant,
            picture: None,
            right_until: None,
            is_lost: false,
            is_dimmed: false,
            subscriptions_begun: 0,
            viewers: Vec::new(),
            following: None,
            dimming: None,
            _subscriptions: subscriptions,
        }
    }

    /// `None` until it is known. After that, the last one stays, however long nothing newer comes.
    pub fn picture(&self) -> Option<&Rc<LivePicture>> {
        self.picture.as_ref()
    }

    /// The picture, unless it is too old to say who is running now.
    pub fn recent_picture(&self) -> Option<&Rc<LivePicture>> {
        self.picture().filter(|_| !self.is_lost && !self.is_dimmed)
    }

    /// Whether the picture is kept up to date. Otherwise its times stand still.
    pub fn is_followed(&self) -> bool {
        self.right_until.is_none()
    }

    /// Whether nothing newer has come for so long that the picture has to look like an old one, or that nothing is known
    /// has to be said.
    pub fn is_dimmed(&self) -> bool {
        self.is_dimmed
    }

    /// The moment that the picture is of, by which its times are counted.
    pub fn now(&self) -> Timestamp {
        self.right_until.unwrap_or_else(|| self.present())
    }

    /// Changes whenever the picture has begun anew. What happened between the two pictures has no known time.
    pub fn subscriptions_begun(&self) -> usize {
        self.subscriptions_begun
    }

    fn present(&self) -> Timestamp {
        (self.instant)().as_millisecond()
    }

    /// Follows the sessions for a view, whenever its place can be seen and for as long as the view exists.
    pub fn follow_for<V: 'static>(&mut self, view: &Entity<V>, place: Place, cx: &mut Context<Self>) {
        let id = view.entity_id();
        let release = cx.observe_release(view, move |running, _, cx| {
            running.viewers.retain(|viewer| viewer.id != id);
            running.look(cx);
        });
        self.viewers.push(Viewer {
            id,
            place,
            _release: release,
        });
        self.look(cx);
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown.read(cx);
        if !self.viewers.iter().any(|viewer| shown.shows(viewer.place, cx)) {
            self.stop_following();
            // Nobody has waited for it yet when it is seen again.
            self.dimming = None;
            self.is_dimmed = false;
        } else if self.following.is_none() {
            self.dim_after_a_moment(cx);
            let Some(link) = self.connection.read(cx).link().cloned() else {
                return;
            };
            self.following = Some(cx.spawn(async move |running, cx| {
                let mut pause = Pause::default();
                loop {
                    let mut updates = link.live();
                    let mut is_first = true;
                    while let Some(Ok(update)) = updates.next().await {
                        let applied = running.update(cx, |running, cx| running.apply(update, is_first, cx));
                        if applied.is_err() {
                            return;
                        }
                        is_first = false;
                        pause = Pause::default();
                    }
                    // The connection can still be there, and otherwise ends this task.
                    let ended = running.update(cx, |running, cx| {
                        running.stand_still();
                        running.dim_after_a_moment(cx);
                        cx.notify();
                    });
                    if ended.is_err() {
                        return;
                    }
                    cx.background_executor().timer(pause.next()).await;
                }
            }));
        }
    }

    fn apply(&mut self, update: LiveUpdate, is_first: bool, cx: &mut Context<Self>) {
        self.dimming = None;
        self.is_lost = false;
        self.is_dimmed = false;
        self.right_until = None;
        let picture = Rc::make_mut(self.picture.get_or_insert_default());
        if is_first {
            *picture = LivePicture::default();
            self.subscriptions_begun += 1;
        }
        picture.apply(update);
        cx.notify();
    }

    fn stop_following(&mut self) {
        self.following = None;
        self.stand_still();
    }

    fn stand_still(&mut self) {
        if self.picture.is_some() && self.right_until.is_none() {
            self.right_until = Some(self.present());
        }
    }

    fn dim_after_a_moment(&mut self, cx: &mut Context<Self>) {
        if self.is_dimmed || self.dimming.is_some() {
            return;
        }
        let moment = cx.background_executor().timer(MOMENT);
        self.dimming = Some(cx.spawn(async move |running, cx| {
            moment.await;
            let _ = running.update(cx, |running, cx| {
                running.dimming = None;
                running.is_dimmed = true;
                cx.notify();
            });
        }));
    }
}
