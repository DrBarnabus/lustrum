use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use super::output_of;

/// The checkout that the scripts are in and build. Only its version is changed.
pub struct Checkout {
    folder: PathBuf,
}

impl Checkout {
    pub fn of_this_test() -> Self {
        let folder = folder().to_owned();
        Self { folder }
    }

    fn manifest(&self) -> PathBuf {
        self.folder.join("Cargo.toml")
    }

    pub fn version(&self) -> String {
        let manifest = fs::read_to_string(self.manifest()).unwrap();
        let version = manifest.lines().find_map(|line| line.strip_prefix("version = "));
        version.unwrap().trim_matches('"').to_owned()
    }

    pub fn raise_version(&self) {
        let old = self.version();
        let (rest, patch) = old.rsplit_once('.').unwrap();
        self.set_version(&format!("{rest}.{}", patch.parse::<u32>().unwrap() + 1));
    }

    pub fn set_version(&self, new: &str) {
        let old = self.version();
        let line = |version: &str| format!("\nversion = \"{version}\"\n");
        let manifest = fs::read_to_string(self.manifest()).unwrap();
        fs::write(self.manifest(), manifest.replacen(&line(&old), &line(new), 1)).unwrap();
        output_of(
            Command::new("cargo")
                .args(["update", "--workspace", "--offline"])
                .current_dir(&self.folder),
        );
        assert_eq!(self.version(), new);
    }
}

pub fn folder() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap()
}
