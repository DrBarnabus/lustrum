#[cfg(test)]
mod tests;

use futures_lite::StreamExt;
use gpui_kit::{Context, Entity, EntityId, Subscription, Task};
use lustrum_model::{LivePicture, LiveUpdate};

use super::{
    connection::{Connection, ConnectionEvent},
    panel::MOMENT,
    pause::Pause,
    shown::{Place, Shown},
};

/// The sessions that are running. The service only follows them while something that shows them can be seen.
pub struct RunningSessions {
    connection: Entity<Connection>,
    shown: Entity<Shown>,
    picture: Option<LivePicture>,
    viewers: Vec<Viewer>,
    following: Option<Task<()>>,
    /// While a picture from before is still there, until the first update of a new subscription.
    forgetting: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

struct Viewer {
    id: EntityId,
    place: Place,
    _release: Subscription,
}

impl RunningSessions {
    pub(super) fn new(connection: Entity<Connection>, shown: Entity<Shown>, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.subscribe(&connection, |running, _, event, cx| match event {
                ConnectionEvent::Connected { .. } => running.look(cx),
                ConnectionEvent::Lost => {
                    running.following = None;
                    running.forget(cx);
                }
                ConnectionEvent::Changed(_) => {}
            }),
            cx.observe(&shown, |running, _, cx| running.look(cx)),
        ];
        Self {
            connection,
            shown,
            picture: None,
            viewers: Vec::new(),
            following: None,
            forgetting: None,
            _subscriptions: subscriptions,
        }
    }

    /// `None` until it is known. One from before is only there for a moment once something shows it again.
    pub fn picture(&self) -> Option<&LivePicture> {
        self.picture.as_ref()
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
            self.following = None;
        } else if self.following.is_none()
            && let Some(link) = self.connection.read(cx).link()
        {
            let link = link.clone();
            self.forget_after_a_moment(cx);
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
                    if running.update(cx, Self::forget_after_a_moment).is_err() {
                        return;
                    }
                    cx.background_executor().timer(pause.next()).await;
                }
            }));
        }
    }

    fn apply(&mut self, update: LiveUpdate, is_first: bool, cx: &mut Context<Self>) {
        self.forgetting = None;
        let picture = self.picture.get_or_insert_default();
        if is_first {
            *picture = LivePicture::default();
        }
        picture.apply(update);
        cx.notify();
    }

    fn forget_after_a_moment(&mut self, cx: &mut Context<Self>) {
        if self.picture.is_none() || self.forgetting.is_some() {
            return;
        }
        let moment = cx.background_executor().timer(MOMENT);
        self.forgetting = Some(cx.spawn(async move |running, cx| {
            moment.await;
            let _ = running.update(cx, Self::forget);
        }));
    }

    fn forget(&mut self, cx: &mut Context<Self>) {
        self.forgetting = None;
        self.picture = None;
        cx.notify();
    }
}
