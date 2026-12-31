use std::{sync::Arc, time::Duration};

use gpui_kit::{App, AppContext, Context, Subscription, Task, Window};

use super::{
    memory::{Memory, Seen},
    place::Place,
};
use crate::data::Keeper;

/// How long a new window has for getting where the system wants it. A person takes longer to begin to move it.
const OPENING: Duration = Duration::from_millis(500);
/// How long a window stays as it is before that is written.
const REST: Duration = Duration::from_millis(500);

/// Keeps the place of a window for the next start.
pub struct Follower {
    memory: Memory,
    keeper: Arc<Keeper<Place>>,
    has_opened: bool,
    _opening: Task<()>,
    rest: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

impl Follower {
    /// It outlives the window, which has gone by the time that the app ends.
    pub fn follow(left: Option<Place>, keeper: Arc<Keeper<Place>>, window: &mut Window, cx: &mut App) {
        let follower = cx.new(|cx| Self::new(left, keeper, window, cx));
        cx.on_app_quit(move |cx| follower.read(cx).write_at_the_end()).detach();
    }

    fn new(left: Option<Place>, keeper: Arc<Keeper<Place>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let follower = cx.weak_entity();
        let subscriptions = [
            cx.observe_window_bounds(window, Self::changed),
            cx.observe_window_visibility(window, |follower, _, window, cx| follower.changed(window, cx)),
            window.observe_window_display(move |window, cx| {
                let _ = follower.update(cx, |follower, cx| follower.changed(window, cx));
            }),
        ];
        Self {
            memory: Memory::new(left),
            keeper,
            has_opened: false,
            _opening: cx.spawn_in(window, async move |follower, cx| {
                cx.background_executor().timer(OPENING).await;
                let _ = follower.update_in(cx, |follower, window, cx| {
                    follower.has_opened = true;
                    follower.changed(window, cx);
                });
            }),
            rest: None,
            _subscriptions: subscriptions,
        }
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_opened {
            return;
        }
        self.look(window, cx);
        self.rest = Some(cx.spawn_in(window, async move |follower, cx| {
            cx.background_executor().timer(REST).await;
            let _ = follower.update_in(cx, |follower, window, cx| {
                follower.look(window, cx);
                if let Some(place) = follower.memory.rest() {
                    let keeper = follower.keeper.clone();
                    keeper.keep(place);
                    cx.background_executor().spawn(async move { keeper.write() }).detach();
                }
            });
        }));
    }

    fn look(&mut self, window: &Window, cx: &App) {
        if let Some(seen) = Seen::now(window, cx) {
            self.memory.look(seen);
        }
    }

    /// Also writes what is in the file already, because another window can have written it since, and the last one to close
    /// wins.
    fn write_at_the_end(&self) -> impl Future<Output = ()> + use<> {
        if let Some(place) = self.memory.last() {
            self.keeper.keep(place.clone());
        }
        self.keeper.write_at_the_end()
    }
}
