//! The terminal of whoever starts a program that has no console window of its own.
#![allow(unsafe_code)]

#[cfg(windows)]
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType},
    System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, FreeConsole, GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    },
};

#[cfg(windows)]
const STANDARD_HANDLES: [STD_HANDLE; 3] = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];

/// On Windows, a program without a console opens no window, but isn't connected to the terminal that it is started from
/// either. This connects it, and leaves alone what is redirected. Elsewhere, there is nothing to do.
///
/// Unless it is released, the terminal stays connected until the program ends. Ctrl+C in it, or closing it, ends the
/// program too.
pub struct ParentTerminal {
    #[cfg(windows)]
    is_attached: bool,
}

#[cfg(windows)]
impl ParentTerminal {
    pub fn attach() -> Self {
        let handles = STANDARD_HANDLES.map(|name| {
            // SAFETY: it has no preconditions.
            (name, unsafe { GetStdHandle(name) })
        });
        // Without a terminal, a handle can only be used if it leads somewhere else.
        // SAFETY: a handle that isn't open has an unknown type, without any other effect.
        let redirected = handles.map(|(_, handle)| unsafe { GetFileType(handle) } != FILE_TYPE_UNKNOWN);
        // SAFETY: it has no preconditions, and fails without any other effect if there is no terminal.
        let is_attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0;
        // Unless the parent said so in its own way, all of them lead to the terminal now.
        for ((name, handle), is_redirected) in handles.into_iter().zip(redirected) {
            if is_redirected {
                // SAFETY: the handle was open before, and attaching closes none.
                unsafe { SetStdHandle(name, handle) };
            }
        }
        Self { is_attached }
    }

    /// What is written to the terminal from now on is lost. What is redirected isn't affected.
    pub fn release(self) {
        if !self.is_attached {
            return;
        }
        // The terminal's handles are closed with it, and their numbers can then belong to anything.
        for name in STANDARD_HANDLES {
            let mut mode = 0;
            // SAFETY: `mode` outlives the call, which fails for a handle that doesn't lead to a terminal.
            let leads_to_terminal = unsafe { GetConsoleMode(GetStdHandle(name), &raw mut mode) } != 0;
            if leads_to_terminal {
                // SAFETY: a program without a console starts without these handles too.
                unsafe { SetStdHandle(name, std::ptr::null_mut()) };
            }
        }
        // SAFETY: it has no preconditions, and no standard handle leads to the terminal any more.
        unsafe { FreeConsole() };
    }
}

#[cfg(not(windows))]
impl ParentTerminal {
    pub fn attach() -> Self {
        Self {}
    }

    pub fn release(self) {}
}
