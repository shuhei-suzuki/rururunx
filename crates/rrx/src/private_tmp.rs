use anyhow::Context;
use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

#[cfg(test)]
pub(crate) use observation::prepare;
#[cfg(not(test))]
pub(crate) use prepare_directory as prepare;

const PRIVATE_MODE: u32 = 0o700;
const STICKY_BIT: u32 = 0o1000;
const PARENT_REFUSAL: &str = "expected the shared temporary directory to be root-owned and sticky";
const ANCESTOR_REFUSAL: &str = "expected the directories above the shared temporary directory to be root-owned and not writable by others";

#[derive(Debug)]
pub(crate) enum PrepareError {
    Create(anyhow::Error),
    Protect(anyhow::Error),
}

pub(crate) fn prepare_directory(prefix: &str) -> Result<tempfile::TempDir, PrepareError> {
    prepare_with(prefix, protect)
}

fn prepare_with(
    prefix: &str,
    protect: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> Result<tempfile::TempDir, PrepareError> {
    let directory = create(prefix)
        .context("create private directory in /tmp")
        .map_err(PrepareError::Create)?;
    if let Err(error) = protect(directory.path()) {
        discard(directory);
        return Err(PrepareError::Protect(error));
    }
    Ok(directory)
}

fn protect(path: &Path) -> anyhow::Result<()> {
    restore_permissions(path).context("set private directory permissions")?;
    verify(path).context("verify private directory ownership and permissions")
}

/// Removes a fresh, still-empty directory without listing it, so a directory
/// whose owner read bit was masked away does not stay behind in /tmp.
fn discard(directory: tempfile::TempDir) {
    if fs::remove_dir(directory.path()).is_ok() {
        // The name is gone; do not let `Drop` touch it again.
        let _ = directory.keep();
    }
    // Otherwise `Drop` keeps its best-effort recursive cleanup.
}

fn create(prefix: &str) -> io::Result<tempfile::TempDir> {
    create_in(Path::new("/tmp"), prefix)
}

fn create_in(parent: &Path, prefix: &str) -> io::Result<tempfile::TempDir> {
    // The later path-based repair and checks are safe only in such a parent.
    verify_shared_parent(parent)?;
    // Keep Unix socket paths short and restrict access from the moment of creation.
    tempfile::Builder::new()
        .prefix(prefix)
        .permissions(fs::Permissions::from_mode(PRIVATE_MODE))
        .tempdir_in(parent)
}

/// Requires the parent to resolve to a root-owned sticky directory, in which only
/// we or root can rename, remove or replace the entry we create. Every directory
/// above the given path and above its resolved target must be root-owned and not
/// writable by others unless sticky, so no other user can redirect the path that
/// later lookups resolve again.
fn verify_shared_parent(parent: &Path) -> io::Result<()> {
    let target = fs::canonicalize(parent)?;
    let metadata = fs::metadata(&target)?;
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & STICKY_BIT == 0 {
        return Err(refused(PARENT_REFUSAL));
    }
    for ancestor in parent.ancestors().skip(1).chain(target.ancestors().skip(1)) {
        if !ancestor.as_os_str().is_empty() {
            verify_ancestor(ancestor)?;
        }
    }
    Ok(())
}

fn verify_ancestor(path: &Path) -> io::Result<()> {
    let metadata = fs::metadata(path)?;
    let writable_by_others = metadata.mode() & 0o022 != 0 && metadata.mode() & STICKY_BIT == 0;
    if metadata.uid() != 0 || writable_by_others {
        return Err(refused(ANCESTOR_REFUSAL));
    }
    Ok(())
}

fn refused(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

fn restore_permissions(path: &Path) -> io::Result<()> {
    // The root-owned sticky parent protects the new entry while we restore bits masked by umask.
    fs::set_permissions(path, fs::Permissions::from_mode(PRIVATE_MODE))
}

fn verify(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o7777 != PRIVATE_MODE
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a directory owned by the effective user with mode 0700",
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod observation {
    use super::{PrepareError, prepare_directory};
    use std::{cell::RefCell, path::PathBuf};

    thread_local! {
        static PREPARED_PATHS: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(None) };
    }

    pub(crate) fn prepare(prefix: &str) -> Result<tempfile::TempDir, PrepareError> {
        let directory = prepare_directory(prefix)?;
        PREPARED_PATHS.with_borrow_mut(|paths| {
            if let Some(paths) = paths {
                paths.push(directory.path().to_path_buf());
            }
        });
        Ok(directory)
    }

    struct Observation;

    impl Drop for Observation {
        fn drop(&mut self) {
            PREPARED_PATHS.with_borrow_mut(|paths| *paths = None);
        }
    }

    pub(crate) fn observe<T>(operation: impl FnOnce() -> T) -> (T, Vec<PathBuf>) {
        PREPARED_PATHS.with_borrow_mut(|paths| {
            assert!(paths.is_none(), "an observation is already active");
            *paths = Some(Vec::new());
        });
        let _observation = Observation;
        let result = operation();
        let paths = PREPARED_PATHS.with_borrow_mut(|paths| {
            std::mem::take(paths.as_mut().expect("observation is active"))
        });
        (result, paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creation grants no group or other access, before any permission repair.
    #[test]
    fn create_grants_no_group_or_other_access() {
        let directory = create("rrx-test-").unwrap();
        let mode = fs::symlink_metadata(directory.path()).unwrap().mode();
        assert_eq!(mode & 0o077, 0, "mode {:o}", mode & 0o7777);
    }

    /// Protection repairs masked owner bits to exactly 0700 and then rejects a non-directory.
    #[test]
    fn protect_repairs_masked_mode_and_rejects_a_link() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("directory");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o500)).unwrap();
        protect(&directory).unwrap();
        let mode = fs::symlink_metadata(&directory).unwrap().mode();
        assert_eq!(mode & 0o7777, PRIVATE_MODE);

        let link = root.path().join("link");
        std::os::unix::fs::symlink(&directory, &link).unwrap();
        assert!(protect(&link).is_err());
    }

    /// Failed protection removes the empty directory even without owner read access.
    #[test]
    fn prepare_discards_unlistable_directory_after_protection_failure() {
        let mut created = None;
        let result = prepare_with("rrx-test-", |path| {
            fs::set_permissions(path, fs::Permissions::from_mode(0o300)).unwrap();
            created = Some(path.to_path_buf());
            // Recursive cleanup would also remove the directory if its owner could
            // list it (root, for example), so the test needs an owner that cannot.
            assert_eq!(
                fs::read_dir(path).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied,
                "the owner must be unable to list a mode 0300 directory"
            );
            Err(anyhow::anyhow!("injected protection failure"))
        });
        let path = created.expect("protection was called with the created directory");
        let metadata = fs::symlink_metadata(&path);
        if metadata.is_ok() {
            // Clean up the test directory even when the failure path leaves it behind.
            fs::remove_dir(&path).unwrap();
        }
        assert!(matches!(result, Err(PrepareError::Protect(_))));
        let error = metadata.expect_err("failed protection left the private directory behind");
        assert_eq!(
            error.kind(),
            io::ErrorKind::NotFound,
            "failed protection must remove the private directory"
        );
    }

    /// The real /tmp is accepted; the root-owned but not sticky `/` is refused.
    #[test]
    fn shared_parent_accepts_tmp_and_refuses_a_root_owned_non_sticky_directory() {
        verify_shared_parent(Path::new("/tmp")).unwrap();
        let root = fs::metadata("/").unwrap();
        assert!(
            root.uid() == 0 && root.mode() & STICKY_BIT == 0,
            "SETUP: `/` must be root-owned and not sticky"
        );
        assert_eq!(
            verify_shared_parent(Path::new("/")).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    /// Creation refuses a parent that is not root-owned and sticky by its own check,
    /// before trying to create anything.
    #[test]
    fn create_in_refuses_a_parent_that_is_not_root_owned_and_sticky() {
        let parent = tempfile::tempdir().unwrap();
        let owned_by_root = fs::metadata(parent.path()).unwrap().uid() == 0;

        // The parent is not writable, so trying to create first would fail with
        // a different error than the parent check. Root ignores the write bit, so
        // as root only the refusal itself is observable.
        fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o500)).unwrap();
        let not_sticky = create_in(parent.path(), "rrx-test-").unwrap_err();
        // Sticky but owned by this user: refused unless the tests run as root.
        fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o1500)).unwrap();
        let not_root_owned = (!owned_by_root).then(|| create_in(parent.path(), "rrx-test-"));
        fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o700)).unwrap();

        assert_eq!(not_sticky.to_string(), PARENT_REFUSAL);
        if let Some(result) = not_root_owned {
            assert_eq!(result.unwrap_err().to_string(), PARENT_REFUSAL);
        }
        assert_eq!(
            fs::read_dir(parent.path()).unwrap().count(),
            0,
            "a refused parent must stay empty"
        );
    }

    /// A path that reaches /tmp through a link in a directory another user owns is refused.
    #[test]
    fn shared_parent_refuses_a_link_in_a_directory_not_owned_by_root() {
        let directory = tempfile::tempdir().unwrap();
        if fs::metadata(directory.path()).unwrap().uid() == 0 {
            // As root the test directory is root-owned, so there is nothing to refuse.
            return;
        }
        let link = directory.path().join("tmp");
        std::os::unix::fs::symlink("/tmp", &link).unwrap();
        assert_eq!(
            verify_shared_parent(&link).unwrap_err().to_string(),
            ANCESTOR_REFUSAL
        );
    }

    /// Verification requires a real directory with exactly mode 0700.
    #[test]
    fn verify_requires_a_directory_with_exact_private_mode() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("directory");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        verify(&directory).unwrap();

        let link = root.path().join("link");
        std::os::unix::fs::symlink(&directory, &link).unwrap();
        assert_eq!(
            verify(&link).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );

        fs::set_permissions(&directory, fs::Permissions::from_mode(0o1700)).unwrap();
        assert_eq!(
            verify(&directory).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}
