#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod checkout;
#[cfg_attr(windows, path = "entry_of_windows.rs")]
#[cfg_attr(target_os = "macos", path = "entry_of_macos.rs")]
#[cfg_attr(target_os = "linux", path = "entry_of_linux.rs")]
mod entry;
mod machine;
#[cfg_attr(windows, path = "path_of_windows.rs")]
#[cfg_attr(unix, path = "path_of_unix.rs")]
mod path;
mod script;
#[path = "../../../../crates/lustrum-cli/tests/support/mod.rs"]
mod support;
#[cfg_attr(windows, path = "../../../../crates/lustrum-cli/tests/login/windows.rs")]
#[cfg_attr(target_os = "macos", path = "../../../../crates/lustrum-cli/tests/login/macos.rs")]
#[cfg_attr(target_os = "linux", path = "../../../../crates/lustrum-cli/tests/login/linux.rs")]
#[allow(dead_code, reason = "the test of the login start uses the rest")]
mod system;

use std::{fs, panic};

use machine::Machine;
use script::{Script, Shell};
use support::{eventually, output_of};

const OWN: &str = env!("CARGO_PKG_VERSION");
/// As another version wrote it, which its last line shows.
const OLDER_SKILL: &str = "---\nname: lustrum\n---\n\nMade up.\n<!-- Lustrum's, unless edited: 71fe4e0ec58b22db -->\n";
/// Whatever the version of this checkout is, these come after it.
const OLDER: &str = "99.0.0-preview.9";
const NEWER: &str = "99.0.0-preview.10";
#[cfg(unix)]
const NEWEST: &str = "99.0.0";

const HOW_TO_INSTALL_SKILL: &str = "To install the agent skill";

fn step(shell: Shell, what: &str) {
    println!("\n##### {shell:?}: {what}");
}

fn install_upgrade_and_uninstall(shell: Shell) {
    let machine = Machine::new();
    let path = path::Path::with_awkward_content(machine.programs());
    let install = || machine.script(shell, Script::Install);
    let install_version = |version: &str| install().env("LUSTRUM_VERSION", version);
    let uninstall = || machine.script(shell, Script::Uninstall);

    step(shell, "programs of somebody else with the same names");
    for name in ["lustrum", "lustrumd", "lustrum-app"] {
        let foreign = machine.add_foreign_program(name);
        let before = machine.contents_of_programs();
        for run in [install().run(), uninstall().deleting_data().run()] {
            run.assert_failed();
            run.assert_says("so it may be something else");
        }
        assert_eq!(machine.contents_of_programs(), before);
        fs::remove_file(foreign).unwrap();
    }

    step(
        shell,
        "a first installation, after one that was cut off while it wrote the entry of the app",
    );
    machine.cut_off_entry();
    let run = install().run();
    run.assert_succeeded();
    run.assert_says("LUSTRUM_HOME is set");
    run.assert_never_says("uncommitted changes");
    if cfg!(target_os = "linux") {
        run.assert_says("XDG_DATA_HOME leads to another folder, so your desktop may not show it");
    }
    path.assert_is_explained(&run);
    machine.assert_installation_names_folders(&run);
    machine.assert_is_installed(OWN);
    machine.assert_uses_the_folders_of_the_shell();
    system::assert_is_registered(&machine.program("lustrumd"));
    path.assert_is_as_before();
    run.assert_says(HOW_TO_INSTALL_SKILL);
    assert!(!machine.skill().exists());

    step(shell, "following the advice about PATH");
    path.assert_advice_works(shell, install);
    path.assert_is_as_before();

    step(shell, "opening the app, which the installation hasn't done by itself");
    let first = machine.service();
    machine.open_app().close();
    assert_eq!(machine.service(), first, "the app has replaced the service");

    #[cfg(target_os = "linux")]
    {
        step(shell, "a system without the libraries that the app is built with");
        let without_libraries = || install().env("PKG_CONFIG_LIBDIR", "/nowhere");
        let run = without_libraries().run();
        run.assert_failed();
        run.assert_says("lustrum-app is installed, but some of the libraries");
        run.assert_says("Nothing was changed.");
        machine.delete_app();
        // Without the app, DuckDB is built again, which takes far less time like this.
        let run = without_libraries().env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "0").run();
        run.assert_succeeded();
        run.assert_says("only the command line is installed");
        run.assert_says("To install the desktop app too");
        machine.assert_is_installed_without_app(OWN);
        assert!(!machine.program("lustrum-app").exists());
        machine.assert_has_no_entry();
    }
    #[cfg(not(target_os = "linux"))]
    machine.delete_app();

    step(
        shell,
        "the same again, over a version without the app, with other folders in the shell, and with the programs on PATH",
    );
    let script = install().with_other_data_home();
    #[cfg(windows)]
    let script = script.in_redirecting_session(Script::Install);
    let run = script.with_programs_on_path(machine.programs()).run();
    run.assert_succeeded();
    run.assert_never_says("on your PATH");
    machine.assert_is_installed(OWN);
    machine.assert_uses_the_folders_of_the_shell();
    system::assert_is_registered(&machine.program("lustrumd"));
    path.assert_is_as_before();
    let second = machine.service();
    assert_ne!(first, second, "the service wasn't replaced");

    step(
        shell,
        "an upgrade while a client keeps connecting, after turning off the login start, with another build folder, and with the app \
         open",
    );
    machine.lustrum("disable");
    let app = machine.open_app();
    let client = machine.keep_connecting();
    let mut script = install_version(NEWER);
    for (name, folder) in machine.other_build_output() {
        script = script.env(name, folder);
    }
    let run = script.run();
    client.stop();
    run.assert_succeeded();
    run.assert_says("The app is still open, with the version from before.");
    app.assert_is_open();
    app.close();
    if shell.leaves_open_app() {
        machine.delete_app_that_was_open();
    }
    path.assert_is_explained(&run);
    machine.assert_is_installed(NEWER);
    assert!(
        !system::is_registered(),
        "the upgrade has turned the login start on again"
    );
    path.assert_is_as_before();
    let upgraded = machine.service();
    assert_ne!(second, upgraded, "the service wasn't replaced");

    step(shell, "an older version");
    let before = machine.contents_of_programs();
    let run = install_version(OLDER).run();
    run.assert_failed();
    run.assert_says(&format!("this is the older {OLDER}"));
    run.assert_says("Nothing was changed.");
    assert_eq!(machine.contents_of_programs(), before);
    assert_eq!(machine.service(), upgraded, "the service was disturbed");

    step(shell, "an upgrade whose build fails");
    let run = install_version(NEWER).env("RUSTFLAGS", "--no-such-option").run();
    run.assert_failed();
    run.assert_says("Nothing was changed.");
    assert_eq!(machine.contents_of_programs(), before);
    assert_eq!(machine.service(), upgraded, "the service was disturbed");

    #[cfg(unix)]
    {
        step(shell, "an upgrade that is interrupted while it builds");
        let run = install_version(NEWEST).interrupt_after("Building Lustrum");
        assert_eq!(run.code, Some(130));
        run.assert_says("Nothing was changed.");
        assert_eq!(machine.contents_of_programs(), before);
        machine.assert_is_installed(NEWER);
        assert_eq!(machine.service(), upgraded, "the service was disturbed");
    }

    #[cfg(windows)]
    {
        step(shell, "an upgrade while another program holds the last of the files");
        let holder = machine.hold("lustrum-app");
        let run = install_version(NEWER).run();
        run.assert_failed();
        run.assert_says("can't be replaced");
        run.assert_says("Nothing was changed.");
        assert_eq!(machine.contents_of_programs(), before);
        machine.assert_is_installed(NEWER);
        drop(holder);
    }

    step(shell, "uninstalling with the app open, which keeps the data");
    machine.enable_login_start();
    let app = machine.open_app();
    let run = uninstall().run();
    run.assert_says("The data was kept.");
    machine.assert_removal_names_folders(&run, shell);
    machine.assert_is_uninstalled_beside(app, &run, shell);
    path.assert_is_as_before();
    assert!(machine.database().exists());

    step(shell, "uninstalling again, which finds nothing to do");
    uninstall().run().assert_succeeded();
    assert!(machine.database().exists());

    step(
        shell,
        "uninstalling after somebody deleted all programs but the app, beside an entry of somebody else",
    );
    let foreign = machine.add_foreign_entry();
    let run = install_version(NEWER).run();
    run.assert_succeeded();
    run.assert_says("isn't Lustrum's, so it was left as it is");
    machine.delete_programs();
    let run = uninstall().run();
    run.assert_failed();
    run.assert_says("isn't Lustrum's, so it was kept");
    assert!(!machine.program("lustrum-app").exists());
    assert_eq!(fs::read_to_string(&foreign).unwrap(), "somebody else's");
    if cfg!(target_os = "macos") {
        fs::remove_dir_all(machine.entry()).unwrap();
    } else {
        fs::remove_file(foreign).unwrap();
    }
    run.assert_says("Lustrum is still set to start when you log in");
    assert!(system::is_registered());

    step(shell, "installing again, beside another program");
    let other = machine.programs().join("other-program");
    fs::write(&other, "").unwrap();
    install_version(NEWER).run().assert_succeeded();
    machine.assert_is_installed(NEWER);
    system::assert_is_registered(&machine.program("lustrumd"));
    path.assert_is_as_before();

    step(
        shell,
        "finishing a removal that was cut off, with the data, beside files of others",
    );
    let kept = machine.add_files_of_others();
    let filter = shell.spelling_of(&machine.filter_of_app());
    machine.install_skill();
    machine.cut_off_removal();
    assert!(machine.agent_guide().exists());
    let run = uninstall().deleting_data().run();
    run.assert_succeeded();
    machine.assert_removal_names_folders(&run, shell);
    run.assert_names_folder("The filter that the app remembers", &filter);
    machine.assert_is_uninstalled();
    assert!(!machine.skill().exists());
    path.assert_is_as_before();
    for file in kept.iter().chain([&other]) {
        assert!(file.exists(), "{} is gone", file.display());
        fs::remove_file(file).unwrap();
    }
    machine.assert_has_no_file();

    step(shell, "uninstalling with the data and with the app open");
    install_version(NEWER).run().assert_succeeded();
    let app = machine.open_app();
    let run = uninstall().deleting_data().run();
    run.assert_says("The data was deleted.");
    machine.assert_is_uninstalled_beside(app, &run, shell);
    machine.assert_has_no_file();

    step(shell, "deleting the data beside an AGENTS.md of somebody else");
    let theirs = machine.agent_guide();
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::write(&theirs, "# My own notes\n").unwrap();
    uninstall().deleting_data().run().assert_succeeded();
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "# My own notes\n");
    fs::remove_file(theirs).unwrap();

    skill(&machine, shell);
}

fn skill(machine: &Machine, shell: Shell) {
    let install = || machine.script(shell, Script::Install);
    let uninstall = || machine.script(shell, Script::Uninstall);
    let others = machine.add_files_beside_skill();
    let read_skill = || fs::read_to_string(machine.skill()).unwrap();

    machine.name_more_sources();

    step(shell, "saying no to the skill, beside a link of somebody else");
    let link = machine.link_entry();
    let run = install().answer_in_terminal("n");
    run.assert_succeeded();
    run.assert_asked(2);
    assert!(!machine.skill().exists());
    assert!(!machine.other_skill().exists());
    link.assert_is_as_before();
    let run = uninstall().run();
    run.assert_succeeded();
    run.assert_says("isn't Lustrum's, so it was kept");
    link.assert_is_as_before();
    link.delete(machine);

    step(shell, "saying yes to the skill");
    #[cfg(target_os = "linux")]
    let icon = machine.link_icon();
    let run = install().answer_in_terminal("y");
    run.assert_succeeded();
    #[cfg(target_os = "linux")]
    {
        icon.assert_is_as_before();
        icon.delete(machine);
    }
    run.assert_asked(2);
    let current = machine.printed_skill();
    assert_eq!(read_skill(), current);
    assert_eq!(fs::read_to_string(machine.other_skill()).unwrap(), current);

    step(shell, "an upgrade of an older copy of the skill");
    fs::write(machine.skill(), OLDER_SKILL).unwrap();
    let run = install().answer_in_terminal("y");
    run.assert_succeeded();
    run.assert_asked(0);
    assert_eq!(read_skill(), current);
    assert!(!machine.missing_source().exists());

    step(shell, "an upgrade and a removal beside an edited skill");
    let edited = format!("{current}My own notes.\n");
    fs::write(machine.skill(), &edited).unwrap();
    for run in [install().run(), uninstall().run()] {
        run.assert_succeeded();
        run.assert_says("so it was left as it is");
        assert_eq!(read_skill(), edited);
    }
    machine.assert_is_uninstalled();
    assert!(!machine.other_skill().exists());

    step(shell, "removing an unedited skill, with the data");
    fs::remove_file(machine.skill()).unwrap();
    let run = install().run();
    run.assert_succeeded();
    run.assert_says(HOW_TO_INSTALL_SKILL);
    assert!(!machine.skill().exists());
    machine.install_skill();
    uninstall().deleting_data().run().assert_succeeded();
    assert!(!machine.skill().exists());
    assert!(!machine.other_skill().exists());

    for file in others {
        assert_eq!(fs::read_to_string(&file).unwrap(), "made up", "{}", file.display());
        fs::remove_file(file).unwrap();
    }
    machine.assert_has_no_file();
}

#[test]
#[ignore = "it installs Lustrum for real, so it only runs on a CI machine"]
fn the_scripts_install_upgrade_and_uninstall() {
    let mut failed = Vec::new();
    for shell in Shell::all().iter().copied() {
        if panic::catch_unwind(|| install_upgrade_and_uninstall(shell)).is_ok() {
            println!("\n##### {shell:?}: passed");
            continue;
        }
        println!("\n##### {shell:?}: FAILED, for the last reason above");
        failed.push(shell);
        // The other systems have only one shell.
        #[cfg(windows)]
        machine::start_over();
    }
    assert!(failed.is_empty(), "failed in {failed:?}");
}
