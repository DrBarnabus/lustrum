//! Makes the pictures of the desktop app in the documentation, in light and dark, from made-up answers and in a window
//! that never shows.

#[cfg(test)]
mod tests;

use std::{
    env, fs, io,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use oxipng::{Options, PngError, StripChunks};
use tempfile::TempDir;

const CHECKOUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const FOLDER: &str = "docs/pictures";
const APPEARANCES: [&str; 2] = ["light", "dark"];

struct Page {
    /// As the example `pictures` calls it.
    name: &'static str,
    height: u32,
}

const PAGES: [Page; 5] = [
    Page {
        name: "overview",
        height: 960,
    },
    Page {
        name: "live",
        height: 760,
    },
    Page {
        name: "session",
        height: 960,
    },
    Page {
        name: "tools",
        height: 760,
    },
    Page {
        name: "efficiency",
        height: 760,
    },
];

#[derive(Debug, thiserror::Error)]
enum PictureError {
    #[error("{}: {error}", file.display())]
    File {
        file: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("a temporary folder can't be made: {0}")]
    Scratch(#[source] io::Error),
    #[error("the example `pictures` can't be run: {0}")]
    Run(#[source] io::Error),
    #[error("the example `pictures` couldn't draw {page}: {answer}")]
    Drawing { page: &'static str, answer: String },
    #[error("{name} can't be made smaller: {error}")]
    Shrinking {
        name: String,
        #[source]
        error: PngError,
    },
}

fn main() -> ExitCode {
    match write_pictures() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn write_pictures() -> Result<(), PictureError> {
    let scratch = tempfile::tempdir().map_err(PictureError::Scratch)?;
    for page in &PAGES {
        draw(page, &scratch)?;
        for appearance in APPEARANCES {
            let name = file_name(page, appearance);
            let small = shrink(&scratch.path().join(&name), &name)?;
            let file = Path::new(CHECKOUT).join(FOLDER).join(&name);
            fs::write(&file, &small).map_err(|error| PictureError::File { file, error })?;
            println!("{FOLDER}/{name}: {} KB", small.len() / 1000);
        }
    }
    Ok(())
}

fn file_name(page: &Page, appearance: &str) -> String {
    format!("{}-{appearance}.png", page.name)
}

fn draw(page: &Page, scratch: &TempDir) -> Result<(), PictureError> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut example = Command::new(cargo)
        .args(["run", "--locked", "--quiet", "--package", "lustrum-app"])
        .args(["--example", "pictures", "--", page.name])
        .current_dir(CHECKOUT)
        .env("GPUI_KIT_DRIVER", "stdin")
        // Nothing there may ever come from an installed copy.
        .env("LUSTRUM_HOME", scratch.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(PictureError::Run)?;
    if let Some(mut input) = example.stdin.take() {
        input
            .write_all(commands(page, scratch.path()).as_bytes())
            .map_err(PictureError::Run)?;
    }
    let output = example.wait_with_output().map_err(PictureError::Run)?;
    let answer = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || answer.contains(r#""ok":false"#) {
        return Err(PictureError::Drawing {
            page: page.name,
            answer: answer.into_owned(),
        });
    }
    Ok(())
}

fn commands(page: &Page, folder: &Path) -> String {
    let mut commands = format!("resize 1360 {}\n", page.height);
    for appearance in APPEARANCES {
        let file = folder.join(file_name(page, appearance));
        commands += &format!("appearance {appearance}\nscreenshot {}\n", file.display());
    }
    commands + "quit\n"
}

fn shrink(file: &Path, name: &str) -> Result<Vec<u8>, PictureError> {
    let picture = fs::read(file).map_err(|error| PictureError::File {
        file: file.to_owned(),
        error,
    })?;
    let options = Options {
        strip: StripChunks::All,
        ..Options::from_preset(4)
    };
    oxipng::optimize_from_memory(&picture, &options).map_err(|error| PictureError::Shrinking {
        name: name.to_owned(),
        error,
    })
}
