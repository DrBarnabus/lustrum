use std::{
    fs, io,
    path::{Path, PathBuf},
};

use lustrum_daemon::DataFolder;

use crate::dataset;

#[derive(Debug, Clone, Copy)]
pub enum Saved {
    Dataset,
    DatasetAndBacklog,
}

pub struct Home {
    pub path: PathBuf,
    pub dataset: PathBuf,
    pub saved: PathBuf,
}

impl Home {
    pub fn data(&self) -> DataFolder {
        DataFolder::new(self.path.join("data"))
    }

    fn saved(&self, saved: Saved) -> DataFolder {
        DataFolder::new(self.saved.join(format!("{saved:?}")))
    }

    pub fn start_without_copy(&self) -> io::Result<()> {
        dataset::empty_folder(self.data().path())?;
        fs::copy(&self.dataset, self.data().database())?;
        Ok(())
    }

    pub fn start(&self) -> io::Result<()> {
        self.start_without_copy()?;
        self.restore_copy(Saved::Dataset)
    }

    pub fn remove_copy(&self) -> io::Result<()> {
        copy_files(&self.data())
            .iter()
            .try_for_each(|file| dataset::remove(file))
    }

    pub fn save_copy(&self, saved: Saved) -> io::Result<()> {
        let saved = self.saved(saved);
        dataset::empty_folder(saved.path())?;
        replace_copy(&self.data(), &saved)
    }

    /// The part that DuckDB opens.
    pub fn saved_copy(&self, saved: Saved) -> PathBuf {
        self.saved(saved).copy()
    }

    /// No worker may be running.
    pub fn restore_copy(&self, saved: Saved) -> io::Result<()> {
        replace_copy(&self.saved(saved), &self.data())
    }
}

/// DuckDB keeps what it hasn't merged yet in a second file.
pub fn copy_files(folder: &DataFolder) -> [PathBuf; 2] {
    let copy = folder.copy();
    [copy.with_added_extension("wal"), copy]
}

fn replace_copy(from: &DataFolder, to: &DataFolder) -> io::Result<()> {
    for (from, to) in copy_files(from).iter().zip(copy_files(to)) {
        dataset::remove(&to)?;
        if from.try_exists()? {
            fs::copy(from, to)?;
        }
    }
    Ok(())
}

pub fn size(files: &[impl AsRef<Path>]) -> io::Result<u64> {
    files.iter().map(AsRef::as_ref).try_fold(0, |size, file| {
        Ok(size
            + if file.try_exists()? {
                fs::metadata(file)?.len()
            } else {
                0
            })
    })
}
