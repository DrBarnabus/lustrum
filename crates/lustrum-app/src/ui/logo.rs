use gpui_kit::{Styled, Window, component::Icon, px};

const SIZE: f32 = 16.;
/// Each is drawn for its number of physical pixels, so that its edges are sharp.
const DRAWINGS: [(f32, &[u8]); 7] = [
    (16., include_bytes!("../../icons/logo/mark-16.svg")),
    (20., include_bytes!("../../icons/logo/mark-20.svg")),
    (24., include_bytes!("../../icons/logo/mark-24.svg")),
    (32., include_bytes!("../../icons/logo/mark-32.svg")),
    (40., include_bytes!("../../icons/logo/mark-40.svg")),
    (48., include_bytes!("../../icons/logo/mark-48.svg")),
    (64., include_bytes!("../../icons/logo/mark-64.svg")),
];

/// The logo as a mark in the colour of the text around it.
pub fn logo(window: &Window) -> Icon {
    Icon::empty().data(drawing_for(window.scale_factor())).size(px(SIZE))
}

/// The smallest that has enough detail.
fn drawing_for(scale_factor: f32) -> &'static [u8] {
    let pixels = (SIZE * scale_factor).round();
    let [.., (_, largest)] = DRAWINGS;
    DRAWINGS
        .iter()
        .find(|(size, _)| *size >= pixels)
        .map_or(largest, |(_, drawing)| drawing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drawing_fits_the_scale_of_the_screen() {
        for (scale_factor, size) in [
            (1.0, 16),
            (1.25, 20),
            (1.5, 24),
            (1.75, 32),
            (2.0, 32),
            (3.0, 48),
            (5.0, 64),
        ] {
            let drawing = str::from_utf8(drawing_for(scale_factor)).unwrap();
            assert!(drawing.contains(&format!(r#"width="{size}""#)), "{scale_factor}");
        }
    }
}
