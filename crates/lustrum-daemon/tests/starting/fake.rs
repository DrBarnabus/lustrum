use std::{
    env,
    process::{self, exit},
    sync::Mutex,
    thread,
    time::Duration,
};

use lustrum_daemon::{Claim, Environment, FolderError};
use lustrum_protocol::{
    ALREADY_RUNNING, ClientMessage, Hello, Request, ServiceMessage,
    connection::{Listener, Stream},
    frame::{self, Frame},
};

/// The versions of the program and of the protocol.
pub const VERSIONS: &str = "FAKE_LUSTRUMD";

/// Instead of the versions, for a `lustrumd` that never gets as far as listening.
pub const NEVER_READY: &str = "never ready";

/// A `lustrumd` of another version, which can do nothing but say hello and stop.
pub fn run() {
    let versions = env::var(VERSIONS).unwrap();
    if versions == NEVER_READY {
        let _claim = Claim::take(&Environment::read().unwrap()).unwrap();
        thread::sleep(Duration::from_mins(1));
        return;
    }
    let (program_version, protocol_version) = versions.split_once(' ').unwrap();
    if env::args().nth(1).as_deref() == Some("--version") {
        println!("lustrumd {program_version}");
        return;
    }
    let hello = Hello {
        protocol_version: protocol_version.parse().unwrap(),
        program_version: program_version.to_owned(),
    };
    let environment = Environment::read().unwrap();
    let claim = match Claim::take(&environment) {
        Ok(claim) => Mutex::new(Some(claim)),
        Err(FolderError::AlreadyRunning) => exit(ALREADY_RUNNING.into()),
        Err(error) => panic!("{error}"),
    };
    let listener = Listener::open(&environment.home.state_folder().unwrap()).unwrap();
    thread::scope(|scope| {
        loop {
            let stream = listener.accept().unwrap();
            scope.spawn(|| converse(stream, &hello, &claim));
        }
    });
}

fn converse(stream: Stream, hello: &Hello, claim: &Mutex<Option<Claim>>) {
    let send = |frame: Frame| frame.write(&mut &stream);
    let is_greeted = send(Frame::new(hello).unwrap()).is_ok()
        && matches!(frame::read_body(&mut &stream, frame::MAX_FRAME_BYTES), Ok(Some(_)));
    if !is_greeted {
        return;
    }
    while let Ok(Some(message)) = frame::read::<ClientMessage>(&mut &stream) {
        if message.request == Request::Stop {
            let _ = send(Frame::new(&ServiceMessage::Stopping { id: message.id }).unwrap());
            drop(claim.lock().unwrap().take());
            process::exit(0);
        }
    }
}
