use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The folder with the latest log of the service, which it keeps beside its database, or in the state folder if it
/// can't start for long enough to find that. `data_folder` is the one that the service has named, if it ever answered.
pub fn latest(state_folder: &Path, data_folder: Option<PathBuf>) -> Option<PathBuf> {
    let beside_the_state = [&["data"][..], &["share", "lustrum"]].map(|inside| {
        let mut folder = state_folder.to_owned();
        // From `$LUSTRUM_HOME/state` or from `~/.local/state/lustrum`.
        for _ in inside {
            folder.pop();
        }
        folder.extend(inside);
        folder
    });
    let folders = data_folder.into_iter().chain(beside_the_state);
    let logs = folders
        .chain([state_folder.to_owned()])
        .map(|folder| folder.join("logs"));
    logs.filter_map(|folder| Some((written_at(&folder)?, folder)))
        .max()
        .map(|(_, folder)| folder)
}

fn written_at(folder: &Path) -> Option<SystemTime> {
    let files = fs::read_dir(folder).ok()?.flatten();
    files.filter_map(|file| file.metadata().ok()?.modified().ok()).max()
}

#[cfg(test)]
mod tests {
    use std::{fs::File, time::Duration};

    use super::*;

    fn log(folder: &Path, age: u64) -> PathBuf {
        let logs = folder.join("logs");
        fs::create_dir_all(&logs).unwrap();
        let file = File::create(logs.join("a.log")).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        logs
    }

    #[test]
    fn the_latest_log_is_found_wherever_it_is() {
        let home = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        for (state, data) in [("state", "data"), (".local/state/lustrum", ".local/share/lustrum")] {
            let (state, data) = (home.path().join(state), home.path().join(data));
            assert_eq!(latest(&state, None), None);

            let of_an_early_failure = log(&state, 50);
            assert_eq!(latest(&state, None), Some(of_an_early_failure));
            let beside_the_database = log(&data, 40);
            assert_eq!(latest(&state, None), Some(beside_the_database));

            let named = log(elsewhere.path(), 30);
            assert_eq!(latest(&state, Some(elsewhere.path().to_owned())), Some(named));
        }
    }
}
