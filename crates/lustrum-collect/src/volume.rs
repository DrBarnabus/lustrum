use std::path::Path;

use crate::UnreachableSource;

/// What to expect of the file system that a source is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    /// Files can change there without this machine being told.
    pub is_remote: bool,
}

impl Volume {
    /// What to expect of a source that is on both.
    pub fn and(self, other: Self) -> Self {
        Self {
            is_remote: self.is_remote || other.is_remote,
        }
    }

    #[cfg(windows)]
    pub fn of(source: &Path) -> Result<Self, UnreachableSource> {
        // A mapped network drive turns out to be a share.
        Ok(Self::at(&std::fs::canonicalize(source)?))
    }

    #[cfg(windows)]
    fn at(source: &Path) -> Self {
        use std::path::{Component, Prefix};

        let prefix = match source.components().next() {
            Some(Component::Prefix(prefix)) => Some(prefix.kind()),
            _ => None,
        };
        Self {
            is_remote: matches!(prefix, Some(Prefix::UNC(..) | Prefix::VerbatimUNC(..))),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn of(source: &Path) -> Result<Self, UnreachableSource> {
        let kind = rustix::fs::statfs(source).map_err(std::io::Error::from)?.f_type;
        Ok(Self {
            is_remote: is_remote_kind(kind as u32),
        })
    }

    #[cfg(target_os = "macos")]
    pub fn of(source: &Path) -> Result<Self, UnreachableSource> {
        let flags = rustix::fs::statfs(source).map_err(std::io::Error::from)?.f_flags;
        Ok(Self {
            is_remote: flags & libc::MNT_LOCAL as u32 == 0,
        })
    }
}

/// Whether the number that `statfs` gives a kind of file system belongs to a network, 9p or FUSE one.
#[cfg(target_os = "linux")]
fn is_remote_kind(number: u32) -> bool {
    const AFS: u32 = 0x5346_414f;
    const CEPH: u32 = 0x00c3_6400;
    const CIFS: u32 = 0xff53_4d42;
    const CODA: u32 = 0x7375_7245;
    /// Includes virtiofs.
    const FUSE: u32 = 0x6573_5546;
    const GPFS: u32 = 0x4750_4653;
    const KERNEL_AFS: u32 = 0x6b41_4653;
    const LUSTRE: u32 = 0x0bd0_0bd0;
    const NCP: u32 = 0x564c;
    const NFS: u32 = 0x6969;
    const PLAN_9: u32 = 0x0102_1997;
    const SMB: u32 = 0x517b;
    const SMB_2: u32 = 0xfe53_4d42;
    const VIRTUALBOX: u32 = 0x786f_4256;

    #[rustfmt::skip]
    let is_remote = matches!(
        number,
        AFS | CEPH | CIFS | CODA | FUSE | GPFS | KERNEL_AFS | LUSTRE | NCP | NFS | PLAN_9 | SMB | SMB_2 | VIRTUALBOX
    );
    is_remote
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_on_this_machine_is_not_remote() {
        let folder = tempfile::tempdir().unwrap();

        let volume = Volume::of(folder.path()).unwrap();

        assert!(!volume.is_remote);
        assert!(Volume::of(&folder.path().join("missing")).is_err());
    }

    #[test]
    #[cfg(windows)]
    fn a_share_is_remote() {
        for (path, is_remote) in [
            (r"\\?\C:\Users\sam\.claude", false),
            (r"\\?\Volume{5e55}\sam\.claude", false),
            (r"\\?\UNC\nas\home\sam\.claude", true),
            (r"\\nas\home\sam\.claude", true),
            (r"\\?\UNC\wsl.localhost\Ubuntu\home\sam\.claude", true),
            (r"\\?\UNC\wsl$\Ubuntu\home\sam\.claude", true),
        ] {
            assert_eq!(Volume::at(Path::new(path)).is_remote, is_remote, "{path}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn network_9p_and_fuse_file_systems_are_remote() {
        let (ext4, btrfs, xfs, tmpfs, overlay) = (0xef53, 0x9123_683e, 0x5846_5342, 0x0102_1994, 0x794c_7630);
        let (nfs, cifs, smb_2, plan_9, fuse) = (0x6969, 0xff53_4d42, 0xfe53_4d42, 0x0102_1997, 0x6573_5546);

        for number in [ext4, btrfs, xfs, tmpfs, overlay] {
            assert!(!is_remote_kind(number), "{number:#x}");
        }
        for number in [nfs, cifs, smb_2, plan_9, fuse] {
            assert!(is_remote_kind(number), "{number:#x}");
        }
    }
}
