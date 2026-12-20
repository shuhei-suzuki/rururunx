//! Discover only names in the real per-UID directory.
use super::super::{limits::*, server::Refusal};
use std::{
    fs::{self, Metadata},
    io::ErrorKind,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixDatagram,
    },
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Socket {
    pub name: String,
    pub path: String,
    pub directory: (u64, u64),
    pub entry: (u64, u64),
    pub entry_time: EntryTime,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EntryTime {
    Birth(SystemTime),
    Change(i64, i64),
}

/// A checked socket directory: its canonical path and `(dev, ino)`.
type CheckedDirectory = (PathBuf, (u64, u64));

#[derive(Clone)]
pub(super) struct Directory {
    root: PathBuf,
    name: String,
    uid: u32,
    #[cfg(test)]
    isolated: bool,
}

pub(crate) fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

impl Directory {
    pub(super) fn product() -> Self {
        let uid = rustix::process::getuid().as_raw();
        Self {
            root: "/tmp".into(),
            name: format!("tmux-{uid}"),
            uid,
            #[cfg(test)]
            isolated: false,
        }
    }

    #[cfg(test)]
    pub(super) fn fixture(path: &Path) -> Self {
        Self {
            root: path.parent().unwrap().into(),
            name: path.file_name().unwrap().to_str().unwrap().into(),
            uid: rustix::process::getuid().as_raw(),
            isolated: true,
        }
    }

    fn checked_directory(&self) -> Result<Option<CheckedDirectory>, Refusal> {
        let root = self
            .root
            .canonicalize()
            .map_err(|_| Refusal::SocketUnavailable)?;
        let metadata = root
            .symlink_metadata()
            .map_err(|_| Refusal::SocketUnavailable)?;
        #[cfg(test)]
        let test_root = self.isolated;
        #[cfg(not(test))]
        let test_root = false;
        if !metadata.is_dir()
            || (!test_root && (metadata.uid() != 0 || metadata.mode() & 0o1000 == 0))
        {
            return Err(Refusal::SocketUnavailable);
        }
        let path = root.join(&self.name);
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Refusal::SocketUnavailable),
        };
        if !metadata.is_dir()
            || metadata.uid() != self.uid
            || metadata.mode() & 0o7777 != 0o700
            || !acl_clear(&path)
        {
            return Err(Refusal::SocketUnavailable);
        }
        Ok(Some((path, inode(&metadata))))
    }

    fn check(&self) -> Result<(PathBuf, (u64, u64)), Refusal> {
        self.checked_directory()?.ok_or(Refusal::SocketUnavailable)
    }

    fn entry(&self, dir: &(PathBuf, (u64, u64)), name: &str) -> Result<Socket, Refusal> {
        if !valid_name(name) {
            return Err(Refusal::SocketUnavailable);
        }
        let path = dir.0.join(name);
        let metadata = path
            .symlink_metadata()
            .map_err(|_| Refusal::SocketUnavailable)?;
        let path = path
            .to_str()
            .filter(|path| {
                path.len() < COCKPIT_SOCKET_PATH_BYTES
                    && path
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
            })
            .ok_or(Refusal::SocketUnavailable)?;
        if !metadata.file_type().is_socket() || metadata.uid() != self.uid || metadata.nlink() != 1
        {
            return Err(Refusal::SocketUnavailable);
        }
        Ok(Socket {
            name: name.into(),
            path: path.into(),
            directory: dir.1,
            entry: inode(&metadata),
            entry_time: metadata.created().map_or_else(
                |_| EntryTime::Change(metadata.ctime(), metadata.ctime_nsec()),
                EntryTime::Birth,
            ),
        })
    }

    pub(super) fn socket(&self, name: &str) -> Result<Socket, Refusal> {
        self.entry(&self.check()?, name)
    }

    /// Whether a server may still answer at a stored socket path. Only
    /// positive evidence says no: the entry is absent from the adapter's
    /// fixed directory, or it is a checked socket entry that the existing
    /// connect check proves no server answers. Every other entry may still
    /// answer. The stored path is only an equality operand.
    pub(super) fn binding_socket_present(&self, observed_path: &str) -> Result<bool, Refusal> {
        let Some(dir) = self.checked_directory()? else {
            return Ok(false);
        };
        for entry in fs::read_dir(&dir.0).map_err(|_| Refusal::SocketUnavailable)? {
            let entry = entry.map_err(|_| Refusal::SocketUnavailable)?;
            if entry.path() == Path::new(observed_path) {
                let dead = entry
                    .file_name()
                    .to_str()
                    .and_then(|name| self.entry(&dir, name).ok())
                    .is_some_and(|socket| socket.unconnectable());
                return Ok(!dead);
            }
        }
        Ok(false)
    }

    pub(super) fn list(&self) -> Vec<Socket> {
        let Ok(dir) = self.check() else {
            return Vec::new();
        };
        let Ok(entries) = fs::read_dir(&dir.0) else {
            return Vec::new();
        };
        let mut sockets: Vec<_> = entries
            .flatten()
            .filter_map(|entry| self.entry(&dir, entry.file_name().to_str()?).ok())
            .collect();
        sockets.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        sockets
    }
}

fn inode(meta: &Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

impl Socket {
    pub(super) fn unconnectable(&self) -> bool {
        // A datagram lookup cannot open a stream connection to tmux or
        // submit a command. A stale pathname has no bound endpoint.
        UnixDatagram::unbound()
            .and_then(|probe| probe.connect(&self.path))
            .is_err_and(|error| error.kind() == ErrorKind::ConnectionRefused)
    }
}

#[cfg(target_os = "linux")]
fn acl_clear(path: &Path) -> bool {
    use rustix::{fs::lgetxattr, io::Errno};
    ["system.posix_acl_access", "system.posix_acl_default"]
        .into_iter()
        .all(|name| {
            matches!(
                lgetxattr(path, name, &mut [0_u8; 0][..]),
                Err(Errno::NODATA)
            )
        })
}

#[cfg(target_os = "macos")]
fn acl_clear(path: &Path) -> bool {
    use super::spawn::Owned;
    use crate::cockpit::limits::TMUX_COMMAND_TIMEOUT;
    use std::{
        process::{Command, Stdio},
        sync::atomic::AtomicBool,
        time::Instant,
    };
    // macOS ls -e prints ACL entries even when the mode marker is '@'
    // (extended attributes). Refuse every ACL and every unreadable result.
    // The listing has a bounded output and the tmux command deadline; its
    // stderr shares the pipe, so any diagnostic adds a line and refuses.
    let mut command = Command::new("/bin/ls");
    command
        .args(["-lden"])
        .arg(path)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    let deadline = Instant::now() + TMUX_COMMAND_TIMEOUT;
    Owned::merged(command)
        .ok()
        .and_then(|child| child.collect(4096, deadline, &AtomicBool::new(false)).ok())
        .is_some_and(|output| output.success && acl_listing_clear(&output.stdout))
}

#[cfg(any(target_os = "macos", test))]
fn acl_listing_clear(output: &[u8]) -> bool {
    output.strip_suffix(b"\n").is_some_and(|line| {
        !line.contains(&b'\n')
            && matches!(
                line.split(|b| *b == b' ').next(),
                Some(b"drwx------" | b"drwx------@")
            )
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn acl_clear(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    };

    // T-SOCK mutations: follow symlinks, accept shared mode or links, skip ACL.
    #[test]
    fn t_sock_filters_entries_and_directories() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let dir = Directory::fixture(&path);
        let listener = UnixListener::bind(path.join("valid")).unwrap();
        assert_eq!(dir.list().len(), 1);
        let mut other_uid = dir.clone();
        other_uid.uid ^= 1;
        assert!(other_uid.list().is_empty());
        assert!(!dir.list()[0].unconnectable());
        drop(listener);
        assert!(dir.list()[0].unconnectable());
        symlink(path.join("valid"), path.join("symbolic")).unwrap();
        assert_eq!(dir.list().len(), 1);
        let invalid = UnixListener::bind(path.join("white space")).unwrap();
        assert_eq!(dir.list().len(), 1);
        fs::hard_link(path.join("valid"), path.join("hard")).unwrap();
        assert!(dir.list().is_empty());
        fs::remove_file(path.join("hard")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(dir.list().is_empty());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let link = path.join("alias");
        symlink(&path, &link).unwrap();
        assert!(Directory::fixture(&link).list().is_empty());
        drop(invalid);
        assert!(acl_listing_clear(
            b"drwx------@ 2 501 20 64 Jan 1 00:00 path\n"
        ));
        assert!(!acl_listing_clear(b"drwx------@ 2 501 20 64 Jan 1 00:00 path\n 0: user:other allow search,add_file,delete_child\n"));
    }

    // R5-H1 mutation: authorise a 0700 directory by mode alone.
    #[cfg(target_os = "macos")]
    #[test]
    fn t_sock_refuses_native_acl_with_or_without_an_extended_attribute() {
        use std::{os::unix::fs::DirBuilderExt, process::Command};

        let outer = tempfile::tempdir().unwrap();
        fs::set_permissions(outer.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = outer.path().canonicalize().unwrap().join("d");
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        let dir = Directory::fixture(&path);
        let _listener = UnixListener::bind(path.join("s")).unwrap();
        assert!(dir.socket("s").is_ok());

        let mut chmod = Command::new("/bin/chmod");
        chmod
            .args(["+a", "everyone allow search,add_file,delete_child"])
            .arg(&path)
            .env_clear();
        assert!(rrx_spawn_hygiene::status_std(chmod).unwrap().success());
        assert_eq!(path.symlink_metadata().unwrap().mode() & 0o7777, 0o700);
        assert_eq!(dir.socket("s"), Err(Refusal::SocketUnavailable));

        rustix::fs::lsetxattr(
            &path,
            "com.rrx.test-fixture",
            b"x",
            rustix::fs::XattrFlags::empty(),
        )
        .unwrap();
        assert_eq!(dir.socket("s"), Err(Refusal::SocketUnavailable));
    }
}
