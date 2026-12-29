//! Draws the app in a window that never shows, and takes pictures of it as GPUI Kit's driver is told to on standard
//! input. With `session` as its argument, it begins on the page of a session.
//!
//! ```sh
//! printf 'resize 1360 960\nappearance dark\nkey tab\nscreenshot target/dark.png\n' \
//!     | GPUI_KIT_DRIVER=stdin cargo run -p lustrum-app --example pictures
//! ```

use std::env;

use gpui_kit::{WindowOptions, assets::Assets};
use lustrum_app::{init, window};
use lustrum_model::SessionKey;

fn main() {
    let begins_on_session = env::args().any(|argument| argument == "session");
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        init(cx);
        let options = WindowOptions {
            show: false,
            focus: false,
            ..window::options(cx)
        };
        let opening = window::open(options, || {}, cx);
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
    });
}
