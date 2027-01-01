//! The entry in the Start menu.
#![allow(unsafe_code)]

use std::{
    io::{self, ErrorKind},
    path::{self, Path},
};

use tempfile::Builder;

use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile},
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{HSTRING, Interface, w},
};

use crate::replace::replace;

/// Writes a shortcut to a program, over one that is there already, and never leaves half of one. The icon is the
/// program's own.
pub fn write(shortcut: &Path, program: &Path) -> io::Result<()> {
    let shortcut = path::absolute(shortcut)?;
    let folder = shortcut.parent().ok_or(ErrorKind::InvalidInput)?;
    let new = Builder::new().prefix(".lustrum-").tempfile_in(folder)?.into_temp_path();
    let new_name = HSTRING::from(&*new);
    let program = HSTRING::from(program);
    // SAFETY: nothing else on this thread needs another kind of apartment, and the strings outlive the calls.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&program)?;
        link.SetDescription(w!("Local analytics for Claude Code"))?;
        link.cast::<IPersistFile>()?.Save(&new_name, true)?;
    }
    replace(&shortcut, new)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use windows::Win32::{Storage::FileSystem::WIN32_FIND_DATAW, System::Com::STGM_READ, UI::Shell::SLGP_RAWPATH};

    use super::*;

    fn program_of(shortcut: &Path) -> PathBuf {
        let mut path = [0; 1024];
        // SAFETY: `write` has set up COM on this thread, and everything that is passed outlives the calls.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Load(&HSTRING::from(shortcut), STGM_READ)
                .unwrap();
            let mut found = WIN32_FIND_DATAW::default();
            link.GetPath(&mut path, &raw mut found, SLGP_RAWPATH.0.cast_unsigned())
                .unwrap();
        }
        String::from_utf16_lossy(&path).trim_end_matches('\0').into()
    }

    #[test]
    fn a_shortcut_leads_to_its_program_whatever_the_folders_are_called() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("Zoë → 工具");
        std::fs::create_dir(&folder).unwrap();
        let shortcut = folder.join("Lustrum.lnk");
        for name in ["first.exe", "second.exe"] {
            let program = folder.join(name);
            std::fs::write(&program, "").unwrap();
            write(&shortcut, &program).unwrap();
            assert_eq!(program_of(&shortcut), program);
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3, "something else is left");
    }

    #[test]
    fn a_shortcut_that_somebody_reads_is_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let shortcut = folder.path().join("Lustrum.lnk");
        write(&shortcut, &folder.path().join("first.exe")).unwrap();
        let _reader = std::fs::File::open(&shortcut).unwrap();
        let program = folder.path().join("second.exe");
        write(&shortcut, &program).unwrap();
        assert_eq!(program_of(&shortcut), program);
    }
}
