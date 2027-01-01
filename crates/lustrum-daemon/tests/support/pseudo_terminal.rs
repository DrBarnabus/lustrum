use std::{
    env,
    io::{Read, Write},
    process::Command,
    sync::{Arc, Mutex},
    thread,
};

use portable_pty::{CommandBuilder, PtyPair, PtySize, native_pty_system};

pub const CURSOR_POSITION: &[u8] = b"\x1b[1;1R";

pub fn open() -> (PtyPair, Box<dyn Write + Send>, Arc<Mutex<Vec<u8>>>) {
    let size = PtySize {
        rows: 100,
        cols: 400,
        ..PtySize::default()
    };
    let terminal = native_pty_system().openpty(size).unwrap();
    let mut input = terminal.master.take_writer().unwrap();
    // Windows starts nothing in a new terminal until that has said where its cursor is.
    if cfg!(windows) {
        input.write_all(CURSOR_POSITION).unwrap();
    }
    let mut output = terminal.master.try_clone_reader().unwrap();
    let shown = Arc::new(Mutex::new(Vec::new()));
    let reading = Arc::clone(&shown);
    thread::spawn(move || {
        let mut part = [0; 1024];
        while let Ok(count @ 1..) = output.read(&mut part) {
            reading.lock().unwrap().extend(part.iter().take(count));
        }
    });
    (terminal, input, shown)
}

/// `prepare` comes before what the command itself says of its environment.
pub fn command_for(command: &Command, prepare: impl FnOnce(&mut CommandBuilder)) -> CommandBuilder {
    let mut builder = CommandBuilder::new(command.get_program());
    builder.args(command.get_args());
    builder.cwd(env::temp_dir());
    prepare(&mut builder);
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => builder.env(name, value),
            None => builder.env_remove(name),
        }
    }
    builder
}
