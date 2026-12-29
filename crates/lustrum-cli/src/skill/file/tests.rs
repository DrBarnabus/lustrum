use std::{
    cell::Cell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Barrier},
    time::SystemTime,
};

use proptest::{collection::vec, prelude::*};
use tempfile::TempDir;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Folder,
    File(Vec<u8>, SystemTime),
    Link(PathBuf),
}

/// Everything inside a folder, without following links.
fn everything_in(folder: &Path) -> BTreeMap<PathBuf, Entry> {
    let mut entries = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(next) = folders.pop() {
        for path in fs::read_dir(next).unwrap().map(|entry| entry.unwrap().path()) {
            let metadata = path.symlink_metadata().unwrap();
            let entry = if metadata.is_symlink() {
                Entry::Link(fs::read_link(&path).unwrap())
            } else if metadata.is_dir() {
                folders.push(path.clone());
                Entry::Folder
            } else {
                Entry::File(fs::read(&path).unwrap(), metadata.modified().unwrap())
            };
            entries.insert(path.strip_prefix(folder).unwrap().to_owned(), entry);
        }
    }
    entries
}

/// A source with files of somebody else.
struct Source(TempDir);

impl Source {
    fn new() -> Self {
        let source = Self(tempfile::tempdir().unwrap());
        source.write("settings.json", "{}\n");
        source.write("projects/orchard/notes.md", "made up\n");
        source
    }

    fn with_skills() -> Self {
        let source = Self::new();
        source.write("skills/prune/SKILL.md", "made up\n");
        source.write("skills/notes.txt", "made up\n");
        source
    }

    /// One that has this as its `SKILL.md` of Lustrum.
    fn holding(content: impl AsRef<[u8]>) -> Self {
        let source = Self::with_skills();
        source.write("skills/lustrum/SKILL.md", content);
        source
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn at(&self, path: &str) -> PathBuf {
        // `mklink` only takes the separators of Windows.
        self.path().join(Path::new(path).components().collect::<PathBuf>())
    }

    fn file(&self) -> PathBuf {
        path_in(self.path())
    }

    fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn install(&self) -> Result<Outcome, Problem> {
        install(self.path(), &text())
    }

    fn everything(&self) -> BTreeMap<PathBuf, Entry> {
        everything_in(self.path())
    }

    /// Everything but what may be changed.
    fn everything_else(&self) -> BTreeMap<PathBuf, Entry> {
        let mut entries = self.everything();
        for own in ["skills", "skills/lustrum", "skills/lustrum/SKILL.md"] {
            entries.remove(Path::new(own));
        }
        entries
    }
}

fn found(source: &Path) -> Result<SourceFolder, Problem> {
    reach(vec![source.to_owned()]).pop().unwrap()
}

fn install(source: &Path, text: &str) -> Result<Outcome, Problem> {
    super::install(&found(source)?, text)
}

fn uninstall(source: &Path) -> Result<Outcome, Problem> {
    super::uninstall(&found(source)?)
}

fn text() -> String {
    crate::skill::text::text()
}

/// As a version that had a text of its own for WSL wrote it.
fn older_of_wsl() -> &'static str {
    "---\nname: lustrum\n---\n\nRun `lustrum.exe guide`.\n<!-- Lustrum's, unless edited: a20e857d025ccbc7 -->\n"
}

/// The last line is that of the text before it.
fn older() -> &'static str {
    "---\nname: lustrum\n---\n\nMade up.\n<!-- Lustrum's, unless edited: 71fe4e0ec58b22db -->\n"
}

#[track_caller]
fn assert_in_the_way(result: Result<Outcome, Problem>, path: &Path, obstacle: Obstacle) {
    match result {
        Err(Problem::InTheWay(found, why)) => assert_eq!((found.as_path(), why), (path, obstacle)),
        other => panic!("{other:?}"),
    }
}

/// Neither command changes anything, and both say why.
#[track_caller]
fn assert_left_alone(source: &Source, path: &Path, obstacle: Obstacle) {
    let before = source.everything();

    assert_in_the_way(source.install(), path, obstacle);
    assert_eq!(source.everything(), before);

    assert_in_the_way(uninstall(source.path()), path, obstacle);
    assert_eq!(source.everything(), before);
}

/// On Windows it is a junction, which needs no right that a test may lack.
fn link_to_folder(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "mklink", "/J"]).arg(link).arg(target);
        assert!(command.output().unwrap().status.success());
    }
}

#[test]
fn the_install_scripts_look_for_the_skill_where_it_is_put() {
    let file = path_in(Path::new(""));
    let parts: Vec<_> = file.iter().map(|part| part.to_str().unwrap()).collect();

    assert!(include_str!("../../../../../scripts/install.sh").contains(&parts.join("/")));
    assert!(include_str!("../../../../../scripts/install.ps1").contains(&parts.join("\\")));
}

#[test]
fn installing_adds_one_file_and_uninstalling_leaves_what_was_there() {
    for source in [Source::new(), Source::with_skills()] {
        let before = source.everything();
        let others = source.everything_else();

        assert_eq!(source.install().unwrap(), Outcome::Installed);

        assert_eq!(fs::read_to_string(source.file()).unwrap(), text());
        assert_eq!(source.everything_else(), others);

        assert_eq!(uninstall(source.path()).unwrap(), Outcome::Removed);

        assert!(source.at("skills").is_dir());
        let mut after = source.everything();
        if !before.contains_key(Path::new("skills")) {
            after.remove(Path::new("skills"));
        }
        assert_eq!(after, before);
    }
}

#[test]
fn what_is_up_to_date_is_not_written_again() {
    for current in [text(), text().replace('\n', "\r\n"), format!("\u{feff}{}", text())] {
        let source = Source::holding(current);
        let before = source.everything();

        assert_eq!(source.install().unwrap(), Outcome::UpToDate);

        assert_eq!(source.everything(), before);
    }
}

#[test]
fn an_unedited_copy_of_any_version_is_replaced_and_removed() {
    for own in [
        older().to_owned(),
        older().replace('\n', "\r\n"),
        format!("\u{feff}{}", older()),
        older_of_wsl().to_owned(),
    ] {
        let source = Source::holding(&own);
        let others = source.everything_else();

        assert_eq!(source.install().unwrap(), Outcome::Updated, "{own:?}");

        assert_eq!(fs::read_to_string(source.file()).unwrap(), text());
        assert_eq!(source.everything_else(), others);

        fs::write(source.file(), &own).unwrap();
        assert_eq!(uninstall(source.path()).unwrap(), Outcome::Removed, "{own:?}");

        assert!(!source.at("skills/lustrum").exists());
        assert_eq!(source.everything_else(), others);
    }
}

#[test]
fn removing_what_is_not_installed_changes_nothing() {
    let with_an_empty_folder = Source::with_skills();
    fs::create_dir(with_an_empty_folder.at("skills/lustrum")).unwrap();
    let with_a_file_for_skills = Source::new();
    with_a_file_for_skills.write("skills", "made up\n");
    for source in [
        Source::new(),
        Source::with_skills(),
        with_an_empty_folder,
        with_a_file_for_skills,
    ] {
        let before = source.everything();

        assert_eq!(uninstall(source.path()).unwrap(), Outcome::NotInstalled);

        assert_eq!(source.everything(), before);
    }
}

#[test]
fn what_somebody_keeps_beside_the_skill_stays() {
    let source = Source::holding(older());
    source.write("skills/lustrum/notes.md", "made up\n");
    let others = source.everything_else();

    assert_eq!(source.install().unwrap(), Outcome::Updated);
    assert_eq!(source.everything_else(), others);

    assert_eq!(uninstall(source.path()).unwrap(), Outcome::Removed);
    assert_eq!(source.everything_else(), others);
    assert!(source.at("skills/lustrum").is_dir() && !source.file().exists());
}

#[test]
fn a_file_by_somebody_else_or_with_an_edit_is_left_alone() {
    for theirs in [
        String::new(),
        "# My own skill\n".to_owned(),
        text().replace("cost", "price"),
        format!("{}My own line.\n", text()),
        older().replace("Made up", "Edited"),
        text().repeat(2000),
    ] {
        let source = Source::holding(&theirs);

        assert_left_alone(&source, &source.file(), Obstacle::NotOwnOrEdited);
    }
}

#[test]
fn what_follows_the_most_that_is_read_is_noticed() {
    let length_of_last_line = text::last_line_for(b"").len();
    let body = "-".repeat(MOST_BYTES as usize - length_of_last_line - 1) + "\n";
    let longest = body.clone() + &text::last_line_for(body.as_bytes());
    assert_eq!(longest.len() as u64, MOST_BYTES);

    let source = Source::holding(format!("{longest}My own notes.\n"));
    assert_left_alone(&source, &source.file(), Obstacle::NotOwnOrEdited);

    source.write("skills/lustrum/SKILL.md", longest);
    assert_eq!(uninstall(source.path()).unwrap(), Outcome::Removed);
}

#[test]
fn a_copy_that_somebody_made_read_only_is_left_alone() {
    let source = Source::holding(older());
    let mut permissions = source.file().metadata().unwrap().permissions();
    let writable = permissions.clone();
    permissions.set_readonly(true);
    fs::set_permissions(source.file(), permissions.clone()).unwrap();

    assert_left_alone(&source, &source.file(), Obstacle::ReadOnly);

    fs::set_permissions(source.file(), writable.clone()).unwrap();
    fs::write(source.file(), text()).unwrap();
    fs::set_permissions(source.file(), permissions).unwrap();
    assert_eq!(source.install().unwrap(), Outcome::UpToDate);
    fs::set_permissions(source.file(), writable).unwrap();
}

#[test]
fn a_folder_in_the_place_of_the_file_is_left_alone() {
    let source = Source::with_skills();
    source.write("skills/lustrum/SKILL.md/notes.md", "made up\n");

    assert_left_alone(&source, &source.file(), Obstacle::NotAFile);
}

#[test]
fn a_file_in_the_place_of_the_folder_is_left_alone() {
    let source = Source::with_skills();
    source.write("skills/lustrum", "made up\n");

    assert_left_alone(&source, &source.at("skills/lustrum"), Obstacle::NotAFolder);
}

#[test]
fn a_file_in_the_place_of_all_skills_is_left_alone() {
    let source = Source::new();
    source.write("skills", "made up\n");
    let before = source.everything();

    assert_in_the_way(source.install(), &source.at("skills"), Obstacle::NotAFolder);

    assert_eq!(source.everything(), before);
}

#[test]
fn a_link_in_the_place_of_the_folder_is_left_alone() {
    let elsewhere = Source::new();
    elsewhere.write("SKILL.md", older());
    let source = Source::with_skills();
    link_to_folder(elsewhere.path(), &source.at("skills/lustrum"));
    let before = elsewhere.everything();

    assert_left_alone(&source, &source.at("skills/lustrum"), Obstacle::Link);

    assert_eq!(elsewhere.everything(), before);
}

#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_the_file_is_left_alone() {
    let elsewhere = Source::new();
    elsewhere.write("SKILL.md", older());
    let source = Source::with_skills();
    fs::create_dir(source.at("skills/lustrum")).unwrap();
    std::os::unix::fs::symlink(elsewhere.at("SKILL.md"), source.file()).unwrap();
    let before = elsewhere.everything();

    assert_left_alone(&source, &source.file(), Obstacle::Link);

    assert_eq!(elsewhere.everything(), before);
}

#[test]
fn the_source_and_the_folder_of_all_skills_can_be_links() {
    let (source, dotfiles, links) = (Source::new(), Source::new(), tempfile::tempdir().unwrap());
    link_to_folder(dotfiles.path(), &source.at("skills"));
    let link = links.path().join("claude");
    link_to_folder(source.path(), &link);
    let (before, others) = (source.everything(), dotfiles.everything());

    assert_eq!(install(&link, &text()).unwrap(), Outcome::Installed);
    assert_eq!(fs::read_to_string(dotfiles.at("lustrum/SKILL.md")).unwrap(), text());
    assert_eq!(install(&link, &text()).unwrap(), Outcome::UpToDate);
    assert_eq!(uninstall(&link).unwrap(), Outcome::Removed);

    assert_eq!(source.everything(), before);
    assert_eq!(dotfiles.everything(), others);
}

#[test]
fn a_link_for_all_skills_that_leads_nowhere_is_left_alone() {
    let (source, gone) = (Source::new(), tempfile::tempdir().unwrap());
    link_to_folder(gone.path(), &source.at("skills"));
    gone.close().unwrap();
    let before = source.everything();

    assert_in_the_way(source.install(), &source.at("skills"), Obstacle::DeadLink);
    assert_eq!(uninstall(source.path()).unwrap(), Outcome::NotInstalled);

    assert_eq!(source.everything(), before);
}

/// A source that answers as one inside WSL does, and whose links are those of this machine.
fn inside_wsl(source: &Source, path: &str) -> SourceFolder {
    SourceFolder {
        path: source.path().to_owned(),
        real: PathBuf::from(format!(r"\\wsl.localhost\Ubuntu{}", path.replace('/', r"\"))),
    }
}

/// A link to a folder that is gone looks like a link of WSL that Windows can't follow.
fn link_that_cannot_be_followed(link: &Path) {
    let target = tempfile::tempdir().unwrap();
    link_to_folder(target.path(), link);
    target.close().unwrap();
}

#[test]
fn inside_wsl_a_link_that_cannot_be_followed_is_left_alone_and_said_to_be_one() {
    for link in ["skills", "skills/lustrum", "skills/lustrum/SKILL.md"] {
        let source = Source::new();
        fs::create_dir_all(source.at(link).parent().unwrap()).unwrap();
        link_that_cannot_be_followed(&source.at(link));
        let before = source.everything();
        let folder = inside_wsl(&source, "/home/me/.claude");

        for (goal, result) in [
            (Goal::Install, super::install(&folder, &text())),
            (Goal::Uninstall, super::uninstall(&folder)),
        ] {
            let Err(problem @ Problem::LinkInWsl { .. }) = result else {
                panic!("{link}, {goal:?}: {result:?}");
            };
            assert_eq!(
                problem.to_string(),
                format!(
                    "{} is a link inside WSL that Windows programs can't follow, so it was left as it is",
                    source.at(link).display()
                )
            );
            let step = match goal {
                Goal::Install => {
                    "To install or update the skill, run this inside WSL. It replaces any SKILL.md that is there, because \
                     Lustrum can't see whether that was edited: skill=$(lustrum.exe skill print) && mkdir -p \
                     '/home/me/.claude/skills/lustrum' && printf '%s\\n' \"$skill\" > \
                     '/home/me/.claude/skills/lustrum/SKILL.md'"
                }
                Goal::Uninstall => {
                    "To remove the skill, delete '/home/me/.claude/skills/lustrum/SKILL.md' inside WSL, if it is there."
                }
            };
            assert_eq!(problem.next_step(), step);
        }

        assert_eq!(source.everything(), before);
    }
}

#[test]
fn a_path_inside_wsl_is_quoted_for_the_shell() {
    let source = Source::new();
    link_that_cannot_be_followed(&source.at("skills"));

    let problem = super::install(&inside_wsl(&source, "/srv/me's agents"), &text()).unwrap_err();

    assert!(
        problem
            .next_step()
            .contains(r"mkdir -p '/srv/me'\''s agents/skills/lustrum' && "),
        "{}",
        problem.next_step()
    );
}

#[test]
fn inside_wsl_a_link_that_can_be_followed_is_treated_as_anywhere() {
    let (source, dotfiles) = (Source::new(), Source::new());
    link_to_folder(dotfiles.path(), &source.at("skills"));
    let folder = inside_wsl(&source, "/home/me/.claude");

    assert_eq!(super::install(&folder, &text()).unwrap(), Outcome::Installed);
    assert_eq!(super::uninstall(&folder).unwrap(), Outcome::Removed);

    link_to_folder(dotfiles.path(), &source.at("skills/lustrum"));
    let result = super::install(&folder, &text());
    assert_in_the_way(result, &source.at("skills/lustrum"), Obstacle::Link);
}

#[test]
fn a_source_that_is_not_there_is_never_created() {
    let around = Source::new();
    let before = around.everything();
    for missing in ["gone", "gone/deeper", "settings.json"] {
        let missing = around.at(missing);

        assert!(matches!(install(&missing, &text()), Err(Problem::Source(..))));
        assert!(matches!(uninstall(&missing), Err(Problem::Source(..))));

        assert_eq!(around.everything(), before);
    }
}

#[test]
fn all_sources_are_looked_for_at_once_and_answer_in_their_order() {
    let sources = ["a", "b", "c"].map(PathBuf::from).to_vec();
    let all_asked = Arc::new(Barrier::new(sources.len()));

    let reached = reach_within(Duration::from_secs(60), sources.clone(), move |path| {
        all_asked.wait();
        Ok(SourceFolder {
            real: path.clone(),
            path,
        })
    });

    let reached: Vec<_> = reached.into_iter().map(|folder| folder.unwrap().path).collect();
    assert_eq!(reached, sources);
}

#[test]
fn a_source_that_never_answers_is_given_up_on_and_the_others_are_reached() {
    let (first, last) = (Source::new(), Source::new());
    let sources = vec![first.path().to_owned(), "hanging".into(), last.path().to_owned()];

    let reached = reach_within(Duration::from_secs(1), sources, |path| {
        while path.ends_with("hanging") {
            thread::park();
        }
        SourceFolder::find(path)
    });

    assert!(
        matches!(
            reached.as_slice(),
            [Ok(_), Err(Problem::Source(path, error)), Ok(_)]
                if path.ends_with("hanging") && error.kind() == ErrorKind::TimedOut
        ),
        "{reached:?}"
    );
}

#[test]
fn a_source_that_is_a_link_says_where_it_leads() {
    let (source, links) = (Source::new(), tempfile::tempdir().unwrap());
    let link = links.path().join("claude");
    link_to_folder(source.path(), &link);

    let folder = found(&link).unwrap();

    assert_eq!(folder.real, source.path().canonicalize().unwrap());
}

#[test]
fn nothing_is_left_behind_if_the_skill_cannot_be_written() {
    for source in [Source::new(), Source::with_skills(), Source::holding(older())] {
        let before = source.everything();

        let result = install_with(&found(source.path()).unwrap(), &text(), |folder, _| {
            drop(write_beside(folder, "half of")?);
            Err(ErrorKind::StorageFull.into())
        });

        assert!(matches!(result, Err(Problem::Failed("written", ..))), "{result:?}");
        assert_eq!(source.everything(), before);
    }
}

#[cfg(windows)]
#[test]
fn a_new_file_that_a_program_keeps_says_what_is_wrong() {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ_AND_WRITE: u32 = 3;
    const ERROR_SHARING_VIOLATION: i32 = 32;

    let source = Source::with_skills();
    let mut open = None;

    let result = install_with(&found(source.path()).unwrap(), &text(), |folder, text| {
        let new = write_beside(folder, text)?;
        let mut options = File::options();
        options.read(true).share_mode(FILE_SHARE_READ_AND_WRITE);
        open = Some(options.open(&new)?);
        Ok(new)
    });

    let Err(Problem::Failed("written", _, error)) = result else {
        panic!("{result:?}");
    };
    assert_eq!(error.raw_os_error(), Some(ERROR_SHARING_VIOLATION), "{error}");
    assert!(!source.file().exists());
    drop(open);
}

#[test]
fn what_somebody_does_while_the_skill_is_written_is_kept() {
    for source in [Source::new(), Source::holding(older())] {
        let others = source.everything_else();

        let result = install_with(&found(source.path()).unwrap(), &text(), |folder, text| {
            let new = write_beside(folder, text)?;
            fs::write(folder.join(FILE_NAME), "my own\n")?;
            Ok(new)
        });

        assert_in_the_way(result, &source.file(), Obstacle::NotOwnOrEdited);
        assert_eq!(fs::read_to_string(source.file()).unwrap(), "my own\n");
        assert_eq!(source.everything_else(), others);
    }
}

#[test]
fn a_skill_that_another_install_wrote_meanwhile_counts() {
    for (theirs, outcome) in [(text(), Outcome::UpToDate), (older().to_owned(), Outcome::Updated)] {
        let source = Source::new();

        let result = install_with(&found(source.path()).unwrap(), &text(), |folder, text| {
            let new = write_beside(folder, text)?;
            fs::write(folder.join(FILE_NAME), &theirs)?;
            Ok(new)
        });

        assert_eq!(result.unwrap(), outcome);
        assert_eq!(fs::read_to_string(source.file()).unwrap(), text());
        assert_eq!(fs::read_dir(source.at("skills/lustrum")).unwrap().count(), 1);
    }
}

#[test]
fn a_skill_that_is_deleted_while_it_is_replaced_is_not_written_again() {
    let source = Source::holding(older());

    let result = install_with(&found(source.path()).unwrap(), &text(), |folder, text| {
        fs::remove_file(folder.join(FILE_NAME))?;
        write_beside(folder, text)
    });

    assert!(matches!(result, Err(Problem::Failed("written", ..))), "{result:?}");
    assert_eq!(fs::read_dir(source.at("skills/lustrum")).unwrap().count(), 0);
}

#[test]
fn a_folder_that_appears_before_it_is_created_is_used_if_it_is_a_folder() {
    let source = Source::new();
    let path = source.at("lustrum");
    let appearing = |create: fn(&Path) -> io::Result<()>| {
        let has_looked = Cell::new(false);
        NewFolder::unless(&path, |path| {
            if has_looked.replace(true) {
                return is_own_folder(path);
            }
            create(path).unwrap();
            Ok(false)
        })
    };

    assert!(matches!(appearing(|path| fs::create_dir(path)), Ok(None)));
    assert!(path.is_dir());
    fs::remove_dir(&path).unwrap();

    let result = appearing(|path| fs::write(path, "my own\n"));
    assert!(matches!(result, Err(Problem::InTheWay(_, Obstacle::NotAFolder))));
    assert_eq!(fs::read_to_string(&path).unwrap(), "my own\n");
}

#[test]
fn installs_at_the_same_time_all_succeed() {
    const INSTALLS: usize = 8;

    let source = Source::new();
    let others = source.everything_else();
    let all_ready = Barrier::new(INSTALLS);

    let outcomes: Vec<_> = thread::scope(|scope| {
        let installs: Vec<_> = (0..INSTALLS)
            .map(|_| {
                scope.spawn(|| {
                    let folder = found(source.path()).unwrap();
                    all_ready.wait();
                    super::install(&folder, &text()).unwrap()
                })
            })
            .collect();
        installs.into_iter().map(|install| install.join().unwrap()).collect()
    });

    let count = |wanted| outcomes.iter().filter(|outcome| **outcome == wanted).count();
    assert_eq!((count(Outcome::Installed), count(Outcome::UpToDate)), (1, INSTALLS - 1));
    assert_eq!(fs::read_to_string(source.file()).unwrap(), text());
    assert_eq!(source.everything_else(), others);
}

#[test]
fn what_an_install_that_was_cut_short_left_is_removed_with_the_skill() {
    for has_skill in [true, false] {
        let source = Source::with_skills();
        let before = source.everything();
        source.write("skills/lustrum/.lustrum-a1B2c3.new", "half of");
        let expected = if has_skill {
            source.write("skills/lustrum/SKILL.md", older());
            Outcome::Removed
        } else {
            Outcome::NotInstalled
        };

        assert_eq!(uninstall(source.path()).unwrap(), expected);

        assert_eq!(source.everything(), before);
    }
}

#[test]
fn only_files_with_exactly_the_name_of_an_unfinished_one_are_removed() {
    let elsewhere = Source::new();
    let source = Source::holding(older());
    for theirs in [
        ".lustrum-a1B2c.new",
        ".lustrum-a1B2c34.new",
        ".lustrum-a1B2c-.new",
        ".lustrum-a1B2c3.new.md",
        ".lustrum-a1B2c3",
        "lustrum-a1B2c3.new",
        "a.lustrum-a1B2c3.new",
        ".lustrum-folder.new/notes.md",
    ] {
        source.write(&format!("skills/lustrum/{theirs}"), "made up\n");
    }
    link_to_folder(elsewhere.path(), &source.at("skills/lustrum/.lustrum-linked.new"));
    let (others, linked) = (source.everything_else(), elsewhere.everything());

    assert_eq!(uninstall(source.path()).unwrap(), Outcome::Removed);

    assert_eq!(source.everything_else(), others);
    assert_eq!(elsewhere.everything(), linked);
}

#[test]
fn a_copy_that_somebody_reads_is_replaced() {
    let source = Source::holding(older());
    let reader = File::open(source.file()).unwrap();

    assert_eq!(source.install().unwrap(), Outcome::Updated);

    assert_eq!(io::read_to_string(reader).unwrap(), older());
    assert_eq!(fs::read_to_string(source.file()).unwrap(), text());
}

#[cfg(windows)]
#[test]
fn a_copy_that_a_program_keeps_to_itself_stays() {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 1;

    let source = Source::holding(older());
    let before = source.everything();
    let open = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(source.file())
        .unwrap();

    for (result, what) in [(source.install(), "written"), (uninstall(source.path()), "deleted")] {
        assert!(
            matches!(&result, Err(Problem::Failed(failed, ..)) if *failed == what),
            "{result:?}"
        );
        assert_eq!(source.everything(), before);
    }
    drop(open);
}

#[test]
fn what_cannot_be_looked_at_is_not_taken_for_missing() {
    // No system can look for a name with this character.
    let path = Path::new("made\0up");

    for result in [
        is_skills_folder(path).map(drop),
        is_own_folder(path).map(drop),
        own_copy(path).map(drop),
    ] {
        assert!(matches!(result, Err(Problem::Failed("read", ..))), "{result:?}");
    }
}

#[cfg(windows)]
#[test]
fn a_folder_that_a_program_keeps_is_said_to_stay() {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ_AND_WRITE: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

    let source = Source::holding(older());
    let folder = source.at("skills/lustrum");
    let open = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ_AND_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&folder)
        .unwrap();

    let result = uninstall(source.path());

    let expected = "deleted, although the skill in it was";
    assert!(
        matches!(&result, Err(Problem::Failed(what, path, _)) if *what == expected && *path == folder),
        "{result:?}"
    );
    assert!(folder.is_dir() && !source.file().exists());
    drop(open);
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_to_stays_as_it_is() {
    use std::os::unix::fs::PermissionsExt;

    let allow = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    for (source, folder) in [
        (Source::with_skills(), "skills"),
        (Source::holding(older()), "skills/lustrum"),
    ] {
        let folder = source.at(folder);
        let before = source.everything();
        allow(&folder, 0o555);
        // Root may write anywhere.
        let may_write_anywhere = fs::write(folder.join("probe"), "").is_ok();

        let results = [source.install(), uninstall(source.path())];

        allow(&folder, 0o755);
        if may_write_anywhere {
            return;
        }
        assert!(matches!(results[0], Err(Problem::Failed(..))), "{results:?}");
        let was_installed = before.contains_key(Path::new("skills/lustrum"));
        assert_eq!(
            matches!(results[1], Err(Problem::Failed(..))),
            was_installed,
            "{results:?}"
        );
        assert_eq!(source.everything(), before);
    }
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_is_left_alone() {
    use std::os::unix::fs::PermissionsExt;

    let source = Source::holding(older());
    let allow = |mode| fs::set_permissions(source.file(), fs::Permissions::from_mode(mode)).unwrap();
    allow(0o200);
    if File::open(source.file()).is_ok() {
        // Root may read anything.
        return;
    }

    let results = [source.install(), uninstall(source.path())];

    allow(0o600);
    for result in results {
        assert!(matches!(result, Err(Problem::Failed("read", ..))), "{result:?}");
    }
    assert_eq!(fs::read_to_string(source.file()).unwrap(), older());
}

#[cfg(unix)]
#[test]
fn the_skill_has_ordinary_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let mode_of = |path: &Path| path.metadata().unwrap().permissions().mode();
    let source = Source::with_skills();
    source.install().unwrap();

    assert_eq!(mode_of(&source.file()), mode_of(&source.at("skills/notes.txt")));
    assert_eq!(
        mode_of(&source.at("skills/lustrum")),
        mode_of(&source.at("skills/prune"))
    );
}

#[test]
fn every_problem_says_what_to_do_next() {
    let path = || PathBuf::from("made up");
    for problem in [
        Problem::Source(path(), ErrorKind::NotFound.into()),
        Problem::InTheWay(path(), Obstacle::Link),
        Problem::InTheWay(path(), Obstacle::ReadOnly),
        Problem::Failed("written", path(), ErrorKind::PermissionDenied.into()),
    ] {
        assert!(problem.to_string().starts_with("made up "), "{problem}");
        assert!(problem.next_step().ends_with("run this again."), "{problem}");
    }
}

/// What a file may hold: a copy of the skill with some bytes replaced, or anything.
fn content() -> impl Strategy<Value = Vec<u8>> {
    let edited =
        (any::<prop::sample::Index>(), 0_usize..3, vec(any::<u8>(), 0..3)).prop_map(|(start, removed, added)| {
            let mut content = older().as_bytes().to_vec();
            let start = start.index(content.len() + 1);
            let end = content.len().min(start + removed);
            content.splice(start..end, added);
            content
        });
    prop_oneof![edited, vec(any::<u8>(), 0..200)]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    #[test]
    fn whatever_else_the_file_holds_is_never_lost(content in content()) {
        let with_plain_endings = content.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&content);
        let with_plain_endings = String::from_utf8_lossy(with_plain_endings).replace("\r\n", "\n");
        prop_assume!(with_plain_endings != older());
        let source = Source::holding(&content);
        let before = source.everything();

        prop_assert!(source.install().is_err());
        prop_assert_eq!(source.everything(), before.clone());
        prop_assert!(uninstall(source.path()).is_err());
        prop_assert_eq!(source.everything(), before);
    }
}
