//! Paths as they are given on the command line, written the way that the service stores them.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// The full path, without `.`, `..` or a trailing slash. A path of another system stays one of that system.
pub fn full(given: &str, current: &Path) -> String {
    let is_whole = is_windows(given) || given.starts_with('/');
    if is_whole {
        tidy(given)
    } else {
        tidy(&current.join(given).to_string_lossy())
    }
}

/// One way to write a path, as the service may have stored it.
#[derive(Debug)]
pub struct Spelling {
    pub path: String,
    /// The only host that it can be on, if the path says which.
    pub host: Option<String>,
    /// Where this machine can look at it, unless it can't or mustn't.
    pub folder: Option<PathBuf>,
}

/// The ways to write a full path. One inside a WSL distribution is written as it is there, and any other in the spelling of
/// the disk and as it is.
pub fn spellings(full: &str) -> Vec<Spelling> {
    if let Some((path, host)) = in_wsl(full) {
        return vec![Spelling {
            path,
            host: Some(host),
            folder: Some(PathBuf::from(full)),
        }];
    }
    let mut paths = vec![on_disk(full)];
    if paths.iter().all(|path| path != full) {
        paths.push(full.to_owned());
    }
    paths
        .into_iter()
        .map(|path| Spelling {
            folder: is_here(&path).then(|| PathBuf::from(&path)),
            host: None,
            path,
        })
        .collect()
}

/// The nearest folder of a full path, itself or above, that Git has checked something out in, if the path exists here.
pub fn checkout_around(full: &str) -> Option<String> {
    let may_look = is_here(full) || in_wsl(full).is_some();
    let folder = Path::new(full);
    let mut folders = (may_look && folder.is_dir()).then(|| folder.ancestors())?;
    let checkout = folders.find(|folder| folder.join(".git").exists())?;
    Some(tidy(&checkout.to_string_lossy()))
}

/// The path that a folder inside a WSL distribution has there.
pub fn path_in_wsl(path: &str) -> Option<String> {
    in_wsl(&tidy(path)).map(|(path, _)| path)
}

/// The path and the host that a folder inside a WSL distribution has there, given how Windows writes it.
fn in_wsl(full: &str) -> Option<(String, String)> {
    let mut parts = full.strip_prefix(r"\\")?.split('\\');
    let server = parts.next()?;
    if !["wsl.localhost", "wsl$"]
        .iter()
        .any(|wsl| server.eq_ignore_ascii_case(wsl))
    {
        return None;
    }
    let distribution = parts.next().filter(|name| !name.is_empty())?;
    let names: Vec<_> = parts.filter(|name| !name.is_empty()).collect();
    let host = format!("{} (WSL)", distribution.to_lowercase());
    Some((format!("/{}", names.join("/")), host))
}

/// Whether it is a path of this machine's own disks. A share may not answer.
fn is_here(path: &str) -> bool {
    if cfg!(windows) {
        is_on_a_drive(path)
    } else {
        path.starts_with('/')
    }
}

/// The same folder in the spelling that the disk gives it, as far down as it exists. A path of another system, or one on a
/// share, which may not answer, stays as it is.
pub fn on_disk(path: &str) -> String {
    let found = is_here(path).then(|| {
        Path::new(path).ancestors().find_map(|folder| {
            let spelled = fs::canonicalize(folder).ok()?;
            let rest = Path::new(path).strip_prefix(folder).ok()?;
            let joined: PathBuf = spelled.components().chain(rest.components()).collect();
            Some(tidy(&joined.to_string_lossy()))
        })
    });
    found.flatten().unwrap_or_else(|| path.to_owned())
}

/// Whether it is a path of Windows, on a drive or a share.
pub fn is_windows(path: &str) -> bool {
    is_on_a_drive(path) || path.starts_with(r"\\") || (cfg!(windows) && path.starts_with("//"))
}

fn is_on_a_drive(path: &str) -> bool {
    let mut characters = path.chars();
    characters.next().is_some_and(|letter| letter.is_ascii_alphabetic()) && characters.next() == Some(':')
}

fn tidy(path: &str) -> String {
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    };
    if !is_windows(&path) {
        return format!("/{}", names(path.split('/'), 0).join("/"));
    }
    let is_separator = |character| matches!(character, '/' | '\\');
    if is_on_a_drive(&path) {
        let (drive, rest) = path.split_at(2);
        let names = names(rest.split(is_separator), 0).join(r"\");
        format!("{}\\{names}", drive.to_ascii_uppercase())
    } else {
        // The server and the share are what `..` can't leave.
        let names = names(path.trim_start_matches(is_separator).split(is_separator), 2);
        format!(r"\\{}", names.join(r"\"))
    }
}

fn names<'a>(parts: impl Iterator<Item = &'a str>, kept: usize) -> Vec<&'a str> {
    let mut names = Vec::new();
    for part in parts {
        match part {
            "" | "." => {}
            ".." => {
                if names.len() > kept {
                    names.pop();
                }
            }
            name => names.push(name),
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    const IN_WSL: [(&str, &str, &str); 4] = [
        (
            r"\\wsl.localhost\Ubuntu\home\me\orchard",
            "/home/me/orchard",
            "ubuntu (WSL)",
        ),
        (r"\\wsl$\Debian-12\srv\Pears", "/srv/Pears", "debian-12 (WSL)"),
        (r"\\WSL.LOCALHOST\ubuntu\mnt\c\dev", "/mnt/c/dev", "ubuntu (WSL)"),
        (r"\\wsl.localhost\Ubuntu", "/", "ubuntu (WSL)"),
    ];

    #[test]
    fn a_folder_of_wsl_is_written_as_it_is_there() {
        for (given, path, host) in IN_WSL {
            let spellings = spellings(&full(given, Path::new("/nowhere")));

            let written: Vec<_> = spellings
                .iter()
                .map(|it| (it.path.as_str(), it.host.as_deref()))
                .collect();
            assert_eq!(written, [(path, Some(host))], "{given}");
        }
        assert_eq!(in_wsl(r"\\shed\trees\a"), None);
        assert_eq!(in_wsl(r"C:\wsl.localhost\Ubuntu"), None);
    }

    #[test]
    fn a_folder_of_wsl_is_known_in_every_form() {
        for (given, inside) in [
            (r"\\wsl.localhost\Ubuntu\home\me\.claude", Some("/home/me/.claude")),
            (r"\\WSL$\Debian-12\srv\.claude", Some("/srv/.claude")),
            (
                r"\\?\UNC\wsl.localhost\Ubuntu\home\me\.claude",
                Some("/home/me/.claude"),
            ),
            (r"\\shed\home\me\.claude", None),
            (r"C:\wsl.localhost\Ubuntu\.claude", None),
            ("/mnt/c/Users/me/.claude", None),
        ] {
            assert_eq!(path_in_wsl(given).as_deref(), inside, "{given}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_of_wsl_is_written_as_the_collector_records_it() {
        for (given, ..) in IN_WSL {
            let collected = lustrum_collect::wsl_recorded(Path::new(given));

            assert_eq!(in_wsl(&full(given, Path::new("/nowhere"))), collected, "{given}");
        }
    }

    #[test]
    fn the_checkout_around_a_folder_that_exists_is_the_nearest_with_git() {
        let folder = tempfile::tempdir().unwrap();
        let top = on_disk(&full(".", folder.path()));
        let top = Path::new(&top);
        fs::create_dir_all(top.join("repository/.git")).unwrap();
        fs::create_dir_all(top.join("repository/trees/pears/src")).unwrap();
        fs::write(top.join("repository/trees/pears/.git"), "made up\n").unwrap();
        let around = |path: &str| checkout_around(&full(path, top));
        let spelled = |path: &str| Some(full(path, top));

        assert_eq!(around("repository/trees/pears/src"), spelled("repository/trees/pears"));
        assert_eq!(around("repository/trees"), spelled("repository"));
        assert_eq!(around("repository/trees/pears/gone"), None);
    }

    #[test]
    fn a_path_of_windows_is_written_in_one_way() {
        for (given, full_path) in [
            (r"c:\dev\orchard", r"C:\dev\orchard"),
            ("C:/dev/orchard/", r"C:\dev\orchard"),
            (r"C:\dev\barn\..\.\orchard", r"C:\dev\orchard"),
            (r"C:\..", "C:\\"),
            (r"\\shed\trees\a\..\..\..\pears", r"\\shed\trees\pears"),
        ] {
            assert_eq!(full(given, Path::new("/nowhere")), full_path, "{given}");
        }
    }

    #[test]
    fn a_path_of_another_system_has_no_dots_or_trailing_slash() {
        for (given, full_path) in [
            ("/home/me/orchard/", "/home/me/orchard"),
            ("/home/me/barn/../orchard", "/home/me/orchard"),
            ("/..", "/"),
        ] {
            assert_eq!(full(given, Path::new("/nowhere")), full_path, "{given}");
        }
    }

    #[test]
    fn a_relative_path_is_one_from_the_current_folder() {
        let (current, expected) = if cfg!(windows) {
            (r"C:\dev\orchard", r"C:\dev\barn")
        } else {
            ("/dev/orchard", "/dev/barn")
        };

        assert_eq!(full("../barn", Path::new(current)), expected);
        assert_eq!(full(".", Path::new(current)), current);
    }

    #[test]
    fn a_folder_that_exists_has_the_spelling_of_the_disk_and_the_rest_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("Orchard")).unwrap();
        let spelled = on_disk(&full("Orchard", folder.path()));

        assert!(spelled.ends_with("Orchard"), "{spelled}");
        if cfg!(windows) {
            assert_eq!(on_disk(&full("ORCHARD", folder.path())), spelled);
        }
        let deeper = on_disk(&full("Orchard/gone/Pears", folder.path()));
        assert!(deeper.starts_with(&spelled) && deeper.ends_with("Pears"), "{deeper}");
    }
}
