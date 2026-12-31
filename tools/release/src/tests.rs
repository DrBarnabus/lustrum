use std::{fs, path::Path};

use object::{
    Architecture, BinaryFormat, Endianness, macho,
    write::{MachOBuildVersion, Object},
};
use tempfile::TempDir;

use super::{
    archive::{self, ArchiveError, NAME, PROGRAMS},
    programs::{self, ProgramError, Release},
};

fn compiled_for(macos: u32) -> Vec<u8> {
    let mut object = Object::new(BinaryFormat::MachO, Architecture::Aarch64, Endianness::Little);
    let mut version = MachOBuildVersion::default();
    version.platform = macho::PLATFORM_MACOS;
    version.minos = macho::Version(macos << 16);
    version.sdk = macho::Version(26 << 16);
    object.set_macho_build_version(version);
    object.write().unwrap()
}

fn build_with(files: &[(&str, &[u8])]) -> TempDir {
    let build = tempfile::tempdir().unwrap();
    for (name, content) in files {
        let file = build.path().join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }
    build
}

#[test]
fn a_file_compiled_for_a_newer_macos_is_found() {
    let duckdb = "libduckdb-sys-1f/out/duckdb/a.o";
    let sqlite = "libsqlite3-sys-2e/out/sqlite3.o";
    let good = compiled_for(15);
    let build = build_with(&[
        (duckdb, &good),
        (sqlite, &compiled_for(11)),
        ("other-3d/out/bitcode.o", b"no program"),
    ]);
    assert_eq!(programs::check_objects(build.path()).unwrap(), 2);

    let build = build_with(&[(sqlite, &good), (duckdb, &compiled_for(26))]);
    let error = programs::check_objects(build.path()).unwrap_err();
    assert!(
        matches!(&error, ProgramError::Macos { file, found } if file.ends_with(duckdb) && *found == Release(26, 0)),
        "{error}"
    );
}

#[test]
fn a_build_folder_without_duckdb_does_not_pass() {
    let build = build_with(&[("libsqlite3-sys-2e/out/sqlite3.o", &compiled_for(15))]);

    let error = programs::check_objects(build.path()).unwrap_err();

    assert!(matches!(error, ProgramError::NoObjects { .. }), "{error}");
}

#[test]
fn only_programs_for_the_systems_of_a_release_pass() {
    let object = Object::new(BinaryFormat::Elf, Architecture::I386, Endianness::Little);
    let folder = build_with(&[("lustrum", &object.write().unwrap()), ("lustrumd", b"no program")]);

    let error = programs::needs_of(&folder.path().join("lustrum")).unwrap_err();
    assert!(matches!(error, ProgramError::OtherSystem { .. }), "{error}");
    let error = programs::needs_of(&folder.path().join("lustrumd")).unwrap_err();
    assert!(matches!(error, ProgramError::Format { .. }), "{error}");
}

/// These tests are built for the system that they run on, which is newer than those that releases are for.
#[cfg(target_os = "linux")]
#[test]
fn the_newest_glibc_that_a_program_needs_is_found() {
    let program = std::env::current_exe().unwrap();
    let found = programs::newest_glibc(&fs::read(&program).unwrap(), &program).unwrap();

    assert!(Release(2, 0) < found && found < Release(3, 0), "{found}");
}

/// These also run in the container that releases are built in, whose glibc is old enough.
#[cfg(target_os = "linux")]
#[test]
fn a_program_that_needs_a_newer_glibc_does_not_pass() {
    let program = std::env::current_exe().unwrap();
    let needed = programs::newest_glibc(&fs::read(&program).unwrap(), &program).unwrap();

    let result = programs::needs_of(&program);

    if needed > programs::NEWEST_GLIBC {
        let error = result.unwrap_err();
        assert!(
            matches!(error, ProgramError::Glibc { found, .. } if found == needed),
            "{error}"
        );
    } else {
        assert_eq!(result.unwrap(), format!("glibc {needed}"));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_program_that_was_changed_after_it_was_signed_does_not_pass() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("lustrum");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    programs::check_signature(&program).unwrap();

    let mut content = fs::read(&program).unwrap();
    let middle = content.len() / 2;
    content[middle] ^= 1;
    fs::remove_file(&program).unwrap();
    fs::write(&program, content).unwrap();

    programs::check_signature(&program).unwrap_err();
}

#[test]
fn versions_of_glibc_are_compared_as_numbers() {
    assert_eq!(programs::glibc_of("GLIBC_2.2.5"), Some(Release(2, 2)));
    assert!(programs::glibc_of("GLIBC_2.28") > programs::glibc_of("GLIBC_2.3.4"));
    for other in ["GLIBC_PRIVATE", "GLIBCXX_3.4.22", "GCC_4.2.0"] {
        assert_eq!(programs::glibc_of(other), None);
    }
}

struct Built {
    folder: TempDir,
}

impl Built {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        for program in PROGRAMS {
            let file = folder
                .path()
                .join(program)
                .with_extension(std::env::consts::EXE_EXTENSION);
            fs::write(file, format!("the program {program}")).unwrap();
        }
        fs::write(folder.path().join("notices"), "Made up.\n").unwrap();
        Self { folder }
    }

    fn pack(&self) -> Result<std::path::PathBuf, ArchiveError> {
        let folder = self.folder.path();
        archive::pack(folder, &folder.join("notices"), &folder.join("to"))
    }
}

/// Unpacks it in the way of the install scripts.
fn unpack(archive: &Path, to: &Path) {
    let tar = if cfg!(windows) {
        r"C:\Windows\System32\tar.exe"
    } else {
        "tar"
    };
    let status = std::process::Command::new(tar)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(to)
        .status();
    assert!(status.unwrap().success());
}

#[test]
fn an_archive_has_everything_that_is_installed_in_one_folder() {
    let built = Built::new();
    let archive = built.pack().unwrap();
    assert!(archive.file_name().unwrap().to_str().unwrap().starts_with(NAME));
    let unpacked = tempfile::tempdir().unwrap();

    unpack(&archive, unpacked.path());

    let content = unpacked.path().join(NAME);
    assert_eq!(fs::read_dir(unpacked.path()).unwrap().count(), 1);
    for program in PROGRAMS {
        let file = content.join(program).with_extension(std::env::consts::EXE_EXTENSION);
        assert_eq!(fs::read_to_string(&file).unwrap(), format!("the program {program}"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o755);
        }
    }
    for name in ["THIRD-PARTY-NOTICES", "LICENSE-APACHE", "LICENSE-MIT"] {
        assert!(fs::metadata(content.join(name)).unwrap().len() > 0);
    }
    if cfg!(target_os = "macos") {
        assert!(content.join("icons/lustrum.icns").exists());
    }
    if cfg!(target_os = "linux") {
        for size in [16, 24, 32, 48, 64] {
            assert!(content.join(format!("icons/tile-{size}.svg")).exists());
        }
    }
}

#[test]
fn nothing_is_packed_without_its_notices() {
    let built = Built::new();
    let notices = built.folder.path().join("notices");

    fs::write(&notices, "").unwrap();
    assert!(matches!(built.pack(), Err(ArchiveError::Empty(file)) if file == notices));
    fs::remove_file(&notices).unwrap();
    assert!(matches!(built.pack(), Err(ArchiveError::File { file, .. }) if file == notices));
}
