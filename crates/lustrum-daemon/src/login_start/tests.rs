use std::fs;

use super::{launch_agent::LaunchAgent, systemd::UserUnit, *};
use crate::DataFolder;

/// Every character that some format treats in its own way and that all of them can store.
const AWKWARD: &str = "/home/sam/été & 100%d $HOME <co>; #1/lustrumd";

fn file_in(folder: &Path, extension: &str) -> PathBuf {
    let mut files = folder.read_dir().unwrap().map(|file| file.unwrap().path());
    let file = files.find(|file| file.extension().is_some_and(|found| found == extension));
    file.unwrap()
}

fn assert_is_added_once_and_removed(
    enable: impl Fn(&Path) -> Result<Outcome, LoginStartError>,
    disable: impl Fn() -> Result<bool, LoginStartError>,
    program: impl Fn() -> Option<String>,
) {
    assert!(!disable().unwrap());
    for path in ["/old/lustrumd", AWKWARD, AWKWARD] {
        assert_eq!(enable(Path::new(path)).unwrap(), Outcome::Starts);
        assert_eq!(program().as_deref(), Some(path));
    }
    assert!(disable().unwrap());
    assert_eq!(program(), None);
    assert!(!disable().unwrap());
}

fn assert_is_left_alone(change: Result<impl std::fmt::Debug, LoginStartError>) {
    let error = change.unwrap_err();
    assert!(matches!(error, LoginStartError::NotOurs { .. }), "{error}");
    assert!(error.to_string().contains("nothing was changed"), "{error}");
}

#[test]
fn a_copy_with_a_home_of_its_own_never_gets_the_real_one() {
    let folder = tempfile::tempdir().unwrap();
    let copy = Home {
        lustrum: Some(folder.path().to_owned()),
        user: Some(folder.path().to_owned()),
    };

    let error = Registration::of_user(&copy).unwrap_err();

    assert!(matches!(error, LoginStartError::SeparateCopy));
}

#[cfg(debug_assertions)]
#[test]
fn a_development_build_never_gets_the_real_one() {
    let folder = tempfile::tempdir().unwrap();
    let installed = Home {
        lustrum: None,
        user: Some(folder.path().to_owned()),
    };

    let error = Registration::of_user(&installed).unwrap_err();

    assert!(matches!(error, LoginStartError::SeparateCopy));
}

#[test]
fn a_launch_agent_is_added_once_and_removed() {
    let folder = tempfile::tempdir().unwrap();
    let agent = LaunchAgent::in_folder(folder.path()).unwrap();

    assert_is_added_once_and_removed(
        |program| agent.enable(program),
        || agent.disable(),
        || {
            let file = folder.path().join("io.github.drbarnabus.lustrumd.plist");
            let content: plist::Dictionary = plist::from_file(file).ok()?;
            let program = content.get("ProgramArguments")?.as_array()?.first()?;
            Some(program.as_string()?.to_owned())
        },
    );
}

#[test]
fn a_launch_agent_only_runs_the_program_once_at_login() {
    let folder = tempfile::tempdir().unwrap();
    let agent = LaunchAgent::in_folder(folder.path()).unwrap();

    agent.enable(Path::new("/a & b/lustrumd")).unwrap();

    assert_eq!(
        fs::read_to_string(file_in(folder.path(), "plist")).unwrap(),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>io.github.drbarnabus.lustrumd</string>
	<key>ProgramArguments</key>
	<array>
		<string>/a &amp; b/lustrumd</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>"#
    );
}

#[test]
fn a_launch_agent_of_something_else_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let agent = LaunchAgent::in_folder(folder.path()).unwrap();
    agent.enable(Path::new("/opt/orchard")).unwrap();
    let file = file_in(folder.path(), "plist");
    let of_another_program = fs::read_to_string(&file).unwrap();

    for content in [of_another_program.as_str(), "not a property list"] {
        fs::write(&file, content).unwrap();

        assert_is_left_alone(agent.enable(Path::new(AWKWARD)));
        assert_is_left_alone(agent.disable());

        assert_eq!(fs::read_to_string(&file).unwrap(), content);
    }
}

const UNIT: &str = "lustrumd.service";

/// Its `systemctl` accepts everything but these commands, and notes each in the file `asked`.
fn unit_of_systemd(folder: &Path, refused: &[&str], load_state: &str) -> UserUnit {
    let refused = refused.join(" ");
    #[cfg(windows)]
    fs::write(
        folder.join("systemctl.cmd"),
        format!(
            "@echo off\r\n\
             >>\"%~dp0asked\" echo %~2\r\n\
             for %%c in ({refused}) do if \"%~2\"==\"%%c\" (echo no %%c>&2 & exit /b 1)\r\n\
             if \"%~2\"==\"show\" echo LoadState={load_state}\r\n\
             exit /b 0\r\n"
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let systemctl = folder.join("systemctl");
        let script = format!(
            "#!/bin/sh\n\
             echo \"$2\" >>\"${{0%/*}}/asked\"\n\
             case \" {refused} \" in *\" $2 \"*) echo \"no $2\" >&2; exit 1;; esac\n\
             if [ \"$2\" = show ]; then echo LoadState={load_state}; fi\n"
        );
        fs::write(&systemctl, script).unwrap();
        fs::set_permissions(systemctl, fs::Permissions::from_mode(0o700)).unwrap();
    }
    UserUnit::in_folder(folder).unwrap()
}

#[track_caller]
fn assert_systemd_refuses(change: Result<impl fmt::Debug, LoginStartError>, expected: &str, because: &str) {
    let error = change.unwrap_err().to_string();
    assert!(error.contains(expected) && error.ends_with(because), "{error}");
}

#[test]
fn a_unit_is_added_once_and_removed() {
    let folder = tempfile::tempdir().unwrap();
    let unit = unit_of_systemd(folder.path(), &[], "loaded");

    assert_is_added_once_and_removed(
        |program| unit.enable(program),
        || unit.disable(),
        || {
            let content = fs::read_to_string(folder.path().join("lustrumd.service")).ok()?;
            let command = content.lines().find_map(|line| line.strip_prefix("ExecStart=\""))?;
            Some(command.strip_suffix('"')?.replace("%%", "%"))
        },
    );
}

#[test]
fn a_unit_of_something_else_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let unit = unit_of_systemd(folder.path(), &[], "loaded");
    let file = folder.path().join("lustrumd.service");

    for content in ["", "[Service]\nExecStart=/opt/orchard lustrumd\n"] {
        fs::write(&file, content).unwrap();

        assert_is_left_alone(unit.enable(Path::new(AWKWARD)));
        assert_is_left_alone(unit.disable());

        assert_eq!(fs::read_to_string(&file).unwrap(), content);
    }
}

#[test]
fn a_unit_takes_another_running_service_for_a_success_and_outlives_its_worker() {
    assert_eq!(
        systemd::unit(Path::new(AWKWARD)).unwrap(),
        "[Unit]\n\
         Description=Lustrum, local analytics for Claude Code (lustrumd)\n\
         \n\
         [Service]\n\
         Type=exec\n\
         ExecStart=\"/home/sam/été & 100%%d $HOME <co>; #1/lustrumd\"\n\
         SuccessExitStatus=3\n\
         OOMPolicy=continue\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    );
}

#[test]
fn a_path_that_systemd_refuses_is_reported() {
    for character in ['"', '\'', '\\', '*', '?', '[', '\n'] {
        let error = systemd::unit(Path::new(&format!("/home/{character}/lustrumd"))).unwrap_err();
        assert!(matches!(error, LoginStartError::UnusablePath { .. }), "{error}");
    }
}

#[test]
fn a_system_without_systemd_gets_no_unit() {
    let folder = tempfile::tempdir().unwrap();
    let unit = UserUnit::in_folder(folder.path()).unwrap();

    assert_eq!(unit.enable(Path::new(AWKWARD)).unwrap(), Outcome::NoSystemd);

    assert!(!unit.disable().unwrap());
    assert_eq!(folder.path().read_dir().unwrap().count(), 0);
}

#[test]
fn a_new_unit_that_systemd_does_not_accept_is_removed_again() {
    for (refused, load_state, reason) in [
        (["enable"].as_slice(), "loaded", "no enable"),
        (&["enable", "disable", "daemon-reload"], "loaded", "no enable"),
        (&["show"], "loaded", "no show"),
        (&[], "bad-setting", "LoadState=bad-setting"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let unit = unit_of_systemd(folder.path(), refused, load_state);

        assert_systemd_refuses(unit.enable(Path::new(AWKWARD)), "isn't registered to start", reason);

        assert!(!folder.path().join(UNIT).exists());
    }
}

#[test]
fn a_unit_stays_as_it_was_if_systemd_does_not_accept_a_change() {
    let folder = tempfile::tempdir().unwrap();
    let content = || fs::read_to_string(folder.path().join(UNIT)).unwrap();
    let unit = unit_of_systemd(folder.path(), &[], "loaded");
    unit.enable(Path::new("/old/lustrumd")).unwrap();
    let last = content();

    for (refused, load_state, reason) in [("enable", "loaded", "no enable"), ("", "error", "LoadState=error")] {
        let unit = unit_of_systemd(folder.path(), &[refused], load_state);
        assert_systemd_refuses(unit.enable(Path::new(AWKWARD)), "is still registered to start", reason);
        assert_eq!(content(), last);
    }

    let unit = unit_of_systemd(folder.path(), &["disable"], "loaded");
    assert_systemd_refuses(unit.disable(), "is still registered to start", "no disable");
    assert_eq!(content(), last);
}

#[test]
fn systemd_is_told_to_forget_a_unit_that_was_removed() {
    let folder = tempfile::tempdir().unwrap();
    let unit = unit_of_systemd(folder.path(), &[], "loaded");
    unit.enable(Path::new(AWKWARD)).unwrap();

    unit.disable().unwrap();

    let asked = fs::read_to_string(folder.path().join("asked")).unwrap();
    let asked: Vec<_> = asked.lines().map(str::trim).collect();
    assert_eq!(asked, ["enable", "show", "disable", "daemon-reload"]);
}

#[test]
fn a_file_that_cannot_be_read_is_not_taken_for_a_missing_one() {
    let folder = tempfile::tempdir().unwrap();
    let agent = LaunchAgent::in_folder(folder.path()).unwrap();
    let unit = unit_of_systemd(folder.path(), &[], "loaded");
    let files = ["io.github.drbarnabus.lustrumd.plist", UNIT].map(|name| folder.path().join(name));
    for file in &files {
        fs::create_dir(file).unwrap();
    }

    for (file, change) in files.iter().zip([agent.disable(), unit.disable()]) {
        let error = change.unwrap_err();

        assert!(matches!(error, LoginStartError::Place { .. }), "{error}");
        assert!(error.to_string().contains(file.to_str().unwrap()), "{error}");
    }
}

#[test]
fn a_unit_is_removed_even_if_systemd_cannot_reload() {
    let folder = tempfile::tempdir().unwrap();
    let unit = unit_of_systemd(folder.path(), &["daemon-reload"], "loaded");
    unit.enable(Path::new(AWKWARD)).unwrap();

    assert!(unit.disable().unwrap());

    assert!(!folder.path().join(UNIT).exists());
}

#[test]
fn the_message_names_the_folders_and_a_database_that_is_left_behind() {
    let folder = tempfile::tempdir().unwrap();
    let folders = |name: &str| Folders {
        config: folder.path().join("config"),
        data: DataFolder::new(folder.path().join(name)),
        default_source: folder.path().join("claude"),
    };
    let (last, new) = (folders("last"), folders("new"));

    let message = enabled(Outcome::Starts, &new, Some(&last));
    assert!(message.starts_with("Lustrum starts when you log in.\n"), "{message}");
    for path in [&new.config, new.data.path(), &new.default_source] {
        assert!(message.contains(&path.display().to_string()), "{message}");
    }
    assert!(!message.contains("no longer used"), "{message}");

    fs::create_dir(last.data.path()).unwrap();
    fs::write(last.data.database(), "").unwrap();
    let message = enabled(Outcome::NoSystemd, &new, Some(&last));
    assert!(message.contains("doesn't run systemd"), "{message}");
    assert!(message.contains(&last.data.path().display().to_string()), "{message}");
    assert!(!enabled(Outcome::Starts, &last, Some(&last)).contains("no longer used"));
    assert!(!enabled(Outcome::Starts, &new, None).contains("no longer used"));
}

#[cfg(windows)]
mod windows {
    use winreg::{
        RegKey, RegValue,
        enums::{REG_BINARY, REG_SZ},
    };

    use super::*;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    fn registry(folder: &Path) -> RegKey {
        RegKey::load_app_key(folder.join("registry"), false).unwrap()
    }

    #[test]
    fn an_entry_is_added_once_and_removed() {
        let folder = tempfile::tempdir().unwrap();
        let place = run_key::RunKey::in_folder(folder.path()).unwrap();
        let registry = registry(folder.path());

        assert_is_added_once_and_removed(
            |program| place.enable(program),
            || place.disable(),
            || {
                let value = registry.open_subkey(RUN).ok()?.get_raw_value("Lustrum").ok()?;
                assert_eq!(value.vtype, REG_SZ);
                let command: String = registry.open_subkey(RUN).unwrap().get_value("Lustrum").unwrap();
                let program = command.strip_prefix('"')?.strip_suffix('"')?;
                Some(program.to_owned())
            },
        );
    }

    #[test]
    fn an_entry_of_something_else_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let place = run_key::RunKey::in_folder(folder.path()).unwrap();
        let (run, _) = registry(folder.path()).create_subkey(RUN).unwrap();
        let text = |text: &str| RegValue {
            bytes: text
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
                .into(),
            vtype: REG_SZ,
        };

        for value in [
            text(r#""C:\orchard\orchard.exe" lustrumd.exe"#),
            text(""),
            RegValue {
                bytes: vec![1, 2, 3].into(),
                vtype: REG_BINARY,
            },
        ] {
            run.set_raw_value("Lustrum", &value).unwrap();

            assert_is_left_alone(place.enable(Path::new(AWKWARD)));
            assert_is_left_alone(place.disable());

            assert_eq!(run.get_raw_value("Lustrum").unwrap(), value);
        }
        for command in [r"C:\bin\Lustrumd.exe", r#""C:\my bin\lustrumd.exe" --option"#] {
            run.set_value("Lustrum", &command).unwrap();
            assert!(place.disable().unwrap(), "{command}");
        }
    }

    #[test]
    fn an_entry_that_the_user_has_turned_off_stays_off() {
        let folder = tempfile::tempdir().unwrap();
        let place = run_key::RunKey::in_folder(folder.path()).unwrap();
        let (approved, _) = registry(folder.path()).create_subkey(APPROVED).unwrap();

        for (state, outcome) in [(2, Outcome::Starts), (3, Outcome::TurnedOff), (6, Outcome::Starts)] {
            let mut bytes = vec![0; 12];
            bytes[0] = state;
            let value = RegValue {
                bytes: bytes.into(),
                vtype: REG_BINARY,
            };
            approved.set_raw_value("Lustrum", &value).unwrap();

            assert_eq!(place.enable(Path::new(AWKWARD)).unwrap(), outcome);

            assert_eq!(approved.get_raw_value("Lustrum").unwrap(), value);
        }
    }

    #[test]
    fn a_path_that_is_too_long_for_windows_is_reported() {
        let folder = tempfile::tempdir().unwrap();
        let place = run_key::RunKey::in_folder(folder.path()).unwrap();
        let program = |length: usize| PathBuf::from(format!(r"C:\{}\lustrumd.exe", "é".repeat(length - 16)));

        let error = place.enable(&program(259)).unwrap_err();

        assert!(matches!(error, LoginStartError::UnusablePath { .. }), "{error}");
        assert!(!place.disable().unwrap());
        place.enable(&program(258)).unwrap();
    }
}
