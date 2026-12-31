use std::{
    env::consts::EXE_SUFFIX,
    fs,
    io::{self, BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
};

use sha2::{Digest, Sha256};

use super::{checkout, machine::names_in, output_of, script::forget_cargo};

const ADDRESS_IN_SCRIPTS: &str = "https://github.com/DrBarnabus/lustrum/releases";

const SCRIPTS: [&str; 4] = ["install.sh", "install.ps1", "uninstall.sh", "uninstall.ps1"];

const SUMS: &str = "SHA256SUMS";

const CONTENT: &str = if cfg!(windows) {
    "lustrum-x86_64-pc-windows-msvc"
} else if cfg!(target_os = "macos") {
    "lustrum-aarch64-apple-darwin"
} else {
    "lustrum-x86_64-unknown-linux-gnu"
};

fn archive() -> String {
    format!("{CONTENT}.{}", if cfg!(windows) { "zip" } else { "tar.gz" })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fault {
    MissingArchive,
    CutOffArchive,
    MissingSums,
    SumsWithoutArchive,
    WrongChecksum,
}

impl Fault {
    pub const ALL: [Self; 5] = [
        Self::MissingArchive,
        Self::CutOffArchive,
        Self::MissingSums,
        Self::SumsWithoutArchive,
        Self::WrongChecksum,
    ];

    /// One of these is what a script says about it.
    pub fn complaints(self) -> Vec<String> {
        match self {
            Self::MissingArchive => vec![format!("{}, so there is no such release", archive())],
            // Windows PowerShell takes the part that came for the whole.
            Self::CutOffArchive => vec![
                format!("{} can't be downloaded", archive()),
                "the checksum of".to_owned(),
            ],
            Self::MissingSums => vec![format!("{SUMS}, so there is no such release")],
            Self::SumsWithoutArchive => vec![format!("doesn't name {}", archive())],
            Self::WrongChecksum => vec!["the checksum of".to_owned()],
        }
    }

    fn name(fault: Option<Self>) -> &'static str {
        match fault {
            None => "whole",
            Some(Self::MissingArchive) => "missing-archive",
            Some(Self::CutOffArchive) => "cut-off-archive",
            Some(Self::MissingSums) => "missing-sums",
            Some(Self::SumsWithoutArchive) => "sums-without-archive",
            Some(Self::WrongChecksum) => "wrong-checksum",
        }
    }

    fn of_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|fault| Self::name(Some(*fault)) == name)
    }
}

/// Two releases, on a server that answers as GitHub does.
pub struct Releases {
    folder: PathBuf,
    address: SocketAddr,
    pub older: String,
    pub newer: String,
}

impl Releases {
    /// The newer one is then what the build folder of the checkout has.
    pub fn build(folder: PathBuf, older: &str, newer: &str) -> Self {
        for version in [older, newer] {
            pack(&folder.join(format!("v{version}")), &build(version));
        }
        Self::serve(folder, older.to_owned(), newer.to_owned())
    }

    /// The folder has the files of this version, and of an older one that is only there to be upgraded.
    pub fn given(folder: PathBuf, newer: &str) -> Self {
        let mut tags = names_in(&folder);
        tags.retain(|tag| *tag != format!("v{}", number(newer)));
        let [older] = tags.as_slice() else {
            panic!("there should be one older release: {tags:?}");
        };
        let older = older.strip_prefix('v').unwrap().to_owned();
        for script in SCRIPTS {
            let file = folder.join(format!("v{}", number(newer))).join(script);
            assert!(file.is_file(), "the release has no {script}");
        }
        Self::serve(folder, older, newer.to_owned())
    }

    fn serve(folder: PathBuf, older: String, newer: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let releases = Self {
            folder,
            address: listener.local_addr().unwrap(),
            older,
            newer,
        };
        let server = Arc::new(Server {
            folder: releases.folder.clone(),
            address: releases.address,
        });
        thread::spawn(move || {
            for connection in listener.incoming() {
                let server = Arc::clone(&server);
                thread::spawn(move || server.answer(&connection.unwrap()));
            }
        });
        releases
    }

    pub fn files_of(&self, version: &str) -> PathBuf {
        self.folder.join(format!("v{}", number(version)))
    }

    /// What stands in for GitHub's address, where this version is the latest.
    pub fn with_latest(&self, version: &str) -> String {
        self.address(version, None)
    }

    pub fn with_fault(&self, version: &str, fault: Fault) -> String {
        self.address(version, Some(fault))
    }

    fn address(&self, latest: &str, fault: Option<Fault>) -> String {
        format!("http://{}/{}/{}", self.address, number(latest), Fault::name(fault))
    }
}

/// What a tag has of a version. The rest names the commit of a build between two releases.
pub fn number(version: &str) -> &str {
    version.split('+').next().unwrap()
}

/// With the same command as the scripts, so that nothing is compiled twice.
fn build(version: &str) -> Vec<PathBuf> {
    let mut cargo = Command::new("cargo");
    forget_cargo(&mut cargo);
    cargo.current_dir(checkout::folder()).env("LUSTRUM_VERSION", version);
    cargo.args(["build", "--release", "--locked"]);
    cargo.args([
        "--package",
        "lustrum-daemon",
        "--package",
        "lustrum-cli",
        "--package",
        "lustrum-app",
    ]);
    assert!(cargo.status().unwrap().success(), "{cargo:?}");
    let built = checkout::folder().join("target").join("release");
    ["lustrumd", "lustrum", "lustrum-app"]
        .map(|name| built.join(format!("{name}{EXE_SUFFIX}")))
        .into()
}

fn pack(release: &Path, programs: &[PathBuf]) {
    let content = release.join(CONTENT);
    let icons = content.join("icons");
    fs::create_dir_all(&icons).unwrap();
    for file in programs {
        fs::copy(file, content.join(file.file_name().unwrap())).unwrap();
    }
    for name in ["LICENSE-APACHE", "LICENSE-MIT"] {
        fs::copy(checkout::folder().join(name), content.join(name)).unwrap();
    }
    fs::write(content.join("THIRD-PARTY-NOTICES"), "Made up.\n").unwrap();
    for icon in fs::read_dir(checkout::folder().join("crates/lustrum-app/icons/logo")).unwrap() {
        let icon = icon.unwrap();
        fs::copy(icon.path(), icons.join(icon.file_name())).unwrap();
    }

    let mut tar = if cfg!(windows) {
        let mut tar = Command::new(r"C:\Windows\System32\tar.exe");
        tar.arg("-acf");
        tar
    } else {
        let mut tar = Command::new("tar");
        tar.arg("-czf");
        tar
    };
    output_of(tar.current_dir(release).arg(archive()).arg(CONTENT));
    fs::remove_dir_all(content).unwrap();

    let digest = Sha256::digest(fs::read(release.join(archive())).unwrap());
    let sum: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    // The other archives of a real release come before and after it.
    let other = "0".repeat(64);
    let sums = format!(
        "{other}  a-{}\n{sum}  {}\n{other}  {}.sig\n",
        archive(),
        archive(),
        archive()
    );
    fs::write(release.join(SUMS), sums).unwrap();
}

struct Server {
    folder: PathBuf,
    address: SocketAddr,
}

impl Server {
    /// The latest release leads to a certain one, and that to where the files really are.
    fn answer(&self, connection: &TcpStream) {
        let mut lines = BufReader::new(connection).lines().map_while(Result::ok);
        let Some(request) = lines.next() else { return };
        lines.take_while(|line| !line.is_empty()).for_each(drop);
        println!("  > {request}");
        let path = request.split(' ').nth(1).unwrap();
        let parts: Vec<_> = path.split('/').skip(1).collect();
        // A client that has what it wants, or gives up, can close the connection at any time.
        let _ = match *parts.as_slice() {
            [latest, fault, "latest", "download", file] => {
                redirect(connection, &format!("/{latest}/{fault}/download/v{latest}/{file}"))
            }
            [latest, fault, "download", release, file] if self.has(fault, release, file) => {
                redirect(connection, &format!("/{latest}/{fault}/assets/{release}/{file}"))
            }
            [latest, fault, "assets", release, file] if self.has(fault, release, file) => {
                self.send(connection, latest, Fault::of_name(fault), release, file)
            }
            _ => respond(connection, "404 Not Found", "", b"Not Found"),
        };
    }

    fn has(&self, fault: &str, release: &str, file: &str) -> bool {
        let is_missing = match Fault::of_name(fault) {
            Some(Fault::MissingArchive) => file == archive(),
            Some(Fault::MissingSums) => file == SUMS,
            _ => false,
        };
        !is_missing && (SCRIPTS.contains(&file) || self.folder.join(release).join(file).is_file())
    }

    fn send(
        &self,
        connection: &TcpStream,
        latest: &str,
        fault: Option<Fault>,
        release: &str,
        file: &str,
    ) -> io::Result<()> {
        let mut path = self.folder.join(release).join(file);
        let mut content = if SCRIPTS.contains(&file) {
            // A made-up release has none of its own.
            if !path.exists() {
                path = checkout::folder().join("scripts").join(file);
            }
            let script = fs::read_to_string(path).unwrap();
            assert!(script.is_ascii(), "Windows PowerShell would misread {file}");
            assert!(script.contains(ADDRESS_IN_SCRIPTS), "{file} has another address");
            let own = format!("http://{}/{latest}/{}", self.address, Fault::name(fault));
            script.replace(ADDRESS_IN_SCRIPTS, &own).into_bytes()
        } else {
            fs::read(path).unwrap()
        };
        if fault == Some(Fault::SumsWithoutArchive) && file == SUMS {
            let sums = String::from_utf8(content).unwrap();
            let others = sums
                .lines()
                .filter(|line| line.split_once("  ").unwrap().1 != archive());
            content = others.flat_map(|line| format!("{line}\n").into_bytes()).collect();
        }
        if fault == Some(Fault::WrongChecksum) && file == SUMS {
            let sums = String::from_utf8(content).unwrap();
            let names = sums.lines().map(|line| line.split_once(' ').unwrap().1);
            let wrong = "f".repeat(64);
            content = names
                .flat_map(|name| format!("{wrong} {name}\n").into_bytes())
                .collect();
        }
        let length = content.len();
        if fault == Some(Fault::CutOffArchive) && file == archive() {
            content.truncate(length / 2);
        }
        let headers = format!("Content-Type: application/octet-stream\r\nContent-Length: {length}\r\n");
        write_answer(connection, "200 OK", &headers, &content)
    }
}

fn redirect(connection: &TcpStream, path: &str) -> io::Result<()> {
    respond(connection, "302 Found", &format!("Location: {path}\r\n"), b"")
}

fn respond(connection: &TcpStream, status: &str, headers: &str, content: &[u8]) -> io::Result<()> {
    let headers = format!("{headers}Content-Length: {}\r\n", content.len());
    write_answer(connection, status, &headers, content)
}

fn write_answer(mut connection: &TcpStream, status: &str, headers: &str, content: &[u8]) -> io::Result<()> {
    write!(connection, "HTTP/1.1 {status}\r\n{headers}Connection: close\r\n\r\n")?;
    connection.write_all(content)
}
