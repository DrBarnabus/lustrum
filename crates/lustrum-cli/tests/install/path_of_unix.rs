use std::{
    env, fs,
    path::{Path as FilePath, PathBuf},
    process::Command,
};

use super::{
    output_of,
    script::{Run, Shell, Start, forget_folders},
};

/// It isn't valid UTF-8, and its last line isn't ended.
const BEFORE: &[u8] = b"# caf\xe9\nalias example='true'";

const LINE: &str = r#"export PATH="$HOME/.local/bin:$PATH""#;

/// How a new terminal starts it, and the file that this reads.
struct UserShell {
    program: &'static str,
    options: &'static str,
    file: &'static str,
}

const SHELLS: &[UserShell] = if cfg!(target_os = "macos") {
    &[
        UserShell {
            program: "/bin/zsh",
            options: "-lic",
            file: ".zshrc",
        },
        UserShell {
            program: "/bin/bash",
            options: "-lic",
            file: ".bash_profile",
        },
    ]
} else {
    &[UserShell {
        program: "/bin/bash",
        options: "-ic",
        file: ".bashrc",
    }]
};

pub struct Path {
    programs: PathBuf,
    home: PathBuf,
}

impl Path {
    pub fn with_awkward_content(programs: PathBuf) -> Self {
        let path = Self {
            programs,
            home: env::home_dir().unwrap(),
        };
        for shell in SHELLS {
            fs::write(path.home.join(shell.file), BEFORE).unwrap();
        }
        path
    }

    #[track_caller]
    pub fn assert_is_as_before(&self) {
        for shell in SHELLS {
            assert_eq!(fs::read(self.home.join(shell.file)).unwrap(), BEFORE);
        }
        for file in [".zshrc", ".bashrc", ".bash_profile", ".bash_login", ".profile"] {
            let is_read = SHELLS.iter().any(|shell| shell.file == file);
            assert_eq!(self.home.join(file).exists(), is_read, "{file}");
        }
    }

    /// The workflow says in `SHELL` that the first one is the user's.
    #[track_caller]
    pub fn assert_is_explained(&self, run: &Run) {
        self.assert_says(run, &advice_for(&self.home.join(SHELLS.first().unwrap().file)));
    }

    #[track_caller]
    fn assert_says(&self, run: &Run, advice: &str) {
        run.assert_has_line(&format!("{} isn't on your PATH. {advice}", self.programs.display()));
    }

    #[track_caller]
    pub fn assert_advice_works(&self, _shell: Shell, install: impl Fn() -> Start) {
        for (shell, advice) in [
            ("/usr/bin/fish", "Run this once in fish: fish_add_path ~/.local/bin"),
            ("/bin/tcsh", "Add this folder to it in the way of your shell."),
        ] {
            let run = install().env("SHELL", shell).run();
            run.assert_succeeded();
            self.assert_says(&run, advice);
        }
        for shell in SHELLS {
            let file = self.home.join(shell.file);
            let run = install().env("SHELL", shell.program).run();
            run.assert_succeeded();
            self.assert_says(&run, &advice_for(&file));
            fs::write(&file, format!("{LINE}\n")).unwrap();
            let found = output_of(forget_folders(
                Command::new(shell.program).args([shell.options, "command -v lustrum"]),
            ));
            // Bash on macOS can say something about itself first.
            let found = found.lines().last().unwrap();
            assert_eq!(FilePath::new(found), self.programs.join("lustrum"));
            fs::write(&file, BEFORE).unwrap();
        }
    }
}

fn advice_for(file: &FilePath) -> String {
    format!("Add this line to {}, and open a new terminal: {LINE}", file.display())
}
