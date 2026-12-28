use std::{ffi::OsString, fs, thread};

use lustrum_model::{Source, SourceMode, SourceState};
use lustrum_protocol::Home;
use rusqlite::Connection;
use tempfile::TempDir;

use super::{
    claim::{NewFolders, SavedFolders},
    *,
};
use crate::{Daemon, Limits};

fn in_folder(folder: &TempDir, path: &str) -> PathBuf {
    let mut full = folder.path().to_owned();
    full.extend(path.split('/'));
    full
}

fn home_of(user: PathBuf) -> Home {
    Home {
        lustrum: None,
        user: Some(user),
    }
}

/// Someone whose own folder is `sam`, and who has set no variable.
fn sam(folder: &TempDir) -> Environment {
    Environment {
        home: home_of(in_folder(folder, "sam")),
        ..Environment::default()
    }
}

/// The same person, with every variable set to a folder in `elsewhere`.
fn sam_elsewhere(folder: &TempDir, elsewhere: &str) -> Environment {
    let elsewhere = in_folder(folder, elsewhere);
    Environment {
        xdg_config_home: Some(elsewhere.join("config")),
        xdg_data_home: Some(elsewhere.join("data")),
        claude_config_dir: Some(elsewhere.join("claude")),
        ..sam(folder)
    }
}

fn folders(folder: &TempDir, [config, data, default_source]: [&str; 3]) -> Folders {
    Folders {
        config: in_folder(folder, config),
        data: DataFolder(in_folder(folder, data)),
        default_source: in_folder(folder, default_source),
    }
}

const USUAL: [&str; 3] = ["sam/.config/lustrum", "sam/.local/share/lustrum", "sam/.claude"];
const STATE: &str = "sam/.local/state/lustrum";

#[test]
fn every_variable_is_read_by_its_documented_name() {
    let folder = tempfile::tempdir().unwrap();
    let value = |name: &str| Some(in_folder(&folder, name).into_os_string());

    let environment = Environment::from_variables(Home::default(), value);

    let read = [
        environment.xdg_config_home,
        environment.xdg_data_home,
        environment.claude_config_dir,
    ];
    let expected = ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "CLAUDE_CONFIG_DIR"];
    assert_eq!(read, expected.map(|name| Some(in_folder(&folder, name))));
}

#[test]
fn an_empty_variable_is_not_set() {
    let empty = Environment::from_variables(Home::default(), |_| Some(OsString::new()));

    assert_eq!(empty, Environment::default());
}

#[test]
fn the_first_documented_folder_that_is_set_is_used() {
    let folder = tempfile::tempdir().unwrap();
    let elsewhere = sam_elsewhere(&folder, "else");
    let state = in_folder(&folder, STATE);

    assert_eq!(sam(&folder).folders().unwrap(), folders(&folder, USUAL));
    assert_eq!(sam(&folder).home.state_folder().unwrap(), state);

    let expected = ["else/config/lustrum", "else/data/lustrum", "else/claude"];
    assert_eq!(elsewhere.folders().unwrap(), folders(&folder, expected));
    assert_eq!(elsewhere.home.state_folder().unwrap(), state);

    let with_home = Environment {
        home: Home {
            lustrum: Some(in_folder(&folder, "home")),
            user: None,
        },
        ..elsewhere
    };
    let expected = ["home", "home/data", "else/claude"];
    assert_eq!(with_home.folders().unwrap(), folders(&folder, expected));
    assert_eq!(with_home.home.state_folder().unwrap(), in_folder(&folder, "home/state"));
}

#[test]
fn relative_folders_are_ignored_or_refused() {
    let folder = tempfile::tempdir().unwrap();
    let relative = Environment {
        xdg_config_home: Some("config".into()),
        xdg_data_home: Some("data".into()),
        ..sam(&folder)
    };
    assert_eq!(relative.folders().unwrap(), folders(&folder, USUAL));

    let relative = Environment {
        claude_config_dir: Some("claude".into()),
        ..sam(&folder)
    };
    assert!(matches!(Claim::take(&relative), Err(FolderError::RelativeClaudeFolder)));
    let relative = Environment {
        home: home_of("sam".into()),
        ..Environment::default()
    };
    assert!(matches!(
        Claim::take(&relative),
        Err(FolderError::Home(HomeError::UserHomeUnknown))
    ));
    assert!(matches!(
        Claim::take(&Environment::default()),
        Err(FolderError::Home(HomeError::UserHomeUnknown))
    ));
}

#[test]
fn a_second_start_with_other_variables_opens_the_same_database() {
    let folder = tempfile::tempdir().unwrap();
    let start = |environment: &Environment| {
        let claim = Claim::take(environment).unwrap();
        // It would only be started once something is asked.
        Daemon::start(claim, "no-worker".into(), Limits::default()).unwrap()
    };
    let mut first = start(&sam(&folder));
    let source = Source {
        name: "orchard".to_owned(),
        path: "/home/sam/orchard".to_owned(),
        agent_type: "claude-code".to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Online,
    };
    first.store.register_source(&source).unwrap();
    drop(first);

    let mut second = start(&sam_elsewhere(&folder, "else"));

    let another = Source {
        name: "hedge".to_owned(),
        path: "/home/sam/hedge".to_owned(),
        ..source
    };
    second.store.register_source(&another).unwrap();
    drop(second);
    let database = folders(&folder, USUAL).data.database();
    let sources: i64 = Connection::open(database)
        .unwrap()
        .query_row("SELECT count(*) FROM source", [], |row| row.get(0))
        .unwrap();
    assert_eq!(sources, 2);
    assert!(!in_folder(&folder, "else").exists());
}

#[test]
fn starts_at_the_same_moment_agree_on_the_folders() {
    let folder = tempfile::tempdir().unwrap();
    let start = |number: usize| {
        let environment = sam_elsewhere(&folder, &format!("else-{number}"));
        loop {
            match Claim::take(&environment) {
                Ok(claim) => return claim.folders.clone(),
                Err(FolderError::AlreadyRunning) => thread::yield_now(),
                Err(error) => panic!("{error}"),
            }
        }
    };

    let used: Vec<_> = thread::scope(|scope| {
        let starts: Vec<_> = (0..8).map(|number| scope.spawn(move || start(number))).collect();
        starts.into_iter().map(|start| start.join().unwrap()).collect()
    });

    assert!(used.iter().all(|folders| *folders == used[0]), "{used:?}");
}

#[test]
fn only_one_has_the_folders_at_a_time() {
    let folder = tempfile::tempdir().unwrap();
    let first = Claim::take(&sam(&folder)).unwrap();

    let second = Claim::take(&sam_elsewhere(&folder, "else"));

    assert!(matches!(second, Err(FolderError::AlreadyRunning)));
    drop(first);
    Claim::take(&sam(&folder)).unwrap();
}

#[test]
fn another_state_folder_does_not_lead_to_a_second_writer_of_one_database() {
    let folder = tempfile::tempdir().unwrap();
    let sharing_data = |user: &str| Environment {
        home: home_of(in_folder(&folder, user)),
        xdg_data_home: Some(in_folder(&folder, "shared")),
        ..Environment::default()
    };
    let first = Claim::take(&sharing_data("sam")).unwrap();

    let second = Claim::take(&sharing_data("alex"));

    assert!(matches!(second, Err(FolderError::DataInUse)));
    drop(first);
    Claim::take(&sharing_data("alex")).unwrap();
}

#[test]
fn a_data_folder_that_cannot_be_used_is_told_from_the_state_folder() {
    let folder = tempfile::tempdir().unwrap();
    let data = in_folder(&folder, USUAL[1]);
    fs::create_dir_all(data.parent().unwrap()).unwrap();
    fs::write(&data, "").unwrap();
    assert!(matches!(Claim::take(&sam(&folder)), Err(FolderError::Data(_))));

    let state = in_folder(&folder, STATE);
    fs::remove_dir_all(&state).unwrap();
    fs::write(&state, "").unwrap();
    assert!(matches!(Claim::take(&sam(&folder)), Err(FolderError::State(_))));
}

#[test]
fn saved_folders_can_be_replaced() {
    let folder = tempfile::tempdir().unwrap();
    drop(Claim::take(&sam(&folder)).unwrap());
    let elsewhere = sam_elsewhere(&folder, "else").folders().unwrap();

    SavedFolders::new(&in_folder(&folder, "sam"), &in_folder(&folder, STATE))
        .replace(&elsewhere, false)
        .unwrap();

    assert_eq!(Claim::take(&sam(&folder)).unwrap().folders, elsewhere);
}

#[test]
fn new_folders_are_only_saved_while_no_service_uses_others() {
    let folder = tempfile::tempdir().unwrap();
    let elsewhere = sam_elsewhere(&folder, "else");
    let claim = Claim::take(&sam(&folder)).unwrap();

    let same = NewFolders::of(&sam(&folder)).unwrap();
    assert_eq!(
        (Some(&same.folders), &same.last),
        (same.last.as_ref(), &Some(claim.folders.clone()))
    );
    same.save().unwrap();
    assert!(matches!(NewFolders::of(&elsewhere), Err(FolderError::AlreadyRunning)));
    drop(claim);

    let new = NewFolders::of(&elsewhere).unwrap();
    assert_eq!(new.last, Some(folders(&folder, USUAL)));
    assert!(matches!(Claim::take(&sam(&folder)), Err(FolderError::AlreadyRunning)));
    new.save().unwrap();
    drop(new);

    let expected = ["else/config/lustrum", "else/data/lustrum", "else/claude"];
    assert_eq!(Claim::take(&sam(&folder)).unwrap().folders, folders(&folder, expected));
}

#[test]
fn folders_that_were_saved_before_any_start_are_not_from_an_earlier_one() {
    let folder = tempfile::tempdir().unwrap();
    for environment in [sam_elsewhere(&folder, "else"), sam(&folder)] {
        NewFolders::of(&environment).unwrap().save().unwrap();
    }

    let first = Claim::take(&sam(&folder)).unwrap();
    assert!(!first.has_started_before);
    drop(first);
    NewFolders::of(&sam_elsewhere(&folder, "else")).unwrap().save().unwrap();

    assert!(Claim::take(&sam(&folder)).unwrap().has_started_before);
}

#[test]
fn a_home_that_was_moved_does_not_lead_back_to_the_old_one() {
    let folder = tempfile::tempdir().unwrap();
    let with_home = |home: &str| Environment {
        home: Home {
            lustrum: Some(in_folder(&folder, home)),
            user: sam(&folder).home.user,
        },
        ..sam(&folder)
    };
    drop(Claim::take(&with_home("old")).unwrap());

    fs::rename(in_folder(&folder, "old"), in_folder(&folder, "new")).unwrap();

    let moved = Claim::take(&with_home("new")).unwrap();
    assert_eq!(moved.folders, folders(&folder, ["new", "new/data", "sam/.claude"]));
}

#[test]
fn a_user_home_that_was_moved_does_not_lead_back_to_the_old_one() {
    let folder = tempfile::tempdir().unwrap();
    let elsewhere = in_folder(&folder, "else");
    let with_user_home = |home: &str| Environment {
        home: home_of(in_folder(&folder, home)),
        xdg_config_home: Some(elsewhere.clone()),
        ..Environment::default()
    };
    drop(Claim::take(&with_user_home("old")).unwrap());

    fs::rename(in_folder(&folder, "old"), in_folder(&folder, "new")).unwrap();

    let moved = Claim::take(&with_user_home("new")).unwrap();
    let expected = ["else/lustrum", "new/.local/share/lustrum", "new/.claude"];
    assert_eq!(moved.folders, folders(&folder, expected));
}

#[test]
fn saved_folders_that_cannot_be_read_are_not_called_damaged() {
    let folder = tempfile::tempdir().unwrap();
    drop(Claim::take(&sam(&folder)).unwrap());
    let file = in_folder(&folder, STATE).join("folders.toml");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();

    let error = Claim::take(&sam(&folder)).unwrap_err();

    assert!(matches!(error, FolderError::State(_)), "{error:?}");
}

#[test]
fn damaged_saved_folders_are_neither_replaced_nor_quoted() {
    let folder = tempfile::tempdir().unwrap();
    drop(Claim::take(&sam(&folder)).unwrap());
    let file = in_folder(&folder, STATE).join("folders.toml");

    for damaged in [b"config = 'orchard".as_slice(), b"config = 'orchard'", b"\xFF", b""] {
        fs::write(&file, damaged).unwrap();

        let error = Claim::take(&sam(&folder)).unwrap_err();

        assert!(matches!(error, FolderError::SavedFoldersDamaged));
        assert!(!error.to_string().contains("orchard"));
        assert_eq!(fs::read(&file).unwrap(), damaged);
    }
}
