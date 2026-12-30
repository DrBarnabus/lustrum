use gpui_kit::{App, ElementId, IntoElement, Pixels, SharedString, Styled, px};
use lustrum_model::SessionKey;

use super::board::State;
use crate::ui::{ActiveColours, Icon};

pub const SIGN: Pixels = px(16.);

pub fn sign(state: State, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let icon = match state {
        State::Waiting => Icon::Waiting,
        State::Busy => Icon::Busy,
        State::Background => Icon::Background,
        State::Idle => Icon::Idle,
        State::NotKnown => Icon::NotKnown,
    };
    let colour = if state == State::Waiting {
        colours.attention_icon
    } else {
        colours.quiet_text
    };
    icon.with_size(SIGN).flex_none().text_color(colour)
}

/// What a session is, whatever its state and its title are.
pub fn id_of(session: &SessionKey) -> ElementId {
    SharedString::from(format!("{} {}", session.agent_type, session.id)).into()
}
