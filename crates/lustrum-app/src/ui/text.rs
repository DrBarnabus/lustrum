use std::{
    borrow::Cow,
    sync::{Arc, LazyLock},
};

use gpui_kit::{App, FontFeatures, FontWeight, SharedString, Styled, px};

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
            tracing::error!("could not load the font {FONT}, so the system's is used: {error}");
            None
        }
    }
}

/// The sizes of text by what they are for. Whatever sets none has [`TextStyles::body`].
pub trait TextStyles: Styled {
    /// The cost on the Overview.
    #[expect(dead_code)]
    fn main_headline(self) -> Self {
        self.text_size(px(36.)).line_height(px(42.)).strong()
    }

    /// The other headline numbers on the Overview.
    #[expect(dead_code)]
    fn headline(self) -> Self {
        self.text_size(px(22.)).line_height(px(42.)).strong()
    }

    /// The headline numbers of a session.
    #[expect(dead_code)]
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
    #[expect(dead_code)]
    fn axis(self) -> Self {
        self.text_size(px(11.)).line_height(px(14.))
    }

    fn strong(self) -> Self {
        self.font_weight(FontWeight::SEMIBOLD)
    }

    /// Digits of equal width, for numbers in a column or that change in place. Only for numbers, because it also widens
    /// hyphens.
    #[expect(dead_code)]
    fn tabular_figures(self) -> Self {
        self.font_features(TABULAR_FIGURES.clone())
    }

    /// Tells 1, l and I apart. Only for the names of branches and models.
    #[expect(dead_code)]
    fn distinct_letters(self) -> Self {
        self.font_features(DISTINCT_LETTERS.clone())
    }
}

impl<E: Styled> TextStyles for E {}
