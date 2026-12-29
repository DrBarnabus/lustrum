use std::sync::LazyLock;

use gpui_kit::{App, Hsla, component::ActiveTheme, rgb};

/// Every colour of the app. Hue says which model or project something belongs to, slate says how much there is of it, and
/// the accent only marks where you are.
#[derive(Debug)]
pub struct Colours {
    /// The title bar, the navigation and the line of running sessions.
    pub frame: Hsla,
    pub page: Hsla,
    pub pop_up: Hsla,
    pub hover: Hsla,
    /// The active half of a switch.
    #[cfg_attr(not(test), expect(dead_code))]
    pub switch_active: Hsla,
    /// Behind a switch, or behind the whole session.
    pub track: Hsla,
    /// Between rows and panels, and the grid of a chart.
    pub hairline: Hsla,
    /// Around chips, and the base line of a chart.
    pub strong_line: Hsla,
    pub text: Hsla,
    pub quiet_text: Hsla,
    /// The focus ring, a ticked box, the icon of the current page and the ring around what is selected in the timeline.
    pub accent: Hsla,
    /// Lies over the surface below: behind the current page, a selected row and the row that the arrow keys are at.
    pub accent_tint: Hsla,
    /// Text and marks on the accent, on a failure or on a colour of data.
    pub on_colour: Hsla,
    pub failure_mark: Hsla,
    #[expect(dead_code)]
    pub failure_text: Hsla,
    pub attention_icon: Hsla,
    #[expect(dead_code)]
    pub attention_text: Hsla,
    /// The arrow of a change for the better. One for the worse has the colour of an attention icon.
    pub better: Hsla,
    /// For models or projects, in the order in which they are first seen. Stacks keep this order, because neighbours in
    /// it can be told apart by people who are colour blind.
    pub data: [Hsla; 7],
    /// Every model or project after the seventh.
    #[expect(dead_code)]
    pub others: Hsla,
    /// Bars and lines of only one kind.
    pub slate: Hsla,
    /// From none to most.
    #[expect(dead_code)]
    pub heatmap: [Hsla; 6],
}

pub static LIGHT: LazyLock<Colours> = LazyLock::new(|| Colours {
    frame: hex(0xf4f5f7),
    page: hex(0xffffff),
    pop_up: hex(0xffffff),
    hover: hex(0xeff1f4),
    switch_active: hex(0xffffff),
    track: hex(0xeceef2),
    hairline: hex(0xe3e6eb),
    strong_line: hex(0xc5cad3),
    text: hex(0x16181d),
    quiet_text: hex(0x5b616e),
    accent: hex(0x7d1d53),
    accent_tint: hex(0x7d1d53).opacity(0.11),
    on_colour: hex(0xffffff),
    failure_mark: hex(0xc92a2a),
    failure_text: hex(0xc42626),
    attention_icon: hex(0xb86e00),
    attention_text: hex(0x8a5600),
    better: hex(0x006c3a),
    data: [0x2b6fd6, 0xdf6f22, 0x0f9d8a, 0xc08400, 0x7656d6, 0x3f8f2f, 0xd8609a].map(hex),
    others: hex(0xa3abba),
    slate: hex(0x6b7a94),
    heatmap: [0xf1f3f6, 0xdbe1ea, 0xb9c4d5, 0x8e9cb5, 0x5f7090, 0x36455f].map(hex),
});

pub static DARK: LazyLock<Colours> = LazyLock::new(|| Colours {
    frame: hex(0x15171b),
    page: hex(0x1b1d22),
    pop_up: hex(0x25282f),
    hover: hex(0x23262c),
    switch_active: hex(0x3a404b),
    track: hex(0x282c33),
    hairline: hex(0x2d3138),
    strong_line: hex(0x4a505b),
    text: hex(0xe8eaee),
    quiet_text: hex(0xa0a6b2),
    accent: hex(0xf4a9c8),
    accent_tint: hex(0xf4a9c8).opacity(0.16),
    on_colour: hex(0x14161a),
    failure_mark: hex(0xf0605c),
    failure_text: hex(0xf58a86),
    attention_icon: hex(0xe5a93c),
    attention_text: hex(0xe5a93c),
    better: hex(0x6fd49a),
    data: [0x4a8df0, 0xde7430, 0x1fa593, 0xc08c1a, 0x9480ea, 0x58a647, 0xd9669e].map(hex),
    others: hex(0x6c7482),
    slate: hex(0x8393ad),
    heatmap: [0x22252b, 0x303846, 0x455369, 0x62748f, 0x8a9db9, 0xbccadf].map(hex),
});

fn hex(colour: u32) -> Hsla {
    rgb(colour).into()
}

pub trait ActiveColours {
    /// Those of light or dark, whichever the app is in.
    fn colours(&self) -> &'static Colours;
}

impl ActiveColours for App {
    fn colours(&self) -> &'static Colours {
        if self.theme().is_dark() { &DARK } else { &LIGHT }
    }
}
