//! Draws the app in a window that never shows, and takes pictures of it as GPUI Kit's driver is told to on standard
//! input. With `timeline`, `timeline-running`, `timeline-large` or `timeline-largest` as its argument, it draws only the
//! timeline of a made-up session.
//!
//! Otherwise, a made-up service answers. `session` begins on the page of a session, and `importing`, `unwell`, `away` and
//! `updated` are states of the service. With `own`, it is the real one of the folder in `LUSTRUM_HOME`, which has to be
//! set, and `lustrumd` has to be beside this program.
//!
//! ```sh
//! printf 'resize 1360 960\nappearance dark\nkey tab\nscreenshot target/dark.png\n' \
//!     | GPUI_KIT_DRIVER=stdin cargo run -p lustrum-app --example pictures
//! ```

mod made_up;
mod made_up_service;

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
    data::Data,
    init,
    timeline::{ModelColours, Timeline, with_keys_of},
    window,
};
use lustrum_model::{SessionDetail, SessionKey, Timestamp};

const NAVIGATION_WIDTH: f32 = 168.;

fn main() {
    let arguments: Vec<_> = env::args().skip(1).collect();
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        init(cx);
        let options = WindowOptions {
            show: false,
            focus: false,
            ..window::options(cx)
        };
        match arguments.first().map_or("", String::as_str) {
            "timeline" => open_timeline(options, made_up::afternoon(), None, cx),
            "timeline-running" => {
                let (session, now) = made_up::running();
                open_timeline(options, session, Some(now), cx);
            }
            "timeline-large" => open_timeline(options, made_up::many_subagents(), None, cx),
            "timeline-largest" => open_timeline(options, made_up::largest(), None, cx),
            _ => open_app(options, &arguments, cx),
        }
    });
}

fn open_app(options: WindowOptions, arguments: &[String], cx: &mut App) {
    let begins_on_session = arguments.iter().any(|argument| argument == "session");
    let data = Data::new(made_up_service::surroundings(arguments), cx);
    let opening = window::open(options, data.clone(), || {}, cx);
    cx.spawn(async move |cx| {
        if opening.await.is_err() {
            return;
        }
        // Otherwise, nothing would be asked for a window that never shows.
        data.shown.update(cx, |shown, cx| shown.set_window_visible(true, cx));
        if begins_on_session {
            let session = SessionKey {
                agent_type: "claude-code".to_owned(),
                id: "made-up".to_owned(),
            };
            data.navigation
                .update(cx, |navigation, cx| navigation.open_session(session, cx));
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
