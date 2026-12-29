use std::{fs::File, io::BufReader};

use super::*;

/// Processors round differently.
const TOLERANCE: u8 = 2;

#[track_caller]
fn assert_looks_like(found: &[u8], expected: &[u8], what: &str) {
    assert_eq!(found.len(), expected.len(), "{what}");
    let differs = |(found, expected): (&u8, &u8)| found.abs_diff(*expected) > TOLERANCE;
    assert!(
        !found.iter().zip(expected).any(differs),
        "{what} isn't like its drawing any more. Run 'just icons'."
    );
}

fn open(name: &str) -> BufReader<File> {
    BufReader::new(File::open(Path::new(LOGO).join(name)).unwrap())
}

#[test]
fn the_icon_of_windows_is_like_the_drawings() {
    let icon = IconDir::read(open(WINDOWS_FILE)).unwrap();
    assert_eq!(icon.entries().len(), WINDOWS_ICONS.len());
    for (entry, (size, drawing)) in icon.entries().iter().zip(WINDOWS_ICONS) {
        assert_eq!((entry.width(), entry.height()), (size, size));
        let expected = draw(Path::new(LOGO), drawing, size).unwrap();
        assert_looks_like(entry.decode().unwrap().rgba_data(), &expected, &format!("{size} px"));
    }
}

#[test]
fn the_icon_of_macos_is_like_the_drawing() {
    let icon = IconFamily::read(open(MACOS_FILE)).unwrap();
    assert_eq!(icon.available_icons().len(), MACOS_ICONS.len());
    for kind in MACOS_ICONS {
        let image = icon.get_icon_with_type(kind).unwrap().convert_to(PixelFormat::RGBA);
        let expected = draw(Path::new(LOGO), MACOS_DRAWING, kind.pixel_width()).unwrap();
        assert_looks_like(image.data(), &expected, &format!("{kind:?}"));
    }
}
