use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::{
    commands::{installation_with_sources, run, shown_in_a_terminal},
    failure_of,
    installation::Installation,
    success_of,
};

const MISSING_FOLDER_ADVICE: &str = "Check the source's path, and that what it is on is running, then run this again.";

/// The content of every file, and `None` for a folder.
type Everything = BTreeMap<PathBuf, Option<Vec<u8>>>;

fn everything_in(folder: &Path) -> Everything {
    let mut entries = Everything::new();
    for path in fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
        if path.is_dir() {
            entries.extend(everything_in(&path));
            entries.insert(path, None);
        } else {
            let content = fs::read(&path).unwrap();
            entries.insert(path, Some(content));
        }
    }
    entries
}

fn skill_in(installation: &Installation, source_folder: &str) -> PathBuf {
    installation
        .folder(source_folder)
        .join("skills")
        .join("lustrum")
        .join("SKILL.md")
}

fn printed(installation: &Installation) -> String {
    success_of(&run(installation, &["skill", "print"]))
}

/// What a command printed, and its error, although it failed for some source.
#[track_caller]
fn partly_failed(installation: &Installation, arguments: &[&str]) -> (String, String) {
    let output = run(installation, arguments);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

pub fn the_skill_is_printed_without_the_service() {
    let installation = Installation::new();

    let skill = printed(&installation);

    assert!(
        skill.starts_with("---\nname: lustrum\n") && skill.ends_with(" -->\n"),
        "{skill}"
    );
    assert!(skill.contains("`lustrum session`"), "{skill}");
    assert_eq!(installation.starts(), 0);
}

pub fn the_skill_of_a_source_is_printed_as_it_is_installed() {
    let installation = installation_with_sources();

    let skill = success_of(&run(&installation, &["skill", "print", "--source", "home"]));
    success_of(&run(&installation, &["skill", "install", "--source", "home"]));

    assert_eq!(skill, printed(&installation));
    let of_one_out_of_reach = run(&installation, &["skill", "print", "--source", "shed"]);
    assert_eq!(success_of(&of_one_out_of_reach), skill);
    assert_eq!(fs::read_to_string(skill_in(&installation, "claude")).unwrap(), skill);
}

pub fn the_skill_is_installed_updated_and_removed_in_compact_text() {
    let installation = Installation::collecting();
    let claude = installation.folder("claude");
    fs::create_dir_all(claude.join("projects")).unwrap();
    fs::write(claude.join("settings.json"), "{}\n").unwrap();
    let before = everything_in(&claude);
    let file = skill_in(&installation, "claude");
    let shown = file.display();

    for (command, expected) in [
        ("uninstall", "not installed"),
        ("install", "installed"),
        ("install", "up to date"),
        ("uninstall", "removed"),
    ] {
        let text = success_of(&run(&installation, &["skill", command]));

        assert_eq!(text, format!("default: {expected}, {shown}\n"));
        let mut after = everything_in(&claude);
        if expected == "installed" || expected == "up to date" {
            assert_eq!(
                after.remove(&file).unwrap().unwrap(),
                printed(&installation).into_bytes()
            );
            assert_eq!(after.remove(file.parent().unwrap()), Some(None));
        }
        after.remove(&claude.join("skills"));
        assert_eq!(after, before, "{command}");
    }
}

pub fn changes_to_the_skill_as_json_have_these_fields() {
    let installation = installation_with_sources();
    let (home, shed) = (skill_in(&installation, "claude"), skill_in(&installation, "missing"));

    for (command, name, outcome) in [
        ("install", "skill_install", "installed"),
        ("uninstall", "skill_uninstall", "removed"),
    ] {
        let (text, error) = partly_failed(&installation, &["skill", command, "--json"]);

        assert_eq!(text.lines().count(), 1, "{text}");
        let mut changes: Value = serde_json::from_str(&text).unwrap();
        let message = changes
            .pointer_mut(&format!("/{name}/sources/1/problem/message"))
            .unwrap()
            .take();
        let message = message.as_str().unwrap();
        assert!(
            message.starts_with(&format!(
                "{} can't be reached: ",
                installation.folder("missing").display()
            )),
            "{message}"
        );
        let expected = json!({
            "schema_version": 1,
            name: {"sources": [
                {"source": "home", "file": home, "outcome": outcome, "problem": null},
                {
                    "source": "shed",
                    "file": shed,
                    "outcome": "failed",
                    "problem": {"message": null, "next_step": MISSING_FOLDER_ADVICE},
                },
            ]},
        });
        assert_eq!(changes, expected);
        assert!(error.contains(" for shed\n"), "{error}");
    }
}

pub fn a_source_that_fails_keeps_no_other_from_its_skill() {
    let installation = Installation::collecting();
    let mut config = String::new();
    for (name, folder) in [("shed", "missing"), ("home", "claude"), ("barn", "other")] {
        let folder = installation.folder(folder);
        config += &format!("[[source]]\nname = '{name}'\npath = '{}'\n", folder.display());
    }
    fs::write(installation.folder("config.toml"), config).unwrap();
    for folder in ["claude", "other"] {
        fs::create_dir(installation.folder(folder)).unwrap();
    }

    let (text, error) = partly_failed(&installation, &["skill", "install"]);

    let (failed, installed) = text.split_once('\n').unwrap();
    assert!(
        failed.starts_with("shed: failed. ") && failed.ends_with(MISSING_FOLDER_ADVICE),
        "{text}"
    );
    let expected = [("home", "claude"), ("barn", "other")]
        .map(|(name, folder)| format!("{name}: installed, {}\n", skill_in(&installation, folder).display()));
    assert_eq!(installed, expected.concat());
    assert_eq!(
        error,
        "error: the skill couldn't be installed for shed\nThe output says why, and what to do.\n"
    );
    assert!(!installation.folder("missing").exists());

    let one = success_of(&run(&installation, &["skill", "uninstall", "--source", "barn"]));
    assert!(one.starts_with("barn: removed, ") && one.lines().count() == 1, "{one}");
    assert!(skill_in(&installation, "claude").exists() && !skill_in(&installation, "other").exists());
}

pub fn the_skill_is_installed_with_colour_in_a_terminal() {
    let installation = Installation::collecting();
    fs::create_dir(installation.folder("claude")).unwrap();

    let shown = shown_in_a_terminal(&installation, &["skill", "install"], "SKILL.md");

    assert!(shown.contains("\u{1b}[32mdefault: installed, "), "{shown:?}");
}

pub fn an_edited_skill_is_left_alone_and_that_is_an_error() {
    let installation = Installation::collecting();
    let file = skill_in(&installation, "claude");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let edited = printed(&installation).replace("cost", "price");
    fs::write(&file, &edited).unwrap();

    for (command, error_text) in [("install", "installed"), ("uninstall", "removed")] {
        let (text, error) = partly_failed(&installation, &["skill", command]);

        assert_eq!(
            text,
            format!(
                "default: failed. {} wasn't written by Lustrum, or was edited since, so it was left as it is. Move it \
                 away or delete it, then run this again.\n",
                file.display()
            )
        );
        assert!(
            error.contains(&format!("couldn't be {error_text} for default")),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    }
}

pub fn the_skill_of_an_unknown_source_is_not_found() {
    let installation = installation_with_sources();
    let claude = installation.folder("claude");
    let before = everything_in(&claude);

    for command in ["print", "install", "uninstall"] {
        let error = failure_of(&run(&installation, &["skill", command, "--source", "barn"]), 4);

        assert_eq!(
            error,
            "error: there is no source named barn\nThe sources are: home, shed\n"
        );
    }

    assert_eq!(everything_in(&claude), before);
}
