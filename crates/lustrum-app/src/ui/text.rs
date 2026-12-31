use std::{
    borrow::Cow,
    sync::{Arc, LazyLock},
};

use gpui_kit::{App, FontFeatures, FontWeight, Pixels, SharedString, Styled, TextRun, Window, px, transparent_black};

const FONT: &str = "Inter";
/// In the weights that [`TextStyles`] uses.
const FONT_FILES: [&[u8]; 2] = [
    include_bytes!("../../fonts/inter/Inter-Regular.ttf"),
    include_bytes!("../../fonts/inter/Inter-SemiBold.ttf"),
];

static TABULAR_FIGURES: LazyLock<FontFeatures> = LazyLock::new(|| feature("tnum"));
static DISTINCT_LETTERS: LazyLock<FontFeatures> = LazyLock::new(|| feature("ss04"));

fn feature(name: &str) -> FontFeatures {
    FontFeatures(Arc::new(vec![(name.to_owned(), 1)]))
}

/// Returns the app's font, or `None` if only the system's can be used.
pub fn load_font(cx: &App) -> Option<SharedString> {
    match cx.text_system().add_fonts(FONT_FILES.map(Cow::Borrowed).to_vec()) {
        Ok(()) => Some(FONT.into()),
        Err(error) => {
            tracing::error!("could not load the font {FONT}, so the system's is used");
            tracing::debug!("could not load the font {FONT}: {error}");
            None
        }
    }
}

/// The sizes of text by what they are for. Whatever sets none has [`TextStyles::body`].
pub trait TextStyles: Styled {
    /// The cost on the Overview.
    fn main_headline(self) -> Self {
        self.text_size(px(36.)).line_height(px(42.)).strong()
    }

    /// The other headline numbers on the Overview.
    fn headline(self) -> Self {
        self.text_size(px(22.)).line_height(px(42.)).strong()
    }

    /// The headline numbers of a session.
    fn session_headline(self) -> Self {
        self.text_size(px(20.)).line_height(px(28.)).strong()
    }

    fn body(self) -> Self {
        self.text_size(px(13.)).line_height(px(18.))
    }

    /// Labels, column heads and second lines.
    fn label(self) -> Self {
        self.text_size(px(12.)).line_height(px(16.))
    }

    /// The axes of a chart.
    fn axis(self) -> Self {
        self.text_size(px(11.)).line_height(px(14.))
    }

    fn strong(self) -> Self {
        self.font_weight(FontWeight::SEMIBOLD)
    }

    /// Digits of equal width, for numbers in a column or that change in place. Only for numbers, because it also widens
    /// hyphens.
    fn tabular_figures(self) -> Self {
        self.font_features(TABULAR_FIGURES.clone())
    }

    /// Tells 1, l and I apart. Only for the names of branches and models.
    fn distinct_letters(self) -> Self {
        self.font_features(DISTINCT_LETTERS.clone())
    }
}

impl<E: Styled> TextStyles for E {}

/// How wide a line in [`TextStyles::body`] is, in the font of what is being drawn.
pub fn width_of_body(text: &str, is_strong: bool, window: &Window) -> Pixels {
    let mut font = window.text_style().font();
    if is_strong {
        font.weight = FontWeight::SEMIBOLD;
    }
    let run = TextRun {
        len: text.len(),
        font,
        color: transparent_black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = SharedString::from(text.to_owned());
    window.text_system().shape_line(text, px(13.), &[run], None).width()
}
