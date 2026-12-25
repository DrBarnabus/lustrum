#[cfg(windows)]
use std::fs::{File, OpenOptions};
use std::path::Path;
#[cfg(unix)]
use std::{fs, path::PathBuf};

/// Stops other programs from reading a file or folder for as long as it is held.
pub struct Unreadable {
    #[cfg(windows)]
    _file: File,
    #[cfg(unix)]
    path: PathBuf,
    #[cfg(unix)]
    permissions: fs::Permissions,
}

impl Unreadable {
    #[cfg(windows)]
    pub fn make(path: &Path) -> Self {
        use std::os::windows::fs::OpenOptionsExt;

        /// Without it, Windows refuses to open a folder.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

        Self {
            _file: OpenOptions::new()
                .read(true)
                .share_mode(0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
                .unwrap(),
        }
    }

    #[cfg(unix)]
    pub fn make(path: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;

        let permissions = fs::metadata(path).unwrap().permissions();
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        Self {
            path: path.to_owned(),
            permissions,
        }
    }
}

#[cfg(unix)]
impl Drop for Unreadable {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, self.permissions.clone());
    }
}
