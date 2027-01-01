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
#[path = "../../../../crates/lustrum-daemon/tests/support/pseudo_terminal.rs"]
mod pseudo_terminal;
mod releases;
mod script;
#[path = "../../../../crates/lustrum-cli/tests/support/mod.rs"]
mod support;
#[cfg_attr(windows, path = "../../../../crates/lustrum-cli/tests/login/windows.rs")]
#[cfg_attr(target_os = "macos", path = "../../../../crates/lustrum-cli/tests/login/macos.rs")]
#[cfg_attr(target_os = "linux", path = "../../../../crates/lustrum-cli/tests/login/linux.rs")]
#[allow(dead_code, reason = "the test of the login start uses the rest")]
mod system;

use std::{
    fs,
    panic::{self, AssertUnwindSafe},
    sync::LazyLock,
    time::Instant,
};

use machine::Machine;
use releases::{Fault, Releases};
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
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    println!("\n##### {}s, {shell:?}: {what}", START.elapsed().as_secs());
}

fn install_upgrade_and_uninstall(shell: Shell, releases: &Releases) {
    let (older, newer) = (&*releases.older, &*releases.newer);
    let machine = Machine::new();
    let path = path::Path::with_awkward_content(machine.programs());
    let install = |version: &str| {
        machine
            .script(shell, Script::Install)
            .from(releases.with_latest(version))
    };
    let pipe = |version: &str| {
        machine
            .script(shell, Script::Install)
            .piped_from(releases.with_latest(version))
    };
    let uninstall = || machine.script(shell, Script::Uninstall);

    step(shell, "options that make no sense");
    for start in [
        install(older).building_checkout(),
        machine
            .script(shell, Script::Install)
            .from(releases.files_of(older))
            .version(older),
        pipe(older).version("newest"),
        machine.script(shell, Script::Install).from(""),
        install(older).version(""),
        uninstall().building_checkout(),
    ] {
        start.run().assert_misused();
    }

    step(shell, "building the checkout with a script that is in none");
    let run = pipe(older).building_checkout().run();
    run.assert_failed();
    run.assert_says("it isn't in one");
    machine.assert_has_no_file();

    #[cfg(unix)]
    unsupported_systems(&machine, shell);

    step(shell, "programs of somebody else with the same names");
    for name in ["lustrum", "lustrumd", "lustrum-app"] {
        let foreign = machine.add_foreign_program(name);
        let before = machine.contents_of_programs();
        for run in [install(older).run(), uninstall().deleting_data().run()] {
            run.assert_failed();
            run.assert_says("so it may be something else");
        }
        assert_eq!(machine.contents_of_programs(), before);
        fs::remove_file(foreign).unwrap();
    }

    step(
        shell,
        "a first installation, piped, after one that was cut off while it wrote the entry of the app",
    );
    machine.cut_off_entry();
    machine.turn_off_update_check();
    let run = pipe(older).run();
    run.assert_succeeded();
    run.assert_says("LUSTRUM_HOME is set");
    let command_to_upgrade = run.command_after("To upgrade it, run: ");
    let command_to_remove = run.command_after("To remove it, run: ");
    if cfg!(target_os = "linux") {
        run.assert_says("XDG_DATA_HOME leads to another folder, so your desktop may not show it");
    }
    path.assert_is_explained(&run);
    machine.assert_installation_names_folders(&run);
    machine.assert_is_installed(older);
    machine.assert_uses_the_folders_of_the_shell();
    system::assert_is_registered(&machine.program("lustrumd"));
    path.assert_is_as_before();
    run.assert_says(HOW_TO_INSTALL_SKILL);
    assert!(!machine.skill().exists());

    step(shell, "following the advice about PATH");
    path.assert_advice_works(shell, || install(older));
    path.assert_is_as_before();

    step(shell, "opening the app, which the installation hasn't done by itself");
    let first = machine.service();
    machine.open_app().close();
    assert_eq!(machine.service(), first, "the app has replaced the service");

    #[cfg(target_os = "linux")]
    {
        step(shell, "a system without the libraries that the app needs");
        machine.assert_script_knows_libraries_of_app();
        let ldconfig = machine.made_up_tools(&[("ldconfig", "echo '0 libs found in cache'")]);
        let without_libraries = || install(older).with_first_on_path(ldconfig.clone());
        let run = without_libraries().run();
        run.assert_failed();
        run.assert_says("lustrum-app is installed, but some of the libraries");
        run.assert_says("Nothing was changed.");
        machine.delete_app();
        let run = without_libraries().run();
        run.assert_succeeded();
        run.assert_says("only the command line is installed");
        run.assert_says("To install the desktop app too");
        machine.assert_is_installed_without_app(older);
        assert!(!machine.program("lustrum-app").exists());
        machine.assert_has_no_entry();
    }
    #[cfg(not(target_os = "linux"))]
    machine.delete_app();

    step(
        shell,
        "the same again, over a version without the app, with other folders in the shell, and with the programs on PATH",
    );
    let script = install(older).with_other_data_home();
    #[cfg(windows)]
    let script = script.in_redirecting_session();
    let run = script.with_programs_on_path(machine.programs()).run();
    run.assert_succeeded();
    run.assert_never_says("on your PATH");
    machine.assert_is_installed(older);
    machine.assert_uses_the_folders_of_the_shell();
    system::assert_is_registered(&machine.program("lustrumd"));
    path.assert_is_as_before();
    let second = machine.service();
    assert_ne!(first, second, "the service wasn't replaced");

    step(
        shell,
        "an upgrade to a certain version, piped, while a client keeps connecting, after turning off the login start, and \
         with the app open",
    );
    machine.lustrum("disable");
    let app = machine.open_app();
    let client = machine.keep_connecting();
    let run = pipe(older).version(newer).run();
    client.stop();
    run.assert_succeeded();
    run.assert_says("The app is still open, with the version from before.");
    app.assert_is_open();
    app.close();
    if shell.leaves_open_app() {
        machine.delete_app_that_was_open();
    }
    path.assert_is_explained(&run);
    machine.assert_is_installed(newer);
    assert!(
        !system::is_registered(),
        "the upgrade has turned the login start on again"
    );
    path.assert_is_as_before();
    let upgraded = machine.service();
    assert_ne!(second, upgraded, "the service wasn't replaced");

    step(shell, "an older version");
    let before = machine.contents_of_programs();
    let run = install(older).run();
    run.assert_failed();
    run.assert_says(&format!("this is the older {older}"));
    run.assert_says("Nothing was changed.");
    assert_eq!(machine.contents_of_programs(), before);
    assert_eq!(machine.service(), upgraded, "the service was disturbed");

    step(shell, "an upgrade whose download fails");
    let missing = (
        install(newer).version("99.0.0-preview.11"),
        vec!["there is no such release".to_owned()],
    );
    let faulty = Fault::ALL.map(|fault| {
        let start = machine.script(shell, Script::Install);
        (start.from(releases.with_fault(newer, fault)), fault.complaints())
    });
    for (start, complaints) in faulty.into_iter().chain([missing]) {
        let run = start.run();
        run.assert_failed();
        run.assert_says_one_of(&complaints);
        run.assert_says("Nothing was changed.");
        assert_eq!(machine.contents_of_programs(), before);
        assert_eq!(machine.service(), upgraded, "the service was disturbed");
    }
    machine.assert_is_installed(newer);

    #[cfg(windows)]
    {
        step(shell, "an upgrade while another program holds the last of the files");
        let holder = machine.hold("lustrum-app");
        let run = install(newer).run();
        run.assert_failed();
        run.assert_says("can't be replaced");
        run.assert_says("Nothing was changed.");
        assert_eq!(machine.contents_of_programs(), before);
        machine.assert_is_installed(newer);
        drop(holder);
    }

    step(
        shell,
        "uninstalling as the installation has said, with the app open, which keeps the data",
    );
    machine.enable_login_start();
    let app = machine.open_app();
    let run = machine.typed(shell, command_to_remove).run();
    run.assert_says("The data was kept.");
    machine.assert_removal_names_folders(&run, shell);
    machine.assert_is_uninstalled_beside(app, &run, shell);
    path.assert_is_as_before();
    assert!(machine.database().exists());

    step(shell, "uninstalling again, piped, which only has the data to ask about");
    let run = uninstall()
        .piped_from(releases.with_latest(newer))
        .answer_in_terminal("n");
    run.assert_succeeded();
    run.assert_asked(1);
    run.assert_says("The data was kept.");
    assert!(machine.database().exists());

    step(
        shell,
        "installing again, piped, and uninstalling after somebody deleted all programs but the app, beside an entry of \
         somebody else",
    );
    let foreign = machine.add_foreign_entry();
    let run = pipe(newer).run();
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

    step(shell, "installing again, from a folder, beside another program");
    let other = machine.programs().join("other-program");
    fs::write(&other, "").unwrap();
    let from_folder = machine.script(shell, Script::Install).from(releases.files_of(newer));
    from_folder.run().assert_succeeded();
    machine.assert_is_installed(newer);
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
    let run = uninstall()
        .piped_from(releases.with_latest(newer))
        .deleting_data()
        .run();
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

    step(
        shell,
        "installing as the first installation has said, and uninstalling with the data and with the app open",
    );
    machine.turn_off_update_check();
    let command = machine.typed(shell, command_to_upgrade).in_script_that_goes_on();
    command.run().assert_succeeded();
    machine.assert_is_installed(older);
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

    skill(&machine, shell, releases);
}

/// Said before anything is downloaded, which could only fail here.
#[cfg(unix)]
fn unsupported_systems(machine: &Machine, shell: Shell) {
    const NOWHERE: &str = "http://127.0.0.1:9";
    let systems: &[(&[(&str, &str)], &str)] = if cfg!(target_os = "macos") {
        let processor = "case $1 in -m) echo x86_64 ;; *) echo Darwin ;; esac";
        &[
            (&[("sw_vers", "echo 14.7.6")], "it has macOS 14.7.6"),
            (
                &[("uname", processor), ("sysctl", "echo 0")],
                "it has an Intel processor",
            ),
        ]
    } else {
        let processor = "case $1 in -m) echo aarch64 ;; *) echo Linux ;; esac";
        &[
            (&[("uname", processor)], "it has the processor aarch64"),
            (&[("getconf", "echo glibc 2.27")], "it has glibc 2.27"),
            (&[("getconf", "exit 1")], "it doesn't use glibc"),
        ]
    };
    for (tools, reason) in systems {
        step(shell, &format!("a system that isn't supported, because {reason}"));
        let tools = machine.made_up_tools(tools);
        let run = machine
            .script(shell, Script::Install)
            .from(NOWHERE)
            .with_first_on_path(tools)
            .run();
        run.assert_failed();
        run.assert_says(reason);
        run.assert_says("scripts/install.sh --from-source");
        run.assert_never_says(NOWHERE);
        machine.assert_has_no_file();
    }
}

fn skill(machine: &Machine, shell: Shell, releases: &Releases) {
    let install = || {
        machine
            .script(shell, Script::Install)
            .from(releases.with_latest(&releases.older))
    };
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

    step(shell, "saying yes to deleting the data, beside that link");
    assert!(machine.database().exists());
    let run = uninstall().answer_in_terminal("y");
    run.assert_succeeded();
    run.assert_asked(1);
    run.assert_says("The data was deleted.");
    assert!(!machine.database().exists());
    run.assert_says("isn't Lustrum's, so it was kept");
    link.assert_is_as_before();
    link.delete(machine);
    // They were in the configuration, which went too.
    machine.name_more_sources();

    step(shell, "saying yes to the skill, piped");
    #[cfg(target_os = "linux")]
    let icon = machine.link_icon();
    let pipe = machine
        .script(shell, Script::Install)
        .piped_from(releases.with_latest(&releases.older));
    let run = pipe.answer_in_terminal("y");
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
    let upgrade = install().run();
    assert_eq!(read_skill(), edited);
    let removal = uninstall().answer_in_terminal("n");
    assert_eq!(read_skill(), edited);
    for run in [upgrade, removal] {
        run.assert_succeeded();
        run.assert_says("so it was left as it is");
    }
    assert!(machine.database().exists());
    machine.assert_is_uninstalled();
    assert!(!machine.other_skill().exists());

    step(
        shell,
        "removing an unedited skill, piped, and saying yes to deleting the data",
    );
    fs::remove_file(machine.skill()).unwrap();
    let run = install().run();
    run.assert_succeeded();
    run.assert_says(HOW_TO_INSTALL_SKILL);
    assert!(!machine.skill().exists());
    machine.install_skill();
    assert!(machine.database().exists());
    let run = uninstall()
        .piped_from(releases.with_latest(&releases.older))
        .answer_in_terminal("y");
    run.assert_succeeded();
    run.assert_asked(1);
    assert!(!machine.database().exists());
    assert!(!machine.skill().exists());
    assert!(!machine.other_skill().exists());

    for file in others {
        assert_eq!(fs::read_to_string(&file).unwrap(), "made up", "{}", file.display());
        fs::remove_file(file).unwrap();
    }
    machine.assert_has_no_file();
}

fn install_from_checkout(shell: Shell) {
    let machine = Machine::new();
    let install = || machine.script(shell, Script::Install).building_checkout();
    let uninstall = || machine.script(shell, Script::Uninstall);

    step(shell, "building the checkout");
    machine.turn_off_update_check();
    let run = install().run();
    run.assert_succeeded();
    run.assert_never_says("uncommitted changes");
    machine.assert_is_installed_from_checkout(OWN);
    system::assert_is_registered(&machine.program("lustrumd"));

    #[cfg(target_os = "linux")]
    let without_libraries = || install().env("PKG_CONFIG_LIBDIR", "/nowhere");
    #[cfg(target_os = "linux")]
    {
        step(shell, "a system without the libraries that the app is built with");
        let run = without_libraries().run();
        run.assert_failed();
        run.assert_says("lustrum-app is installed, but some of the libraries");
        run.assert_says("Nothing was changed.");
        machine.assert_is_installed_from_checkout(OWN);
    }

    step(shell, "uninstalling what was built");
    uninstall().deleting_data().run().assert_succeeded();
    machine.assert_is_uninstalled();
    machine.assert_has_no_file();

    #[cfg(target_os = "linux")]
    {
        step(shell, "such a system without the app, up to the build");
        let run = without_libraries().env("RUSTFLAGS", "--no-such-option").run();
        run.assert_failed();
        run.assert_says("only the command line is installed");
        run.assert_says("Nothing was changed.");
        machine.assert_has_no_file();
    }
}

fn change_between_release_and_checkout(shell: Shell, releases: &Releases) {
    let machine = Machine::new();
    let install = |version: &str| {
        machine
            .script(shell, Script::Install)
            .from(releases.with_latest(version))
    };
    let build = |version: &str| {
        let start = machine.script(shell, Script::Install).building_checkout();
        start.env("LUSTRUM_VERSION", version)
    };

    step(shell, "from a release to the checkout, with another build folder");
    machine.turn_off_update_check();
    install(OLDER).run().assert_succeeded();
    machine.assert_is_installed(OLDER);
    let mut script = build(NEWER);
    for (name, folder) in machine.other_build_output() {
        script = script.env(name, folder);
    }
    script.run().assert_succeeded();
    machine.assert_is_installed_from_checkout(NEWER);

    step(shell, "an upgrade whose build fails");
    let before = machine.contents_of_programs();
    let service = machine.service();
    let run = build(NEWER).env("RUSTFLAGS", "--no-such-option").run();
    run.assert_failed();
    run.assert_says("Nothing was changed.");
    assert_eq!(machine.contents_of_programs(), before);
    assert_eq!(machine.service(), service, "the service was disturbed");

    #[cfg(unix)]
    {
        step(shell, "an upgrade that is interrupted while it builds");
        let run = build(NEWEST).interrupt_after("Building Lustrum");
        assert_eq!(run.code, Some(130));
        run.assert_says("Nothing was changed.");
        assert_eq!(machine.contents_of_programs(), before);
        machine.assert_is_installed_from_checkout(NEWER);
        assert_eq!(machine.service(), service, "the service was disturbed");
    }

    step(shell, "from the checkout to a release");
    install(NEWER).run().assert_succeeded();
    machine.assert_is_installed(NEWER);

    machine
        .script(shell, Script::Uninstall)
        .deleting_data()
        .run()
        .assert_succeeded();
    machine.assert_is_uninstalled();
    machine.assert_has_no_file();
}

/// Runs what follows a failure too, but only where the machine can be put back for it.
#[derive(Default)]
struct Attempts {
    failed: Vec<String>,
}

impl Attempts {
    fn run(&mut self, shell: Shell, what: &str, scenario: impl FnOnce()) {
        if cfg!(unix) && !self.failed.is_empty() {
            println!("\n##### {shell:?}, {what}: left out, because another one has failed");
            return;
        }
        if panic::catch_unwind(AssertUnwindSafe(scenario)).is_ok() {
            println!("\n##### {shell:?}, {what}: passed");
            return;
        }
        println!("\n##### {shell:?}, {what}: FAILED, for the last reason above");
        self.failed.push(format!("{shell:?}, {what}"));
        #[cfg(windows)]
        machine::start_over();
    }

    fn assert_all_passed(self) {
        assert!(self.failed.is_empty(), "failed: {:?}", self.failed);
    }
}

fn install_from_releases(attempts: &mut Attempts, releases: &Releases) {
    for shell in Shell::all().iter().copied() {
        attempts.run(shell, "from a release", || {
            install_upgrade_and_uninstall(shell, releases)
        });
    }
}

#[test]
#[ignore = "it installs Lustrum for real, so it only runs on a CI machine"]
fn the_scripts_install_upgrade_and_uninstall() {
    let mut attempts = Attempts::default();
    let builder = Shell::building_the_checkout();
    attempts.run(builder, "from the checkout", || install_from_checkout(builder));
    let releases = Releases::build(machine::folder_for_releases(), OLDER, NEWER);
    install_from_releases(&mut attempts, &releases);
    for shell in Shell::installing_what_is_built().iter().copied() {
        attempts.run(shell, "from one to the other", || {
            change_between_release_and_checkout(shell, &releases);
        });
    }
    attempts.assert_all_passed();
}

#[test]
#[ignore = "it installs Lustrum for real, so it only runs on a CI machine"]
fn a_finished_release_installs_upgrades_and_uninstalls() {
    let mut attempts = Attempts::default();
    let releases = Releases::given(machine::folder_for_releases(), OWN);
    install_from_releases(&mut attempts, &releases);
    attempts.assert_all_passed();
}
