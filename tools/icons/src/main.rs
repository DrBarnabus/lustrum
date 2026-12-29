//! Makes the icon files that Windows and macOS need from the drawings of the logo.

#[cfg(test)]
mod tests;

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
};

use icns::{IconFamily, IconType, PixelFormat};
use ico::{IconDir, IconDirEntry, IconImage, ResourceType};
use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{self, Options, Tree},
};

const LOGO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/lustrum-app/icons/logo");
const WINDOWS_FILE: &str = "lustrum.ico";
const MACOS_FILE: &str = "lustrum.icns";

/// The sizes that Windows asks for at each scaling of the display, and the drawing for each.
const WINDOWS_ICONS: [(u32, &str); 8] = [
    (16, "tile-16.svg"),
    (20, "tile-20.svg"),
    (24, "tile-24.svg"),
    (32, "tile-32.svg"),
    (40, "tile-40.svg"),
    (48, "tile-48.svg"),
    (64, "tile-64.svg"),
    (256, "tile-64.svg"),
];

const MACOS_DRAWING: &str = "tile-macos.svg";
/// The two smallest aren't PNGs, which macOS only shows properly in a file of its own, and not as the icon of an app.
const MACOS_ICONS: [IconType; 10] = [
    IconType::RGB24_16x16,
    IconType::RGBA32_16x16_2x,
    IconType::RGB24_32x32,
    IconType::RGBA32_32x32_2x,
    IconType::RGBA32_128x128,
    IconType::RGBA32_128x128_2x,
    IconType::RGBA32_256x256,
    IconType::RGBA32_256x256_2x,
    IconType::RGBA32_512x512,
    IconType::RGBA32_512x512_2x,
];

#[derive(Debug, thiserror::Error)]
enum IconError {
    #[error("{}: {error}", file.display())]
    File {
        file: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("{name} can't be drawn: {error}")]
    Drawing {
        name: &'static str,
        #[source]
        error: usvg::Error,
    },
    #[error("an icon can't have a size of {0}")]
    Size(u32),
    #[error("an icon can't be encoded: {0}")]
    Encoding(#[from] io::Error),
}

fn main() -> ExitCode {
    match write_icons(Path::new(LOGO)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn write_icons(logo: &Path) -> Result<(), IconError> {
    for (name, content) in [(WINDOWS_FILE, windows_icon(logo)?), (MACOS_FILE, macos_icon(logo)?)] {
        let file = logo.join(name);
        fs::write(&file, content).map_err(|error| IconError::File { file, error })?;
    }
    Ok(())
}

fn windows_icon(logo: &Path) -> Result<Vec<u8>, IconError> {
    let mut icon = IconDir::new(ResourceType::Icon);
    for (size, drawing) in WINDOWS_ICONS {
        let image = IconImage::from_rgba_data(size, size, draw(logo, drawing, size)?);
        // Some programs can't read smaller ones that are compressed.
        let is_compressed = size == 256;
        icon.add_entry(if is_compressed {
            IconDirEntry::encode_as_png(&image)?
        } else {
            IconDirEntry::encode_as_bmp(&image)?
        });
    }
    let mut content = Vec::new();
    icon.write(&mut content)?;
    Ok(content)
}

fn macos_icon(logo: &Path) -> Result<Vec<u8>, IconError> {
    let mut icon = IconFamily::new();
    for kind in MACOS_ICONS {
        let size = kind.pixel_width();
        let pixels = draw(logo, MACOS_DRAWING, size)?;
        let image = icns::Image::from_data(PixelFormat::RGBA, size, size, pixels)?;
        icon.add_icon_with_type(&image, kind)?;
    }
    let mut content = Vec::new();
    icon.write(&mut content)?;
    Ok(content)
}

/// The colours of its pixels aren't multiplied by their opacity.
fn draw(logo: &Path, name: &'static str, size: u32) -> Result<Vec<u8>, IconError> {
    let file = logo.join(name);
    let drawing = fs::read(&file).map_err(|error| IconError::File { file, error })?;
    let tree = Tree::from_data(&drawing, &Options::default()).map_err(|error| IconError::Drawing { name, error })?;
    let mut pixels = Pixmap::new(size, size).ok_or(IconError::Size(size))?;
    #[expect(clippy::cast_precision_loss, reason = "no icon is that large")]
    let scale = size as f32 / tree.size().width();
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut pixels.as_mut());
    Ok(pixels.take_demultiplied())
}
