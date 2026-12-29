//! Draws the app in a window that never shows, and takes pictures of it as GPUI Kit's driver is told to on standard
//! input. With `session` as its argument, it begins on the page of a session. With `timeline`, `timeline-running`,
//! `timeline-large` or `timeline-largest`, it draws only the timeline of a made-up session.
//!
//! ```sh
//! printf 'resize 1360 960\nappearance dark\nkey tab\nscreenshot target/dark.png\n' \
//!     | GPUI_KIT_DRIVER=stdin cargo run -p lustrum-app --example pictures
//! ```

mod made_up;

use std::{env, rc::Rc, sync::Arc};

use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowOptions,
    assets::Assets,
    component::{ActiveTheme, Theme},
    div, px,
};
use jiff::tz::TimeZone;
use lustrum_app::{
    data::{Data, Surroundings},
    init,
    timeline::{ModelColours, Timeline, with_keys_of},
    window,
};
use lustrum_model::{SessionDetail, SessionKey, Timestamp};
use lustrum_protocol::ServiceError;

const NAVIGATION_WIDTH: f32 = 168.;

fn main() {
    let subject = env::args().nth(1).unwrap_or_default();
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        init(cx);
        let options = WindowOptions {
            show: false,
            focus: false,
            ..window::options(cx)
        };
        match subject.as_str() {
            "timeline" => open_timeline(options, made_up::afternoon(), None, cx),
            "timeline-running" => {
                let (session, now) = made_up::running();
                open_timeline(options, session, Some(now), cx);
            }
            "timeline-large" => open_timeline(options, made_up::many_subagents(), None, cx),
            "timeline-largest" => open_timeline(options, made_up::largest(), None, cx),
            _ => open_app(options, subject == "session", cx),
        }
    });
}

fn open_app(options: WindowOptions, begins_on_session: bool, cx: &mut App) {
    // It must not find the service of an installed copy.
    let surroundings = Surroundings {
        connector: Arc::new(|| Box::pin(async { Err(ServiceError::Unreachable) })),
        clock: Arc::new(|| jiff::Timestamp::UNIX_EPOCH.to_zoned_datetime(TimeZone::UTC)),
        state_folder: Arc::new(|| None),
    };
    let data = Data::new(surroundings, cx);
    let opening = window::open(options, data, || {}, cx);
    cx.spawn(async move |cx| {
        let Ok((_, frame)) = opening.await else { return };
        if begins_on_session {
            let session = SessionKey {
                agent_type: "claude-code".to_owned(),
                id: "made-up".to_owned(),
            };
            let navigation = frame.read_with(cx, |frame, _| frame.navigation().clone());
            navigation.update(cx, |navigation, cx| navigation.open_session(session, cx));
        }
    })
    .detach();
}

struct Page {
    timeline: Entity<Timeline>,
    _subscription: Subscription,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .id("page")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .p(px(24.))
            .pl(px(24. + NAVIGATION_WIDTH))
            .child(self.timeline.clone());
        with_keys_of(&self.timeline, page)
    }
}

fn open_timeline(options: WindowOptions, session: SessionDetail, now: Option<Timestamp>, cx: &mut App) {
    let model_colours: ModelColours = Rc::new(|model| match model {
        "claude-opus-5-6" => Some(4),
        "claude-sonnet-5-6" => Some(5),
        "claude-haiku-5-5" => Some(2),
        _ => None,
    });
    gpui_kit::open_window(options, cx, move |window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
        let subscription =
            window.observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx));
        let timeline = cx.new(|cx| Timeline::new(Arc::new(session), now, model_colours, TimeZone::UTC, cx));
        cx.new(|_| Page {
            timeline,
            _subscription: subscription,
        })
    })
    .detach();
}
