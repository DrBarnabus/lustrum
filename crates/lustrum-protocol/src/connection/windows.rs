#![allow(unsafe_code)]

use std::{
    fs::{self, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    mem,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr, thread,
    time::{Duration, Instant},
};

use interprocess::{
    local_socket::{GenericFilePath, Listener, ListenerOptions, Stream, prelude::*},
    os::windows::{
        local_socket::ListenerOptionsExt, named_pipe::local_socket::Stream as PipeStream,
        security_descriptor::SecurityDescriptor,
    },
};
use serde::{Deserialize, Serialize};
use widestring::{U16CStr, U16CString};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_BUSY, ERROR_SUCCESS, LocalFree},
    Security::{
        Authorization::{ConvertSidToStringSidW, GetSecurityInfo, SE_KERNEL_OBJECT},
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    Storage::FileSystem::{FILE_FLAG_OVERLAPPED, SECURITY_IDENTIFICATION},
    System::{
        IO::CancelIoEx,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

use super::{ConnectError, ListenError};

const TIME_BETWEEN_TRIES: Duration = Duration::from_millis(5);

/// How clients find the pipe, whose name is new at each start, so that nobody else can take it first.
///
/// Clients of every version read this file, so neither its name nor what is in it ever changes.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PipeFile {
    pipe: String,
    /// Tells a copy of the folder, in which no service runs, from the original.
    state_folder: String,
}

impl PipeFile {
    fn path(state_folder: &Path) -> PathBuf {
        state_folder.join("lustrumd.pipe")
    }

    fn new(state_folder: &Path) -> io::Result<Self> {
        let mut random = [0; 16];
        getrandom::fill(&mut random)?;
        Ok(Self {
            pipe: format!(r"\\.\pipe\lustrum-{:032x}", u128::from_ne_bytes(random)),
            state_folder: canonical(state_folder)?,
        })
    }

    /// The file is always whole, even if this is cut short.
    fn write(&self, state_folder: &Path) -> io::Result<()> {
        let path = Self::path(state_folder);
        let new = path.with_added_extension("new");
        fs::write(&new, serde_json::to_vec(self)?)?;
        fs::rename(&new, &path)
    }

    /// `None` if it says nothing of a service in this folder.
    fn read(state_folder: &Path) -> io::Result<Option<Self>> {
        let content = match fs::read(Self::path(state_folder)) {
            Ok(content) => content,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let canonical = canonical(state_folder)?;
        let file = serde_json::from_slice::<Self>(&content).ok();
        Ok(file.filter(|file| file.state_folder == canonical))
    }
}

fn canonical(folder: &Path) -> io::Result<String> {
    Ok(fs::canonicalize(folder)?.to_string_lossy().into_owned())
}

pub fn listen(state_folder: &Path) -> Result<Listener, ListenError> {
    let file = PipeFile::new(state_folder)?;
    let user = current_user()?;
    let access = U16CString::from_str_truncate(format!("O:{user}D:P(A;;GA;;;{user})"));
    // Fails if the pipe exists already, whoever it belongs to.
    let listener = ListenerOptions::new()
        .name(file.pipe.as_str().to_fs_name::<GenericFilePath>()?)
        .security_descriptor(SecurityDescriptor::deserialize(&access)?)
        .create_sync()?;
    file.write(state_folder)?;
    Ok(listener)
}

pub fn accept(listener: &Listener) -> io::Result<Stream> {
    listener.accept()
}

pub fn connect(patience: Duration, state_folder: &Path) -> Result<Stream, ConnectError> {
    let file = PipeFile::read(state_folder).map_err(|error| match error.kind() {
        ErrorKind::PermissionDenied => ConnectError::Denied,
        _ => error.into(),
    })?;
    let file = file.ok_or(ConnectError::NotRunning)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).custom_flags(FILE_FLAG_OVERLAPPED);
    // Another user's pipe could otherwise act in this user's name before it is found out.
    options.security_qos_flags(SECURITY_IDENTIFICATION);
    let started = Instant::now();
    let pipe = loop {
        match options.open(&file.pipe) {
            Ok(pipe) => break OwnedHandle::from(pipe),
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY.cast_signed()) => {
                if started.elapsed() >= patience {
                    return Err(ConnectError::Busy);
                }
                thread::sleep(TIME_BETWEEN_TRIES);
            }
            Err(error) => {
                return Err(match error.kind() {
                    ErrorKind::NotFound => ConnectError::NotRunning,
                    ErrorKind::PermissionDenied => ConnectError::Denied,
                    _ => error.into(),
                });
            }
        }
    };
    // Another user can only have the name if the service that chose it has gone.
    if !matches!(is_of_current_user(pipe.as_handle()), Ok(true)) {
        return Err(ConnectError::NotRunning);
    }
    let stream = PipeStream::try_from(pipe).map_err(io::Error::from)?;
    Ok(stream.into())
}

pub fn read(mut stream: &Stream, buffer: &mut [u8], _is_closed: impl Fn() -> bool) -> io::Result<usize> {
    stream.read(buffer)
}

pub fn write(mut stream: &Stream, bytes: &[u8], _is_closed: impl Fn() -> bool) -> io::Result<usize> {
    stream.write(bytes)
}

pub fn interrupt(stream: &Stream) {
    let Stream::NamedPipe(stream) = stream;
    // SAFETY: the handle is open for as long as the stream is borrowed, and without an `OVERLAPPED` every operation on
    // it is meant.
    unsafe { CancelIoEx(stream.as_handle().as_raw_handle(), ptr::null()) };
}

/// Otherwise a thread would wait until the other side has read everything, which it may never do. It can still read what
/// has been written.
pub fn prepare_to_drop(stream: &Stream) {
    let Stream::NamedPipe(stream) = stream;
    stream.inner().assume_flushed();
}

fn current_user() -> io::Result<String> {
    let mut token = ptr::null_mut();
    // SAFETY: the pseudo-handle of this process is always valid, and `token` can be written to.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle was just opened, and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    // A `TOKEN_USER` is followed by the ID it points to, which has at most 68 bytes.
    let mut user = [0_u64; 16];
    let mut length = 0;
    // SAFETY: `user` can be written to for as many bytes as its size, and is aligned for a `TOKEN_USER`.
    let is_read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            mem::size_of_val(&user) as u32,
            &raw mut length,
        )
    };
    if is_read == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above has put a `TOKEN_USER` there, whose ID is valid for as long as `user`.
    unsafe { text_of((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
}

/// Nobody can make another user the owner of what they create.
fn is_of_current_user(object: BorrowedHandle<'_>) -> io::Result<bool> {
    let owner = security_of(object, OWNER_SECURITY_INFORMATION, |owner, _| {
        // SAFETY: the owner was asked for, and is valid until this returns.
        unsafe { text_of(owner) }
    })??;
    Ok(owner == current_user()?)
}

/// What isn't asked for is null.
fn security_of<T>(
    object: BorrowedHandle<'_>,
    parts: u32,
    read: impl FnOnce(PSID, PSECURITY_DESCRIPTOR) -> T,
) -> io::Result<T> {
    let mut owner = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: the handle is open, and both pointers can be written to. The others may be null.
    let error = unsafe {
        GetSecurityInfo(
            object.as_raw_handle(),
            SE_KERNEL_OBJECT,
            parts,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if error != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(error.cast_signed()));
    }
    let result = read(owner, descriptor);
    // SAFETY: the call above has allocated it, and nothing refers to it any more.
    unsafe { LocalFree(descriptor) };
    Ok(result)
}

/// # Safety
///
/// `user` must point to a valid security identifier.
unsafe fn text_of(user: PSID) -> io::Result<String> {
    let mut text = ptr::null_mut();
    // SAFETY: the caller vouches for `user`, and `text` can be written to.
    if unsafe { ConvertSidToStringSidW(user, &raw mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above has allocated a string that ends with a zero. It is only freed afterwards, and once.
    unsafe {
        let copy = U16CStr::from_ptr_str(text).to_string_lossy();
        LocalFree(text.cast());
        Ok(copy)
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs::File};

    use interprocess::os::windows::security_descriptor::{AsSecurityDescriptorExt, BorrowedSecurityDescriptor};
    use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;

    use super::*;
    use crate::connection::{
        self,
        tests::{connected, state_folder},
    };

    const OWNER_AND_ACCESS: u32 = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;

    fn access_to(stream: &connection::Stream) -> String {
        let Stream::NamedPipe(pipe) = &stream.inner;
        security_of(pipe.as_handle(), OWNER_AND_ACCESS, |_, descriptor| {
            // SAFETY: the descriptor is valid until this returns.
            let descriptor = unsafe { BorrowedSecurityDescriptor::from_ptr(descriptor) };
            descriptor
                .serialize(OWNER_AND_ACCESS, U16CStr::to_string_lossy)
                .unwrap()
        })
        .unwrap()
    }

    fn access_of_current_user_only() -> String {
        let user = current_user().unwrap();
        // For a pipe, all access is the same as all file access.
        let access = U16CString::from_str_truncate(format!("O:{user}D:P(A;;FA;;;{user})"));
        let descriptor = SecurityDescriptor::deserialize(&access).unwrap();
        descriptor
            .serialize(OWNER_AND_ACCESS, U16CStr::to_string_lossy)
            .unwrap()
    }

    /// Every released version reads this file. If this fails, change the code, never the test.
    #[test]
    fn how_the_pipe_is_found_never_changes() {
        let folder = state_folder();
        let file = PipeFile {
            pipe: r"\\.\pipe\lustrum-1f".to_owned(),
            state_folder: r"C:\Sam".to_owned(),
        };

        file.write(folder.path()).unwrap();

        assert_eq!(
            fs::read_to_string(folder.path().join("lustrumd.pipe")).unwrap(),
            r#"{"pipe":"\\\\.\\pipe\\lustrum-1f","state_folder":"C:\\Sam"}"#
        );
        let later = r#"{"new":1,"state_folder":"C:\\Sam","pipe":"\\\\.\\pipe\\lustrum-1f"}"#;
        assert_eq!(serde_json::from_str::<PipeFile>(later).unwrap(), file);
    }

    #[test]
    fn each_start_has_a_pipe_that_nobody_can_guess() {
        let folder = state_folder();
        let mut pipes = [(); 2].map(|()| {
            let _listener = listen(folder.path()).unwrap();
            PipeFile::read(folder.path()).unwrap().unwrap().pipe
        });

        assert_ne!(pipes[0], pipes[1]);
        for pipe in &mut pipes {
            let random = pipe.strip_prefix(r"\\.\pipe\lustrum-").unwrap();
            assert_eq!(random.len(), 32);
        }
    }

    #[test]
    fn a_file_that_leads_nowhere_means_that_no_service_runs() {
        let folder = state_folder();
        let connect = |folder| connect(Duration::ZERO, folder);
        let state_folder = canonical(folder.path()).unwrap();
        // The last one belongs to Windows, and everyone may open it.
        for pipe in [r"\\.\pipe\lustrum-gone", r"\\.\pipe\srvsvc"] {
            let file = PipeFile {
                pipe: pipe.to_owned(),
                state_folder: state_folder.clone(),
            };
            file.write(folder.path()).unwrap();
            assert!(
                matches!(connect(folder.path()), Err(ConnectError::NotRunning)),
                "{pipe}"
            );
        }

        fs::write(PipeFile::path(folder.path()), "{").unwrap();
        assert!(matches!(connect(folder.path()), Err(ConnectError::NotRunning)));
        let _listener = listen(folder.path()).unwrap();
        connect(folder.path()).unwrap();
    }

    #[test]
    fn a_copy_of_the_folder_does_not_lead_to_the_service() {
        let (folder, copy) = (state_folder(), state_folder());
        let _listener = listen(folder.path()).unwrap();

        fs::copy(PipeFile::path(folder.path()), PipeFile::path(copy.path())).unwrap();

        assert!(matches!(
            connect(Duration::ZERO, copy.path()),
            Err(ConnectError::NotRunning)
        ));
    }

    #[test]
    fn only_its_user_may_use_the_pipe() {
        let folder = state_folder();
        let (client, service) = connected(folder.path());

        for side in [&client, &service] {
            assert_eq!(access_to(side), access_of_current_user_only());
        }
    }

    #[test]
    fn a_client_that_is_kept_from_the_pipe_is_told_so() {
        let folder = state_folder();
        let file = PipeFile::new(folder.path()).unwrap();
        let nobody = U16CString::from_str_truncate("D:P");
        let _listener = ListenerOptions::new()
            .name(file.pipe.as_str().to_fs_name::<GenericFilePath>().unwrap())
            .security_descriptor(SecurityDescriptor::deserialize(&nobody).unwrap())
            .create_sync()
            .unwrap();
        file.write(folder.path()).unwrap();

        assert!(matches!(
            connect(Duration::ZERO, folder.path()),
            Err(ConnectError::Denied)
        ));
    }

    #[test]
    fn a_service_that_accepts_nobody_any_more_is_busy() {
        let folder = state_folder();
        let (_client, _service) = connected(folder.path());

        let second = connect(Duration::ZERO, folder.path());

        assert!(matches!(second, Err(ConnectError::Busy)));
    }

    #[test]
    fn what_belongs_to_another_user_is_recognised() {
        let folder = state_folder();
        let (client, _service) = connected(folder.path());
        let Stream::NamedPipe(pipe) = &client.inner;
        let system_file = Path::new(&env::var_os("SystemRoot").unwrap()).join(r"System32\kernel32.dll");
        let system_file = File::open(system_file).unwrap();

        assert!(is_of_current_user(pipe.as_handle()).unwrap());
        assert!(!is_of_current_user(system_file.as_handle()).unwrap());
    }
}
