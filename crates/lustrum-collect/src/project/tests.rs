use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use lustrum_model::{ClientRequest, Location, Message, Positions, RequestPurpose, Session, ThreadId, ThreadKey};
use tempfile::TempDir;

use super::*;
use crate::claude_code::WORKTREE_FOLDER;

const IGNORES_CASE: bool = cfg!(any(windows, target_os = "macos"));

const GIT_CONFIG: &str = "[user]\n\tname = Sam\n\temail = sam@example.com\n[safe]\n\tdirectory = *\n\
                          [protocol \"file\"]\n\tallow = always\n[init]\n\tdefaultBranch = main\n";

/// A temporary folder that stands for a disk, or for the `/` of a made-up WSL distribution.
struct Disk {
    top: PathBuf,
    folder: TempDir,
}

impl Disk {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("gitconfig"), GIT_CONFIG).unwrap();
        let top = folder.path().join("disk");
        fs::create_dir(&top).unwrap();
        let top = PathBuf::from(real(&top));
        Self { top, folder }
    }

    fn path(&self, name: &str) -> PathBuf {
        let mut path = self.top.clone();
        path.extend(name.split('/'));
        path
    }

    fn text(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn make(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        fs::write(self.path(name), content).unwrap();
    }

    fn remove(&self, name: &str) {
        fs::remove_dir_all(self.path(name)).unwrap();
    }

    fn git(&self, folder: &str, arguments: &[&str]) {
        let mut command = Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let output = command
            .args(arguments)
            .current_dir(self.make(folder))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.folder.path().join("gitconfig"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }

    fn repository(&self, name: &str) {
        self.git(name, &["init", "--quiet"]);
        self.git(name, &["commit", "--quiet", "--allow-empty", "--message", "Start"]);
    }

    fn worktree(&self, repository: &str, name: &str) {
        let path = self.text(name);
        self.git(repository, &["worktree", "add", "--quiet", "--detach", &path]);
    }

    /// Makes Git's files say what Git inside the distribution would have written.
    fn as_linux(&self, files: &[&str]) {
        let top = self.top.to_str().unwrap().replace('\\', "/");
        for file in files {
            let content = fs::read_to_string(self.path(file)).unwrap();
            assert!(content.contains(&top));
            self.write(file, content.replace(&top, ""));
        }
    }

    fn wsl(&self) -> Resolver {
        let machine = Machine::Wsl {
            root: fs::canonicalize(&self.top).unwrap(),
            host: "ubuntu (WSL)".to_owned(),
        };
        Resolver::on(machine, WORKTREE_FOLDER)
    }
}

/// As the disk spells it, without the prefix that Windows adds.
fn real(path: &Path) -> String {
    let path = fs::canonicalize(path).unwrap();
    let path = path.to_str().unwrap();
    path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
}

fn local() -> Resolver {
    Resolver::on(Machine::Local, WORKTREE_FOLDER)
}

fn other() -> Resolver {
    let host = "nas".to_owned();
    Resolver::on(Machine::Other { host }, WORKTREE_FOLDER)
}

/// A session with a message and a client request, all in one place.
fn batch(directory: &str) -> Batch {
    let location = Location {
        host: None,
        directory: directory.to_owned(),
        branch: None,
        worktree: None,
        guessed_worktree: None,
    };
    let thread = ThreadKey {
        session: "session-1".to_owned(),
        thread: ThreadId::Main,
    };
    Batch {
        sessions: vec![Session {
            id: thread.session.clone(),
            holds_main_thread: true,
            last_position: 0,
            first_event_at: None,
            last_event_at: None,
            project: None,
            guessed_project: None,
            start_directory: Some(directory.to_owned()),
            entrypoint: None,
            title: None,
            client_version: None,
        }],
        client_requests: vec![ClientRequest {
            id: "request-1".to_owned(),
            thread: thread.clone(),
            purpose: RequestPurpose::Compaction,
            position: 0,
            started_at: 0,
            ended_at: 0,
            turn: None,
            location: Some(location.clone()),
            effort: None,
            model_calls: Vec::new(),
        }],
        messages: vec![Message {
            id: "message-1".to_owned(),
            thread,
            positions: Positions { first: 0, last: 0 },
            occurred_at: 0,
            ended_at: 0,
            turn: None,
            location: Some(location.clone()),
            stop_reason: None,
            skill: None,
            effort: None,
            context_tokens: None,
            model_calls: Vec::new(),
            tool_calls: Vec::new(),
        }],
        ..Batch::default()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Resolved {
    root: String,
    worktree: Option<String>,
    is_guess: bool,
}

fn known(root: impl Into<String>, worktree: Option<String>) -> Resolved {
    Resolved {
        root: root.into(),
        worktree,
        is_guess: false,
    }
}

fn guessed(root: impl Into<String>, worktree: Option<String>) -> Resolved {
    Resolved {
        is_guess: true,
        ..known(root, worktree)
    }
}

fn project(resolver: &mut Resolver, directory: &str) -> (Project, Resolved) {
    let mut batch = batch(directory);
    resolver.resolve(&mut batch);
    let session = batch.sessions.remove(0);
    let location = batch.messages.remove(0).location.unwrap();
    assert_eq!(batch.client_requests[0].location.as_ref(), Some(&location));
    assert_eq!(session.start_directory.as_deref(), Some(directory));
    assert_eq!(location.directory, directory);
    assert!(location.worktree.is_none() || session.project.is_some());
    assert!(location.guessed_worktree.is_none() || session.guessed_project.is_some());

    let is_guess = session.project.is_none();
    let project = session.project.xor(session.guessed_project).unwrap();
    assert_eq!(location.host, project.host);
    let resolved = Resolved {
        root: project.root_path.clone(),
        worktree: location.worktree.or(location.guessed_worktree),
        is_guess,
    };
    (project, resolved)
}

fn resolve(resolver: &mut Resolver, directory: &str) -> Resolved {
    project(resolver, directory).1
}

#[test]
fn a_repository_is_the_project_of_every_folder_in_it() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.make("shop/src/till");
    disk.make("shop/.claude/skills/till");
    disk.make("shop/.claude/worktrees");

    for folder in [
        "shop",
        "shop/src/till",
        "shop/.git",
        "shop/.git/refs/heads",
        "shop/.claude/skills/till",
        "shop/.claude/worktrees",
    ] {
        let (project, resolved) = project(&mut local(), &disk.text(folder));
        assert_eq!(resolved, known(disk.text("shop"), None), "{folder}");
        assert_eq!((project.display_name.as_str(), project.host), ("shop", None));
    }
}

#[test]
fn a_folder_without_a_repository_is_probably_its_own_project() {
    let disk = Disk::new();
    disk.make("notes/recipes");
    disk.make("notes/.git");

    let folder = disk.text("notes/recipes");
    assert_eq!(resolve(&mut local(), &folder), guessed(&folder, None));
    let deleted = disk.text("notes/plans/2026");
    assert_eq!(resolve(&mut local(), &deleted), guessed(&deleted, None));
}

#[test]
fn every_worktree_of_a_repository_is_one_project() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "shop/.claude/worktrees/till");
    disk.worktree("shop", "elsewhere/stock");
    disk.make("shop/.claude/worktrees/till/src");
    disk.make("elsewhere/stock/src");
    let mut resolver = local();

    for (folder, worktree) in [
        ("shop/.claude/worktrees/till", "shop/.claude/worktrees/till"),
        ("shop/.claude/worktrees/till/src", "shop/.claude/worktrees/till"),
        ("elsewhere/stock", "elsewhere/stock"),
        ("elsewhere/stock/src", "elsewhere/stock"),
    ] {
        assert_eq!(
            resolve(&mut resolver, &disk.text(folder)),
            known(disk.text("shop"), Some(disk.text(worktree))),
            "{folder}"
        );
    }
}

#[test]
fn a_worktree_can_name_its_repository_with_a_relative_path() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "elsewhere/stock");
    disk.write("elsewhere/stock/.git", "gitdir: ../../shop/.git/worktrees/stock\n");

    let worktree = disk.text("elsewhere/stock");
    assert_eq!(
        resolve(&mut local(), &worktree),
        known(disk.text("shop"), Some(worktree))
    );
}

#[test]
fn a_deleted_worktree_in_the_known_layout_belongs_to_its_repository() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.make("shop/.claude/worktrees");
    let till = || Some(disk.text("shop/.claude/worktrees/till"));
    let folders = ["shop/.claude/worktrees/till", "shop/.claude/worktrees/till/src/deep"];

    for folder in folders {
        let resolved = resolve(&mut local(), &disk.text(folder));
        assert_eq!(resolved, guessed(disk.text("shop"), till()), "{folder}");
    }
    disk.remove("shop");
    for folder in folders {
        let resolved = resolve(&mut local(), &disk.text(folder));
        assert_eq!(resolved, guessed(disk.text("shop"), till()), "{folder}");
    }
}

#[test]
fn a_deleted_repository_does_not_give_its_worktrees_to_one_around_it() {
    let disk = Disk::new();
    disk.repository("");
    disk.make("code");

    let worktree = disk.text("code/shop/.claude/worktrees/till");
    assert_eq!(
        resolve(&mut local(), &worktree),
        guessed(disk.text("code/shop"), Some(worktree))
    );
}

#[test]
fn a_worktree_made_from_another_one_belongs_to_the_main_repository() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "elsewhere/stock");

    let inner = disk.text("shop/.claude/worktrees/till/.claude/worktrees/drawer");
    assert_eq!(
        resolve(&mut local(), &inner),
        guessed(disk.text("shop"), Some(inner.clone()))
    );
    let from_stock = disk.text("elsewhere/stock/.claude/worktrees/shelf");
    assert_eq!(
        resolve(&mut local(), &from_stock),
        guessed(disk.text("shop"), Some(from_stock.clone()))
    );
}

#[test]
fn a_deleted_folder_starts_from_its_nearest_parent() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "elsewhere/stock");

    assert_eq!(
        resolve(&mut local(), &disk.text("shop/old/till")),
        guessed(disk.text("shop"), None)
    );
    assert_eq!(
        resolve(&mut local(), &disk.text("elsewhere/stock/old")),
        guessed(disk.text("shop"), Some(disk.text("elsewhere/stock")))
    );
}

#[test]
fn a_leftover_worktree_folder_without_git_files_belongs_to_its_repository() {
    let disk = Disk::new();
    disk.repository("shop");
    let folder = "shop/.claude/worktrees/till";
    disk.make(folder);

    assert_eq!(
        resolve(&mut local(), &disk.text(folder)),
        guessed(disk.text("shop"), Some(disk.text(folder)))
    );
}

#[test]
fn a_leftover_worktree_folder_elsewhere_is_certain_only_inside_another_repository() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.repository("market");
    for folder in ["elsewhere/stock", "market/stock"] {
        disk.worktree("shop", folder);
        fs::remove_file(disk.path(folder).join(".git")).unwrap();
    }

    let alone = disk.text("elsewhere/stock");
    assert_eq!(resolve(&mut local(), &alone), guessed(&alone, None));
    assert_eq!(
        resolve(&mut local(), &disk.text("market/stock")),
        known(disk.text("market"), None)
    );
}

#[test]
fn the_layout_is_found_in_any_case_where_case_does_not_matter() {
    let drive = r"C:\Code\shop\.Claude\Worktrees\till";
    assert_eq!(
        resolve(&mut other(), &format!(r"{drive}\src")),
        guessed(r"C:\Code\shop", Some(drive.to_owned()))
    );
    let posix = "/srv/shop/.Claude/Worktrees/till";
    assert_eq!(resolve(&mut other(), posix), guessed(posix, None));
}

#[test]
fn a_repository_inside_a_worktree_is_its_own_project() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "shop/.claude/worktrees/till");
    let inner = "shop/.claude/worktrees/till/vendor/scales";
    disk.repository(inner);

    assert_eq!(resolve(&mut local(), &disk.text(inner)), known(disk.text(inner), None));
}

#[test]
fn a_submodule_is_its_own_project_with_its_own_worktrees() {
    let disk = Disk::new();
    disk.repository("scales");
    disk.repository("shop");
    let scales = disk.text("scales");
    disk.git("shop", &["submodule", "--quiet", "add", &scales, "vendor/scales"]);
    disk.worktree("shop/vendor/scales", "elsewhere/scales");
    let submodule = disk.text("shop/vendor/scales");
    let worktree = disk.text("elsewhere/scales");
    let config = disk.path("shop/.git/modules/vendor/scales/config");
    let branches: String = (0..200)
        .map(|number| format!("[branch \"pears-{number}\"]\n"))
        .collect();
    fs::write(&config, fs::read_to_string(&config).unwrap() + &branches).unwrap();

    assert_eq!(resolve(&mut local(), &submodule), known(&submodule, None));
    assert_eq!(resolve(&mut local(), &worktree), known(&submodule, Some(worktree)));
}

#[test]
fn a_bare_repository_is_the_project_of_its_worktrees() {
    let disk = Disk::new();
    disk.repository("shop");
    let shop = disk.text("shop");
    disk.git("", &["clone", "--quiet", "--bare", &shop, "shared.git"]);
    disk.worktree("shared.git", "elsewhere/stock");
    let worktree = disk.text("elsewhere/stock");

    let (project, resolved) = project(&mut local(), &worktree);
    assert_eq!(resolved, known(disk.text("shared.git"), Some(worktree)));
    assert_eq!(project.display_name, "shared");
    for folder in ["shared.git", "shared.git/refs"] {
        let resolved = resolve(&mut local(), &disk.text(folder));
        assert_eq!(resolved, known(disk.text("shared.git"), None), "{folder}");
    }
}

#[test]
fn a_bare_repository_kept_among_its_worktrees_shares_their_folder() {
    let disk = Disk::new();
    disk.repository("source");
    let source = disk.text("source");
    disk.git("shop", &["clone", "--quiet", "--bare", &source, ".bare"]);
    disk.write("shop/.git", "gitdir: ./.bare\n");
    disk.worktree("shop", "shop/main");

    assert_eq!(
        resolve(&mut local(), &disk.text("shop")),
        known(disk.text("shop"), None)
    );
    assert_eq!(
        resolve(&mut local(), &disk.text("shop/main")),
        known(disk.text("shop"), Some(disk.text("shop/main")))
    );
}

#[test]
fn a_repository_can_keep_its_files_elsewhere() {
    let disk = Disk::new();
    disk.make("files");
    let files = disk.text("files/shop");
    disk.git("shop", &["init", "--quiet", "--separate-git-dir", &files]);

    let shop = disk.text("shop");
    assert_eq!(resolve(&mut local(), &shop), known(&shop, None));
}

#[test]
fn a_worktree_whose_repository_is_gone_keeps_the_project_it_names() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.repository("source");
    let source = disk.text("source");
    disk.git("", &["clone", "--quiet", "--bare", &source, "shared.git"]);
    disk.worktree("shop", "elsewhere/stock");
    disk.worktree("shared.git", "elsewhere/shelf");
    fs::rename(disk.path("shop"), disk.path("moved")).unwrap();
    disk.remove("shared.git");

    for (folder, root) in [("elsewhere/stock", "shop"), ("elsewhere/shelf", "shared.git")] {
        let resolved = resolve(&mut local(), &disk.text(folder));
        assert_eq!(resolved, guessed(disk.text(root), Some(disk.text(folder))));
    }
}

#[test]
fn a_worktree_that_moved_with_its_repository_belongs_to_it() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "shop/.claude/worktrees/till");
    fs::rename(disk.path("shop"), disk.path("moved")).unwrap();

    let worktree = disk.text("moved/.claude/worktrees/till");
    assert_eq!(
        resolve(&mut local(), &worktree),
        guessed(disk.text("moved"), Some(worktree))
    );
}

#[test]
fn git_files_that_make_no_sense_are_given_up_on() {
    let disk = Disk::new();
    disk.repository("shop");
    let layout = "shop/.claude/worktrees/till";
    let folders = [layout, "shop/odd"];
    let long = format!("gitdir: {}", "a/".repeat(100_000));
    let contents: [&[u8]; 15] = [
        b"",
        b"gitdir:",
        b"gitdir: ",
        b"gitdir: \n",
        b"gitdir: .",
        b"gitdir: .git",
        b"gitdir: ..",
        b"gitdir: ../../../../../../../../../../../../../../../..",
        b"gitdir: /",
        b"gitdir: a\0b",
        b"gitdir: \\\\nas.invalid\\code\\shop\\.git\\worktrees\\till",
        b"gitdir: //./pipe/shop",
        b"gitdir: C:shop/.git/worktrees/till",
        b"\xff\xfe\x00",
        long.as_bytes(),
    ];
    let devices: &[&[u8]] = if cfg!(windows) {
        &[b"gitdir: //./pipe/worktrees/till"]
    } else {
        &[]
    };
    for &content in contents.iter().chain(devices) {
        for folder in folders {
            disk.make(folder);
            disk.write(&format!("{folder}/.git"), content);
        }
        let shown = String::from_utf8_lossy(content.get(..60).unwrap_or(content));
        assert_eq!(
            resolve(&mut local(), &disk.text(layout)),
            guessed(disk.text("shop"), Some(disk.text(layout))),
            "{shown}"
        );
        let odd = disk.text("shop/odd");
        assert_eq!(resolve(&mut local(), &odd), guessed(&odd, None), "{shown}");
    }
}

#[test]
fn a_git_file_that_is_too_large_is_not_read_in_part() {
    let largest = usize::try_from(git::LARGEST_FILE).unwrap();
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "stock");
    let worktree = disk.text("stock");
    let content = fs::read_to_string(disk.path("stock/.git")).unwrap();
    let write = |length: usize| disk.write("stock/.git", content.clone() + &"\n".repeat(length - content.len()));

    write(largest);
    assert_eq!(
        resolve(&mut local(), &worktree),
        known(disk.text("shop"), Some(worktree.clone()))
    );
    write(largest + 1);
    assert_eq!(resolve(&mut local(), &worktree), guessed(&worktree, None));
}

#[cfg(windows)]
#[test]
fn a_worktree_can_name_a_repository_on_another_drive() {
    let disk = Disk::new();
    disk.make("stock");
    let other = if disk.text("").starts_with('Q') { 'R' } else { 'Q' };
    disk.write(
        "stock/.git",
        format!("gitdir: {other}:/5e55/shop/.git/worktrees/stock\n"),
    );

    let worktree = disk.text("stock");
    assert_eq!(
        resolve(&mut local(), &worktree),
        guessed(format!(r"{other}:\5e55\shop"), Some(worktree))
    );
}

#[test]
fn a_damaged_link_to_the_main_repository_leaves_a_guess() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "elsewhere/stock");
    let worktree = disk.text("elsewhere/stock");
    let common = "shop/.git/worktrees/stock/commondir";

    for content in [".", "../worktrees/stock", "../../../nowhere"] {
        disk.write(common, content);
        let resolved = resolve(&mut local(), &worktree);
        assert_eq!(
            resolved,
            guessed(disk.text("shop"), Some(worktree.clone())),
            "{content}"
        );
    }
    fs::remove_file(disk.path(common)).unwrap();
    disk.make(common);
    let resolved = resolve(&mut local(), &worktree);
    assert_eq!(resolved, guessed(disk.text("shop"), Some(worktree)));
}

#[cfg(unix)]
#[test]
fn a_pipe_in_place_of_a_git_file_is_not_waited_for() {
    let disk = Disk::new();
    let folder = disk.make("shop");
    let made = Command::new("mkfifo").arg(folder.join(".git")).status().unwrap();
    assert!(made.success());

    let folder = disk.text("shop");
    assert_eq!(resolve(&mut local(), &folder), guessed(&folder, None));
}

#[test]
fn links_that_lead_to_each_other_are_given_up_on() {
    let disk = Disk::new();
    // It would be found by looking on, but may not be the repository of the folder.
    disk.repository("");
    disk.make("shop");
    link(&disk.path("shop/other"), &disk.path("shop/.git"));
    link(&disk.path("shop/.git"), &disk.path("shop/other"));

    let folder = disk.text("shop");
    assert_eq!(resolve(&mut local(), &folder), guessed(&folder, None));
}

#[test]
fn a_path_that_is_not_absolute_has_no_project() {
    for directory in ["", "shop", "./shop", "C:shop", r"\\.\pipe\shop", r"\\nas"] {
        let mut batch = batch(directory);
        local().resolve(&mut batch);
        assert_eq!(batch.sessions[0].project, None);
        assert_eq!(batch.sessions[0].guessed_project, None);
    }
}

#[test]
fn a_source_that_cannot_be_reached_has_no_resolver() {
    let disk = Disk::new();
    let source = disk.path("offline/.claude");

    assert!(Resolver::new(&source, WORKTREE_FOLDER).is_err());
    fs::create_dir_all(&source).unwrap();
    assert!(Resolver::new(&source, WORKTREE_FOLDER).is_ok());
}

#[test]
fn a_path_that_is_too_long_is_refused() {
    let names = |count: usize| "/a".repeat(count);
    let characters = |count: usize| format!("/{}", "é".repeat(count - 1));

    assert!(Folder::parse(&names(255)).is_some());
    assert!(Folder::parse(&names(256)).is_none());
    assert!(Folder::parse(&characters(32_767)).is_some());
    assert!(Folder::parse(&characters(32_768)).is_none());
    let deepest = Folder::parse(&names(255)).unwrap();
    assert!(deepest.join("b").is_none());
    assert!(deepest.join("../b").is_some());

    let mut batch = batch(&names(30_000));
    local().resolve(&mut batch);
    assert_eq!(batch.sessions[0].guessed_project, None);
}

pub(crate) fn link(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd");
        command.args(["/C", "mklink", "/J"]).arg(link).arg(target);
        assert!(command.output().unwrap().status.success());
    }
}

#[test]
fn a_repository_reached_through_a_link_is_the_same_project() {
    let disk = Disk::new();
    disk.repository("code/shop");
    disk.worktree("code/shop", "code/shop/.claude/worktrees/till");
    link(&disk.path("code"), &disk.path("short"));

    let shop = disk.text("code/shop");
    let till = disk.text("code/shop/.claude/worktrees/till");
    let mut resolver = local();
    assert_eq!(resolve(&mut resolver, &disk.text("short/shop")), known(&shop, None));
    assert_eq!(
        resolve(&mut resolver, &disk.text("short/shop/.claude/worktrees/till")),
        known(&shop, Some(till))
    );
    assert_eq!(
        resolve(&mut resolver, &disk.text("short/shop/.claude/worktrees/gone")),
        guessed(&shop, Some(disk.text("code/shop/.claude/worktrees/gone")))
    );
}

/// Other ways in which the same folder may be recorded on this platform.
fn spellings(path: &str) -> Vec<String> {
    let separator = if cfg!(windows) { "\\" } else { "/" };
    let mut spellings = vec![
        format!("{path}{separator}"),
        format!("{path}{separator}."),
        path.replace(separator, &separator.repeat(2)),
    ];
    if cfg!(windows) {
        spellings.push(path.replace('\\', "/"));
        spellings.push(format!("{}{}", path[..1].to_lowercase(), &path[1..]));
        spellings.push(format!(r"\\?\{path}"));
        spellings.retain(|spelling| !spelling.starts_with(r"\\") || spelling.starts_with(r"\\?\"));
    }
    if IGNORES_CASE {
        spellings.push(path.to_uppercase());
    }
    spellings
}

#[test]
fn every_spelling_of_a_folder_is_one_project_and_worktree() {
    let disk = Disk::new();
    disk.repository("Shop");
    disk.worktree("Shop", "Shop/.claude/worktrees/Till");
    disk.worktree("Shop", "Elsewhere/Stock");
    disk.make("Notes");
    let shop = disk.text("Shop");

    for folder in ["Shop/.claude/worktrees/Till", "Elsewhere/Stock"] {
        let path = disk.text(folder);
        for spelling in spellings(&path) {
            let resolved = resolve(&mut local(), &spelling);
            assert_eq!(resolved, known(&shop, Some(path.clone())), "{spelling}");
        }
    }
    let notes = disk.text("Notes");
    for spelling in spellings(&notes) {
        assert_eq!(resolve(&mut local(), &spelling), guessed(&notes, None), "{spelling}");
    }
}

#[test]
fn every_spelling_of_a_deleted_folder_is_one_project() {
    let disk = Disk::new();
    let mut resolver = local();
    let notes = disk.text("Old/Notes");
    assert_eq!(resolve(&mut resolver, &notes), guessed(&notes, None));
    for spelling in spellings(&notes) {
        let (project, resolved) = project(&mut resolver, &spelling);
        assert_eq!(resolved, guessed(&notes, None), "{spelling}");
        assert_eq!(project.display_name, "Notes");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn folders_that_differ_in_case_are_different_where_case_matters() {
    let disk = Disk::new();
    let mut resolver = local();
    disk.make("shop");
    disk.make("Shop");
    for folder in ["shop", "Shop"] {
        assert_eq!(
            resolve(&mut resolver, &disk.text(folder)),
            guessed(disk.text(folder), None)
        );
    }
    for folder in ["till", "Till"] {
        assert_eq!(
            resolve(&mut resolver, &disk.text(folder)),
            guessed(disk.text(folder), None)
        );
    }
}

#[test]
fn a_repository_or_worktree_made_later_is_noticed() {
    let disk = Disk::new();
    disk.make("shop/src");
    let folder = disk.text("shop/src");
    let stock = disk.text("elsewhere/stock");
    let mut resolver = local();
    assert_eq!(resolve(&mut resolver, &folder), guessed(&folder, None));
    assert_eq!(resolve(&mut resolver, &stock), guessed(&stock, None));

    disk.repository("shop");
    disk.worktree("shop", "elsewhere/stock");

    let shop = disk.text("shop");
    assert_eq!(resolve(&mut resolver, &folder), known(&shop, None));
    assert_eq!(resolve(&mut resolver, &stock), known(&shop, Some(stock.clone())));
}

#[test]
fn a_known_repository_is_looked_up_once() {
    let disk = Disk::new();
    disk.repository("shop");
    let shop = disk.text("shop");
    let mut resolver = local();
    let before = resolve(&mut resolver, &shop);

    disk.remove("shop");

    assert_eq!(resolve(&mut resolver, &shop), before);
    assert_eq!(resolve(&mut local(), &shop), guessed(shop, None));
}

#[test]
fn a_session_without_a_known_start_gets_no_project_but_its_messages_get_their_host() {
    let mut batch = batch("/home/sam/shop");
    batch.sessions[0].start_directory = None;

    other().resolve(&mut batch);

    assert_eq!(batch.sessions[0].project, None);
    assert_eq!(batch.sessions[0].guessed_project, None);
    let location = batch.messages[0].location.as_ref().unwrap();
    assert_eq!(location.host.as_deref(), Some("nas"));
}

#[test]
fn a_path_recorded_in_wsl_is_translated_only_to_open_it() {
    let disk = Disk::new();
    disk.repository("home/sam/shop");
    disk.worktree("home/sam/shop", "home/sam/shop/.claude/worktrees/till");
    disk.worktree("home/sam/shop", "srv/stock");
    disk.as_linux(&["home/sam/shop/.claude/worktrees/till/.git", "srv/stock/.git"]);
    let shop = "/home/sam/shop";
    let mut resolver = disk.wsl();

    let (project, resolved) = project(&mut resolver, "/home/sam/shop/");
    assert_eq!(resolved, known(shop, None));
    assert_eq!(project.host.as_deref(), Some("ubuntu (WSL)"));
    for folder in ["/home/sam/shop/.claude/worktrees/till", "/srv/stock"] {
        let resolved = resolve(&mut resolver, folder);
        assert_eq!(resolved, known(shop, Some(folder.to_owned())));
    }
    let gone = "/home/sam/shop/.claude/worktrees/gone";
    assert_eq!(
        resolve(&mut resolver, &format!("{gone}/src")),
        guessed(shop, Some(gone.to_owned()))
    );
    assert_eq!(
        resolve(&mut resolver, "/home/sam/Shop-2"),
        guessed("/home/sam/Shop-2", None)
    );
}

#[test]
fn only_a_single_letter_under_mnt_is_a_windows_drive_in_wsl() {
    let disk = Disk::new();
    let mut resolver = disk.wsl();

    for folder in ["mnt/data/shop", "srv/d/shop"] {
        disk.repository(folder);
        let folder = format!("/{folder}");
        assert_eq!(resolve(&mut resolver, &folder), known(&folder, None));
    }
}

#[test]
fn a_name_that_windows_would_take_for_a_path_is_not_opened_in_wsl() {
    let disk = Disk::new();
    disk.repository("home/shop");
    let mut resolver = disk.wsl();

    for name in [r"home\shop", r"home/..\home\shop", "home/shop:x", r"C:\home"] {
        let directory = format!("/{name}");
        assert!(resolve(&mut resolver, &directory).is_guess, "{name}");
    }
}

#[cfg(windows)]
#[test]
fn a_windows_drive_is_found_where_wsl_mounts_it() {
    let disk = Disk::new();
    let windows = Disk::new();
    windows.repository("Shop");
    windows.worktree("Shop", "Stock");
    let mounted = |path: &str| {
        let path = path.replace('\\', "/");
        format!("/mnt/{}{}", path[..1].to_lowercase(), &path[2..])
    };
    let shop = mounted(&windows.text("Shop"));
    let stock = mounted(&windows.text("Stock"));
    windows.write("Stock/.git", format!("gitdir: {shop}/.git/worktrees/Stock\n"));
    let mut resolver = disk.wsl();

    assert_eq!(resolve(&mut resolver, &shop), known(&shop, None));
    assert_eq!(resolve(&mut resolver, &stock), known(&shop, Some(stock.clone())));
    assert_eq!(
        resolve(&mut resolver, &stock.replace("Stock", "stock")),
        known(&shop, Some(stock))
    );
}

#[test]
fn a_path_from_another_machine_is_never_looked_up_on_this_one() {
    let disk = Disk::new();
    disk.repository("shop");
    disk.worktree("shop", "stock");
    disk.make("shop/src");
    let mut resolver = other();

    for folder in ["shop/src", "stock"] {
        let folder = disk.text(folder);
        let (project, resolved) = project(&mut resolver, &folder);
        assert_eq!(resolved, guessed(folder, None));
        assert_eq!(project.host.as_deref(), Some("nas"));
    }
    assert_eq!(
        resolve(&mut resolver, "/home/sam/shop/.claude/worktrees/till/src"),
        guessed(
            "/home/sam/shop",
            Some("/home/sam/shop/.claude/worktrees/till".to_owned())
        )
    );
    assert_eq!(
        resolve(&mut resolver, r"C:\Code\shop\.claude\worktrees\till"),
        guessed(r"C:\Code\shop", Some(r"C:\Code\shop\.claude\worktrees\till".to_owned()))
    );
    assert_eq!(resolve(&mut resolver, "c:/code/SHOP/"), guessed(r"C:\Code\shop", None));
}

#[test]
fn a_share_ignores_case_unless_it_is_the_disk_of_a_wsl_distribution() {
    let mut resolver = other();
    let mut root_of = |folder: &str| resolve(&mut resolver, folder).root;

    assert_eq!(root_of(r"\\nas\code\Shop"), r"\\nas\code\Shop");
    assert_eq!(root_of(r"\\nas\code\SHOP"), r"\\nas\code\Shop");
    for folder in [r"\\wsl.localhost\Ubuntu\srv\Shop", r"\\wsl.localhost\Ubuntu\srv\shop"] {
        assert_eq!(root_of(folder), folder);
    }
}

#[test]
fn the_source_decides_whose_paths_it_records() {
    let host = |path: &str| Machine::at(Path::new(path)).host().map(str::to_owned);
    let ubuntu = Some("ubuntu (WSL)".to_owned());

    for path in [
        r"\\wsl.localhost\Ubuntu\home\sam\.claude",
        r"\\wsl$\Ubuntu\home\sam\.claude",
        r"\\WSL.LOCALHOST\ubuntu\home\sam\.claude",
        r"\\?\UNC\wsl.localhost\Ubuntu\home\sam\.claude",
    ] {
        assert_eq!(host(path), ubuntu, "{path}");
    }
    for path in [r"\\Ubuntu\home\sam\.claude", r"\\?\UNC\ubuntu\home\sam\.claude"] {
        assert_eq!(host(path).as_deref(), Some("ubuntu"), "{path}");
    }
    for path in [
        r"C:\Users\Sam\.claude",
        r"\\?\C:\Users\Sam\.claude",
        "/home/sam/.claude",
        ".claude",
    ] {
        assert_eq!(host(path), None, "{path}");
    }
    let here = tempfile::tempdir().unwrap();
    assert_eq!(Machine::of_source(here.path()).unwrap().host(), None);
}

#[test]
fn a_path_has_one_text_whatever_its_slashes_dots_and_drive_letter() {
    for (recorded, text) in [
        ("/", Some("/")),
        ("//home///sam/./shop/", Some("/home/sam/shop")),
        ("/home/sam/../../../srv", Some("/srv")),
        (r"/home/sam\shop", Some(r"/home/sam\shop")),
        ("c:", Some(r"C:\")),
        (r"c:\", Some(r"C:\")),
        (r"c:/dev\\shop\", Some(r"C:\dev\shop")),
        (r"\\?\c:\dev", Some(r"C:\dev")),
        (r"\\nas\code\", Some(r"\\nas\code")),
        (r"\\nas\code\shop/till", Some(r"\\nas\code\shop\till")),
        (r"\\?\UNC\nas\code\shop", Some(r"\\nas\code\shop")),
        (r"\\wsl$\Ubuntu\home", Some(r"\\wsl.localhost\Ubuntu\home")),
        (r"\\?\Volume{5e55}\dev", None),
        (r"\\.\C:\dev", None),
        ("shop", None),
        ("cd:/shop", None),
        ("", None),
    ] {
        let folder = Folder::parse(recorded);
        assert_eq!(folder.map(|folder| folder.to_string()).as_deref(), text, "{recorded}");
    }
}

#[cfg(windows)]
#[test]
fn slashes_and_backslashes_are_the_same_on_windows() {
    let read = |path| Machine::Local.read(path).map(|folder| folder.to_string());

    assert_eq!(read("//nas/code/shop").as_deref(), Some(r"\\nas\code\shop"));
    assert_eq!(read("/code/shop"), None);
}

#[test]
fn a_project_at_the_top_of_a_disk_is_named_after_it() {
    for (directory, name) in [
        ("/", "/"),
        (r"D:\", r"D:\"),
        (r"\\nas\code", r"\\nas\code"),
        ("/srv/.git", ".git"),
    ] {
        assert_eq!(project(&mut other(), directory).0.display_name, name);
    }
}
