use std::{
    fs::{self, Permissions},
    io::{self, ErrorKind, Read, Write},
    net::Shutdown,
    os::unix::{fs::PermissionsExt, net::SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};

use interprocess::local_socket::{ConnectOptions, GenericFilePath, Listener, ListenerOptions, Stream, prelude::*};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
    process::geteuid,
};

use super::{ConnectError, ListenError};

/// Closing a connection ends every wait at once. This is only there in case the system misses it.
const LONGEST_WAIT: Timespec = Timespec { tv_sec: 10, tv_nsec: 0 };

/// Clients of every version look for it here.
fn socket(state_folder: &Path) -> PathBuf {
    state_folder.join("lustrumd.sock")
}

pub fn listen(state_folder: &Path) -> Result<Listener, ListenError> {
    let socket = socket(state_folder);
    if SocketAddr::from_pathname(&socket).is_err() {
        return Err(ListenError::PathTooLong);
    }
    let name = socket.as_path().to_fs_name::<GenericFilePath>()?;
    let listener = ListenerOptions::new().name(name).try_overwrite(true).create_sync()?;
    // Whoever connects before this is still turned away by `accept`.
    fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub fn accept(listener: &Listener) -> io::Result<Stream> {
    loop {
        let stream = listener.accept()?;
        if matches!(is_of_current_user(&stream), Ok(true)) && stream.set_nonblocking(true).is_ok() {
            return Ok(stream);
        }
    }
}

/// Waits for room by itself, for as long as it takes.
pub fn connect(_patience: Duration, state_folder: &Path) -> Result<Stream, ConnectError> {
    let socket = socket(state_folder);
    if SocketAddr::from_pathname(&socket).is_err() {
        return Err(ConnectError::NotRunning);
    }
    let name = socket.as_path().to_fs_name::<GenericFilePath>()?;
    let stream = ConnectOptions::new()
        .name(name)
        .connect_sync()
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => ConnectError::NotRunning,
            ErrorKind::PermissionDenied => ConnectError::Denied,
            _ => error.into(),
        })?;
    if is_of_current_user(&stream)? {
        stream.set_nonblocking(true)?;
        Ok(stream)
    } else {
        Err(ConnectError::OtherUser)
    }
}

fn is_of_current_user(stream: &Stream) -> io::Result<bool> {
    Ok(stream.peer_creds()?.euid() == Some(geteuid().as_raw()))
}

pub fn read(mut stream: &Stream, buffer: &mut [u8], is_closed: impl Fn() -> bool) -> io::Result<usize> {
    when_ready(stream, PollFlags::IN, LONGEST_WAIT, is_closed, || stream.read(buffer))
}

pub fn write(mut stream: &Stream, bytes: &[u8], is_closed: impl Fn() -> bool) -> io::Result<usize> {
    when_ready(stream, PollFlags::OUT, LONGEST_WAIT, is_closed, || stream.write(bytes))
}

/// The operation must not wait by itself, because macOS can then miss that the connection is closed.
fn when_ready(
    stream: &Stream,
    readiness: PollFlags,
    longest_wait: Timespec,
    is_closed: impl Fn() -> bool,
    mut operation: impl FnMut() -> io::Result<usize>,
) -> io::Result<usize> {
    let Stream::UdSocket(socket) = stream;
    while !is_closed() {
        match operation() {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            result => return result,
        }
        match poll(&mut [PollFd::new(socket.inner(), readiness)], Some(&longest_wait)) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(ErrorKind::BrokenPipe.into())
}

pub fn interrupt(stream: &Stream) {
    let Stream::UdSocket(stream) = stream;
    // If the other side sends no more, macOS refuses to end both at once and leaves writing open.
    let _ = stream.inner().shutdown(Shutdown::Read);
    let _ = stream.inner().shutdown(Shutdown::Write);
}

/// On macOS, a process that starts just as a client is accepted can inherit the socket, and would keep it open.
pub fn prepare_to_drop(stream: &Stream) {
    interrupt(stream);
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, os::unix::net::UnixListener, thread};

    use crate::connection::{
        ConnectError, ListenError, Listener, Stream,
        tests::{MUCH, assert_leads_to, connected, state_folder},
    };

    use super::*;

    #[test]
    fn only_its_user_may_use_the_socket() {
        let folder = state_folder();
        let _listener = Listener::open(folder.path()).unwrap();

        let socket = fs::metadata(folder.path().join("lustrumd.sock")).unwrap();

        assert_eq!(socket.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_socket_that_was_left_behind_is_replaced() {
        let folder = state_folder();
        let socket = folder.path().join("lustrumd.sock");
        drop(UnixListener::bind(&socket).unwrap());
        assert!(socket.exists());
        assert!(matches!(Stream::connect(folder.path()), Err(ConnectError::NotRunning)));

        let listener = Listener::open(folder.path()).unwrap();

        assert_leads_to(&listener, folder.path());
        drop(listener);
        assert!(!socket.exists());
    }

    #[test]
    fn a_client_that_is_kept_from_the_socket_is_told_so() {
        let folder = state_folder();
        let _listener = Listener::open(folder.path()).unwrap();
        fs::set_permissions(folder.path().join("lustrumd.sock"), Permissions::from_mode(0o000)).unwrap();

        assert!(matches!(Stream::connect(folder.path()), Err(ConnectError::Denied)));
    }

    #[test]
    fn closing_ends_a_write_to_a_client_that_stopped_sending() {
        let folder = state_folder();
        let (client, service) = connected(folder.path());
        let super::Stream::UdSocket(socket) = &client.inner;
        socket.inner().shutdown(Shutdown::Write).unwrap();

        thread::scope(|scope| {
            let writing = scope.spawn(|| (&service).write_all(&vec![0; MUCH]));
            // Until nothing more fits.
            thread::sleep(Duration::from_millis(100));

            service.close();

            writing.join().unwrap().unwrap_err();
        });
    }

    #[test]
    fn dropping_ends_a_connection_that_another_process_has_inherited() {
        let folder = state_folder();
        let (client, service) = connected(folder.path());
        let super::Stream::UdSocket(socket) = &service.inner;
        let _inherited = socket.inner().try_clone().unwrap();
        (&service).write_all(b"a").unwrap();

        drop(service);

        let mut socket = &client.inner;
        let mut buffer = [0; 2];
        assert_eq!(socket.read(&mut buffer).unwrap(), 1);
        assert_eq!(socket.read(&mut buffer).unwrap(), 0);
    }

    #[test]
    fn neither_side_waits_inside_the_socket() {
        let folder = state_folder();
        let (client, service) = connected(folder.path());

        for side in [&client, &service] {
            let mut socket = &side.inner;
            assert_eq!(socket.read(&mut [0]).unwrap_err().kind(), ErrorKind::WouldBlock);
        }
    }

    #[test]
    fn a_wait_that_nothing_wakes_still_ends_after_closing() {
        let folder = state_folder();
        let (client, _service) = connected(folder.path());
        let soon = Timespec {
            tv_sec: 0,
            tv_nsec: 10_000_000,
        };
        let looks = Cell::new(0);
        let is_closed = || looks.replace(looks.get() + 1) == 3;

        let read = when_ready(&client.inner, PollFlags::IN, soon, is_closed, || {
            Err(ErrorKind::WouldBlock.into())
        });

        assert_eq!(read.unwrap_err().kind(), ErrorKind::BrokenPipe);
        assert_eq!(looks.get(), 4);
    }

    #[test]
    fn a_path_that_is_too_long_for_a_socket_is_reported_as_such() {
        let folder = state_folder();
        let long = folder.path().join("x".repeat(100));
        fs::create_dir(&long).unwrap();

        assert!(matches!(Listener::open(&long), Err(ListenError::PathTooLong)));
        assert!(matches!(Stream::connect(&long), Err(ConnectError::NotRunning)));
    }
}
