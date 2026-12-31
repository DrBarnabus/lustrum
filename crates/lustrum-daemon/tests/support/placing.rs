use std::{
    env::consts::EXE_EXTENSION,
    fs,
    path::{Path, PathBuf},
};

use tempfile::TempDir;

const SERVICE: &str = "lustrumd";

/// On macOS, a program can be killed as it starts if a hard link to it is made or deleted at that moment. There the
/// client is a copy, because it looks for `lustrumd` where a symbolic link to itself leads, and tests share it, because
/// the first start of each copy is slow.
pub enum Programs {
    Own(TempDir),
    #[cfg(target_os = "macos")]
    Shared(PathBuf),
}

impl Programs {
    /// Every test that changes what is in the folder needs its own.
    pub fn own(client: &Path, name: &str, service: &Path) -> Self {
        // Files can only be linked to within one drive.
        let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        place_client(client, &program_in(folder.path(), name));
        place_service(service, &program_in(folder.path(), SERVICE));
        Self::Own(folder)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn shared(client: &Path, name: &str, service: &Path) -> Self {
        Self::own(client, name, service)
    }

    #[cfg(target_os = "macos")]
    pub fn shared(client: &Path, name: &str, service: &Path) -> Self {
        let [client_name, service_name] =
            [client, service].map(|program| program.file_name().unwrap().to_str().unwrap());
        let built_at = fs::metadata(client).unwrap().modified().unwrap();
        let built_at = built_at.duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let of_any_build = format!("{client_name}-{service_name}-");
        let parent = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let shared = parent.join(format!("{of_any_build}{built_at}"));
        if !shared.exists() {
            let Self::Own(folder) = Self::own(client, name, service) else {
                unreachable!()
            };
            // This fails for all but the first test that gets here, because the folder isn't empty.
            if fs::rename(folder.path(), &shared).is_ok() {
                delete_others(parent, &of_any_build, &shared);
            }
            assert!(shared.exists());
        }
        Self::Shared(shared)
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::Own(folder) => folder.path(),
            #[cfg(target_os = "macos")]
            Self::Shared(folder) => folder,
        }
    }

    pub fn program(&self, name: &str) -> PathBuf {
        program_in(self.path(), name)
    }
}

fn program_in(folder: &Path, name: &str) -> PathBuf {
    folder.join(name).with_extension(EXE_EXTENSION)
}

#[cfg(target_os = "macos")]
fn place_client(program: &Path, at: &Path) {
    fs::copy(program, at).unwrap();
}

#[cfg(target_os = "macos")]
fn place_service(program: &Path, at: &Path) {
    std::os::unix::fs::symlink(program, at).unwrap();
}

#[cfg(not(target_os = "macos"))]
fn place_client(program: &Path, at: &Path) {
    fs::hard_link(program, at).unwrap();
}

#[cfg(not(target_os = "macos"))]
use place_client as place_service;

#[cfg(target_os = "macos")]
fn delete_others(parent: &Path, of_any_build: &str, shared: &Path) {
    for entry in parent.read_dir().unwrap() {
        let path = entry.unwrap().path();
        let is_other = path.file_name().unwrap().to_string_lossy().starts_with(of_any_build) && path != shared;
        if is_other {
            fs::remove_dir_all(path).unwrap();
        }
    }
}
