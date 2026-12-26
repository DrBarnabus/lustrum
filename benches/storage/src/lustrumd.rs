use std::{
    io::{self, BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
};

use crate::error::Error;

/// A running `lustrumd`, which is killed when this is dropped.
pub struct Lustrumd(Child);

impl Lustrumd {
    /// Returns once it is ready.
    pub fn start(program: &Path, home: &Path) -> Result<Self, Error> {
        let mut lustrumd = Self(
            Command::new(program)
                .env("LUSTRUM_HOME", home)
                .env_remove("LUSTRUM_LOG")
                // Without a configuration, it would otherwise collect the user's own sessions.
                .env("CLAUDE_CONFIG_DIR", home.join("nowhere"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()?,
        );
        let log = lustrumd.0.stderr.take();
        let mut log = BufReader::new(log.ok_or(Error::Unexpected("lustrumd has no standard error"))?);
        let mut line = String::new();
        while !line.contains("ready") {
            line.clear();
            if log.read_line(&mut line)? == 0 {
                return Err(Error::Unexpected("lustrumd stopped before it was ready"));
            }
        }
        // It would have to wait if nobody read the rest.
        thread::spawn(move || io::copy(&mut log, &mut io::sink()));
        Ok(lustrumd)
    }

    pub fn id(&self) -> u32 {
        self.0.id()
    }

    pub fn has_stopped(&mut self) -> Result<bool, Error> {
        Ok(self.0.try_wait()?.is_some())
    }
}

impl Drop for Lustrumd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
