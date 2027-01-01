use std::{fs, io, path::Path};

use tempfile::TempPath;

/// Moves a finished temporary file over the target. `tempfile`'s own `persist` fails on Windows while anyone has the
/// target open. This doesn't if they let others delete it.
pub fn replace(target: &Path, new: TempPath) -> io::Result<()> {
    // On Windows, this also takes away the attribute of a temporary file, which a rename would leave.
    let new = new.keep()?;
    fs::rename(&new, target).inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })
}

#[cfg(test)]
mod tests {
    use tempfile::NamedTempFile;

    use super::*;

    #[test]
    fn nothing_is_left_behind_if_the_file_cannot_be_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("a-file.json");
        fs::create_dir(&target).unwrap();
        let new = NamedTempFile::new_in(folder.path()).unwrap().into_temp_path();

        assert!(replace(&target, new).is_err());

        let left = fs::read_dir(folder.path()).unwrap();
        let left: Vec<_> = left.map(|entry| entry.unwrap().path()).collect();
        assert_eq!(left, [target]);
    }
}
