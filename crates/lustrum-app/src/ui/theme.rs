use std::rc::Rc;

use gpui_kit::{
    App, Hsla, SharedString, Subscription, Window,
    component::{Colorize, Theme, ThemeConfig, ThemeConfigColors, ThemeMode},
    transparent_black,
};
use serde_json::json;

use super::{
    colours::{Colours, DARK, LIGHT},
    size, text,
};

/// Gives GPUI Kit's own components the app's colours and font.
pub fn init(cx: &mut App) {
    let font = text::load_font(cx);
    Theme::update(cx, |theme| {
        theme.light_theme = Rc::new(theme_of(ThemeMode::Light, &LIGHT, font.clone()));
        theme.dark_theme = Rc::new(theme_of(ThemeMode::Dark, &DARK, font));
    });
    Theme::change(cx.window_appearance(), None, cx);
}

/// Changes between light and dark whenever the system does, for as long as the subscription is kept.
pub fn follow_system(window: &mut Window, cx: &mut App) -> Subscription {
    Theme::sync_system_appearance(Some(window), cx);
    window.observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx))
}

fn theme_of(mode: ThemeMode, colours: &Colours, font: Option<SharedString>) -> ThemeConfig {
    let mut theme = ThemeConfig::default();
    theme.name = "Lustrum".into();
    theme.mode = mode;
    theme.font_family = font;
    theme.radius = Some(size::CONTROL_RADIUS.as_f32() as usize);
    theme.colors = components_colours(colours);
    theme
}

/// GPUI Kit derives those that aren't set from these.
fn components_colours(colours: &Colours) -> ThemeConfigColors {
    let [blue, orange, teal, ochre, violet, ..] = colours.data;
    let mut theme = colours_with_blue(colours.accent);
    for (field, colour) in [
        (&mut theme.background, colours.page),
        (&mut theme.foreground, colours.text),
        (&mut theme.border, colours.hairline),
        (&mut theme.input, colours.strong_line),
        (&mut theme.ring, colours.accent),
        (&mut theme.primary, colours.accent),
        (&mut theme.primary_foreground, colours.on_colour),
        (&mut theme.secondary, colours.track),
        (&mut theme.secondary_hover, colours.hover),
        (&mut theme.secondary_active, colours.track),
        (&mut theme.muted, colours.track),
        (&mut theme.muted_foreground, colours.quiet_text),
        (&mut theme.accent, colours.accent_tint),
        (&mut theme.accent_foreground, colours.text),
        (&mut theme.button_hover, colours.hover),
        (&mut theme.button_active, colours.track),
        (&mut theme.popover, colours.pop_up),
        (&mut theme.danger, colours.failure_mark),
        (&mut theme.warning, colours.attention_icon),
        (&mut theme.success, colours.better),
        (&mut theme.info, colours.slate),
        (&mut theme.link, colours.text),
        (&mut theme.link_hover, colours.quiet_text),
        (&mut theme.list_hover, colours.hover),
        (&mut theme.list_active, colours.accent_tint),
        (&mut theme.list_active_border, transparent_black()),
        (&mut theme.list_highlight_foreground, colours.text),
        (&mut theme.scrollbar, transparent_black()),
        (&mut theme.scrollbar_thumb, colours.strong_line),
        (&mut theme.scrollbar_thumb_hover, colours.quiet_text),
        (&mut theme.sidebar, colours.frame),
        (&mut theme.caret, colours.text),
        (&mut theme.selection, colours.slate.opacity(0.3)),
        (&mut theme.progress_bar, colours.slate),
        (&mut theme.slider_bar, colours.slate),
        (&mut theme.drag_border, colours.strong_line),
        (&mut theme.drop_target, colours.hover),
        (&mut theme.switch, colours.strong_line),
        (&mut theme.title_bar, colours.frame),
        (&mut theme.chart_1, blue),
        (&mut theme.chart_2, orange),
        (&mut theme.chart_3, teal),
        (&mut theme.chart_4, ochre),
        (&mut theme.chart_5, violet),
        (&mut theme.chart_grid, colours.hairline),
    ] {
        *field = Some(written(colour));
    }
    theme
}

/// GPUI Kit's labels highlight with it. Its field is private, so it can only be set by its name in a file.
fn colours_with_blue(blue: Hsla) -> ThemeConfigColors {
    serde_json::from_value(json!({ "base.blue": blue.to_hex() })).unwrap_or_default()
}

fn written(colour: Hsla) -> SharedString {
    colour.to_hex().into()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        AppContext, Context, IntoElement, Render, TestAppContext, WindowOptions, component::ActiveTheme, div,
    };

    use super::*;

    struct Follower {
        _subscription: Subscription,
    }

    impl Render for Follower {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn components_have_exactly_the_colours_of_the_app(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            for (mode, colours) in [(ThemeMode::Light, &LIGHT), (ThemeMode::Dark, &DARK)] {
                Theme::change(mode, None, cx);
                let theme = cx.theme();
                assert_eq!(theme.background, colours.page);
                assert_eq!(theme.foreground, colours.text);
                assert_eq!(theme.muted_foreground, colours.quiet_text);
                assert_eq!(theme.title_bar, colours.frame);
                assert_eq!(theme.popover, colours.pop_up);
                assert_eq!(theme.border, colours.hairline);
                assert_eq!(theme.primary, colours.accent);
                assert_eq!(theme.danger, colours.failure_mark);
                assert_eq!(theme.ring, colours.accent);
                assert_eq!(theme.blue, colours.accent);
                assert_eq!(theme.scrollbar, transparent_black());
                assert_eq!(theme.radius, size::CONTROL_RADIUS);
            }
        });
    }

    #[gpui_kit::test]
    fn light_and_dark_are_both_in_the_font_of_the_app(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, None, cx);
                assert_eq!(cx.theme().font_family, "Inter");
            }
        });
    }

    /// A window is told of the system's appearance once it is open, as it is later whenever that changes.
    #[gpui_kit::test]
    async fn the_theme_follows_what_a_window_is_told(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let subscription = follow_system(window, cx);
                Theme::change(ThemeMode::Dark, None, cx);
                cx.new(|_| Follower {
                    _subscription: subscription,
                })
            })
        });
        opening.await.expect("the window opens");
        cx.run_until_parked();

        assert!(!cx.update(|cx| cx.theme().is_dark()));
    }
}
