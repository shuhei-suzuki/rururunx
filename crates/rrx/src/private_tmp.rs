use anyhow::Context;
use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

const PRIVATE_MODE: u32 = 0o700;

#[derive(Debug)]
pub(crate) enum PrepareError {
    Create(anyhow::Error),
    Protect(anyhow::Error),
}

pub(crate) fn prepare(prefix: &str) -> Result<tempfile::TempDir, PrepareError> {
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
    // Keep Unix socket paths short and restrict access from the moment of creation.
    tempfile::Builder::new()
        .prefix(prefix)
        .permissions(fs::Permissions::from_mode(PRIVATE_MODE))
        .tempdir_in("/tmp")
}

fn restore_permissions(path: &Path) -> io::Result<()> {
    // The sticky /tmp directory protects the new entry while we restore bits masked by umask.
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

    /// Discarding removes an empty directory that its owner cannot list.
    #[test]
    fn discard_removes_an_unlistable_empty_directory() {
        let root = tempfile::tempdir().unwrap();
        let directory = tempfile::Builder::new().tempdir_in(root.path()).unwrap();
        let path = directory.path().to_path_buf();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o300)).unwrap();
        discard(directory);
        assert_eq!(
            fs::symlink_metadata(&path).unwrap_err().kind(),
            io::ErrorKind::NotFound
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
