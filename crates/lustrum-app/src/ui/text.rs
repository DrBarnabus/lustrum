use std::sync::{Arc, LazyLock};

use gpui_kit::{FontFeatures, FontWeight, Styled, px};

/// The app's font, or `None` for the system's.
pub const FONT: Option<&str> = None;

static TABULAR_FIGURES: LazyLock<FontFeatures> = LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".to_owned(), 1)])));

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

    /// Digits of equal width, for numbers in a column or that change in place.
    #[expect(dead_code)]
    fn tabular_figures(self) -> Self {
        self.font_features(TABULAR_FIGURES.clone())
    }
}

impl<E: Styled> TextStyles for E {}
