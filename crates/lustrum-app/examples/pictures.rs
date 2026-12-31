//! Draws the app in a window that never shows, and takes pictures of it as GPUI Kit's driver is told to on standard
//! input. With `timeline`, `timeline-running`, `timeline-large` or `timeline-largest` as its argument, it draws only the
//! timeline of a made-up session. With `charts-` and one of `by-model`, `by-project`, `many`, `year`, `hours`,
//! `without-prices`, `single-day` or `nothing`, it draws only the charts of the Overview, with made-up numbers. With
//! `trends` alone or with `-most`, `-hours`, `-extremes`, `-single-day` or `-nothing` after it, it draws only the trends
//! of Efficiency and Tools.
//!
//! Otherwise, a made-up service answers. `live`, `sessions`, `tools` and `efficiency` begin on these pages. `session`,
//! `session-large`, `session-unpriced` and `session-unknown` begin on the page of a session, and `importing`, `unwell`,
//! `away` and `updated` are states of the service. With `update`, it knows of a newer release. `many` gives it 20,000
//! sessions, `wide` gives them long numbers, and with `empty` nothing passes the filter. With `without-findings`,
//! nothing was inefficient, and with `many-compactions` there were more than one answer lists. Three sessions are
//! running, unless it is `nobody`, `one`, `one-waiting` or `nine`. After a second and a half, `goes-on` has the first
//! of them do more, `ends` ends it, and `lost` loses the connection. `filtered` begins with three projects chosen. The
//! menus of the filter bar and going to anything are opened by the driver, as in `click "label:Dates: Last 30 days"` or
//! `key ctrl-k` and `type tide`. With `own`, it is the real one of the folder in `LUSTRUM_HOME`, which has to be set,
//! and `lustrumd` has to be beside this program.
//!
//! What is copied or opened is only printed on standard error.
//!
//! ```sh
//! printf 'resize 1360 960\nappearance dark\nkey tab\nscreenshot target/dark.png\n' \
//!     | GPUI_KIT_DRIVER=stdin cargo run -p lustrum-app --example pictures
//! ```

mod made_up;
mod made_up_charts;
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
    navigation::Page as NavigationPage,
    timeline::{ModelColours, Timeline, with_keys_of},
    window,
};
use lustrum_model::{BucketSize, SessionDetail, Timestamp};
use made_up_charts::{
    Answer, ChartsPage,
    trends::{self, Trends, TrendsPage},
};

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
            "charts-by-model" => open_charts(options, made_up_charts::by_model(), cx),
            "charts-by-project" => open_charts(options, made_up_charts::by_project(), cx),
            "charts-many" => open_charts(options, made_up_charts::many_projects(40, 90, BucketSize::Day), cx),
            "charts-year" => open_charts(options, made_up_charts::many_projects(40, 365, BucketSize::Week), cx),
            "charts-hours" => open_charts(options, made_up_charts::hours(), cx),
            "charts-without-prices" => open_charts(options, made_up_charts::without_prices(), cx),
            "charts-single-day" => open_charts(options, made_up_charts::single_day(), cx),
            "charts-nothing" => open_charts(options, made_up_charts::nothing(), cx),
            "trends" => open_trends(options, trends::thirty_days(), cx),
            "trends-most" => open_trends(options, trends::most(), cx),
            "trends-hours" => open_trends(options, trends::of_two_days(), cx),
            "trends-extremes" => open_trends(options, trends::extremes(), cx),
            "trends-single-day" => open_trends(options, trends::single_day(), cx),
            "trends-nothing" => open_trends(options, trends::nothing(), cx),
            _ => open_app(options, &arguments, cx),
        }
    });
}

fn open_app(options: WindowOptions, arguments: &[String], cx: &mut App) {
    let begins_on = arguments.iter().find_map(|argument| match argument.as_str() {
        "session" => Some(made_up::afternoon_page()),
        "session-large" => Some(made_up::many_subagents_page()),
        "session-unpriced" => Some(made_up::unpriced_page()),
        "session-unknown" => Some(made_up::unknown_page()),
        _ => None,
    });
    let page = [
        ("live", NavigationPage::Live),
        ("sessions", NavigationPage::Sessions),
        ("tools", NavigationPage::Tools),
        ("efficiency", NavigationPage::Efficiency),
    ]
    .into_iter()
    .find_map(|(name, page)| arguments.iter().any(|argument| argument == name).then_some(page));
    let is_filtered = arguments.iter().any(|argument| argument == "filtered");
    let session = begins_on.clone().unwrap_or_else(made_up::afternoon_page);
    let data = Data::new(made_up_service::surroundings(arguments, Some(session)), cx);
    let opening = window::open(options, data.clone(), || {}, cx);
    cx.spawn(async move |cx| {
        if opening.await.is_err() {
            return;
        }
        // Otherwise, nothing would be asked for a window that never shows.
        data.shown.update(cx, |shown, cx| shown.set_window_visible(true, cx));
        if is_filtered {
            // What was chosen before the filter has read what was kept counts more.
            data.filter.update(cx, |filter, cx| {
                filter.change(|chosen| chosen.projects = made_up_service::chosen_projects(), cx);
            });
        }
        if let Some(page) = page {
            data.navigation
                .update(cx, |navigation, cx| navigation.open_page(page, cx));
        }
        if let Some(session) = begins_on {
            data.navigation.update(cx, |navigation, cx| {
                navigation.open_page(NavigationPage::Sessions, cx);
                navigation.open_session(session.summary.session.clone(), cx);
            });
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

fn open_trends(options: WindowOptions, trends: Trends, cx: &mut App) {
    gpui_kit::open_window(options, cx, move |window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
        window
            .observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx))
            .detach();
        cx.new(|cx| TrendsPage::new(&trends, cx))
    })
    .detach();
}

fn open_charts(options: WindowOptions, answer: Answer, cx: &mut App) {
    gpui_kit::open_window(options, cx, move |window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
        window
            .observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx))
            .detach();
        cx.new(|cx| ChartsPage::new(&answer, cx))
    })
    .detach();
}
