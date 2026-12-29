use std::{io::ErrorKind, path::PathBuf};

use winreg::{
    RegKey, RegValue,
    enums::{HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_EXPAND_SZ},
    types::ToRegValue,
};

use super::script::{Run, Shell, Start};

pub struct Path {
    programs: PathBuf,
    before: RegValue<'static>,
}

fn environment() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags("Environment", KEY_ALL_ACCESS)
        .unwrap()
}

/// It is in the same registry.
pub fn forget_login_start() {
    let run = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\Run", KEY_ALL_ACCESS)
        .unwrap();
    if let Err(error) = run.delete_value("Lustrum") {
        assert_eq!(error.kind(), ErrorKind::NotFound);
    }
}

impl Path {
    /// Longer than what `setx` keeps, with a variable, and with a character that not every code page has.
    pub fn with_awkward_content(programs: PathBuf) -> Self {
        let mut entries = vec![r"%USERPROFILE%\tools".to_owned(), r"C:\Zoë → 工具".to_owned()];
        entries.extend((0..40).map(|number| format!(r"C:\a folder that is only here to make this long {number}")));
        let before = RegValue {
            bytes: entries.join(";").to_reg_value().bytes.into_owned().into(),
            vtype: REG_EXPAND_SZ,
        };
        environment().set_raw_value("Path", &before).unwrap();
        Self { programs, before }
    }

    #[track_caller]
    pub fn assert_is_as_before(&self) {
        assert_eq!(environment().get_raw_value("Path").unwrap(), self.before);
    }

    #[track_caller]
    pub fn assert_is_explained(&self, run: &Run) {
        run.assert_has_line(&format!(
            "{} isn't on your PATH. Search the Start menu for 'environment variables', choose 'Edit environment \
             variables for your account', add this folder to Path, and open a new terminal.",
            self.programs.display()
        ));
    }

    /// The advice is the same in every shell, and only a person can follow it.
    #[track_caller]
    pub fn assert_advice_works(&self, _shell: Shell, _install: impl Fn() -> Start) {}
}
