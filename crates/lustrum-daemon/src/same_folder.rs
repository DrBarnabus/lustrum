use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// How long folders may take to say where they really are, because one that is out of reach may never answer.
const TIME_TO_RESOLVE: Duration = Duration::from_secs(1);

pub fn is_spelled_alike(one: &str, other: &str) -> bool {
    spelling(one) == spelling(other)
}

/// The places of two that are the same folder. It takes at most a second, and leaves out those that don't answer.
pub fn find_same(folders: &[&str]) -> Option<(usize, usize)> {
    let folders = resolve(folders);
    let known = folders.iter().enumerate().filter(|(_, folder)| folder.is_some());
    known.clone().find_map(|(index, folder)| {
        let (same, _) = known
            .clone()
            .skip_while(|(other, _)| *other <= index)
            .find(|(_, other)| *other == folder)?;
        Some((index, same))
    })
}

fn resolve(folders: &[&str]) -> Vec<Option<PathBuf>> {
    let mut resolved = vec![None; folders.len()];
    let (sender, answers) = mpsc::channel();
    for (index, folder) in folders.iter().enumerate() {
        let (sender, folder) = (sender.clone(), PathBuf::from(folder));
        let resolving = thread::Builder::new().name("folder".to_owned()).spawn(move || {
            let _ = sender.send((index, real_folder(&folder)));
        });
        if let Err(error) = resolving {
            tracing::warn!(%error, "a source's folder couldn't be compared with another one");
        }
    }
    drop(sender);
    let deadline = Instant::now() + TIME_TO_RESOLVE;
    while let Ok((index, folder)) = answers.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let Some(place) = resolved.get_mut(index) {
            *place = folder;
        }
    }
    resolved
}

/// `None` if it can't be reached, or is on a share, which is only ever compared by its spelling.
fn real_folder(folder: &Path) -> Option<PathBuf> {
    #[cfg(test)]
    tests::hang_if_meant_to(folder);
    if is_share(folder) {
        return None;
    }
    folder.canonicalize().ok()
}

#[cfg(windows)]
fn spelling(path: &str) -> String {
    let path = path.to_lowercase();
    match path.strip_prefix(r"\\wsl$\") {
        Some(rest) => format!(r"\\wsl.localhost\{rest}"),
        None => path,
    }
}

#[cfg(not(windows))]
fn spelling(path: &str) -> &Path {
    Path::new(path)
}

fn is_share(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
}

#[cfg(test)]
pub mod tests {
    use std::fs;

    use super::*;

    /// Any folder of this name is as one on a mount that is dead.
    pub const HANGING: &str = "hanging";

    pub fn hang_if_meant_to(folder: &Path) {
        while folder.ends_with(HANGING) {
            thread::park();
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_share_is_told_from_a_drive() {
        for share in [
            r"\\orchard\home\.claude",
            r"\\wsl.localhost\Ubuntu\home",
            r"\\?\UNC\orchard\home",
        ] {
            assert!(is_share(Path::new(share)), "{share}");
        }
        for folder in [r"C:\Users\sam\.claude", r"\\?\C:\Users\sam"] {
            assert!(!is_share(Path::new(folder)), "{folder}");
        }
    }

    #[test]
    fn a_folder_that_does_not_answer_is_left_out() {
        let home = tempfile::tempdir().unwrap();
        for name in [HANGING, "a", "b"] {
            fs::create_dir(home.path().join(name)).unwrap();
        }
        let path = |name: &str| home.path().join(name).to_str().unwrap().to_owned();
        let [hanging, a, b, again] = [HANGING, "a", "b", "b/../a"].map(path);
        let started = Instant::now();

        assert_eq!(find_same(&[&hanging, &a, &b, &again]), Some((1, 3)));
        assert_eq!(find_same(&[&hanging, &a, &b, &hanging]), None);

        assert!(started.elapsed() < TIME_TO_RESOLVE * 10);
    }
}
