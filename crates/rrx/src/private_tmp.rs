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
    restore_permissions(directory.path())
        .context("set private directory permissions")
        .map_err(PrepareError::Protect)?;
    verify(directory.path())
        .context("verify private directory ownership and permissions")
        .map_err(PrepareError::Protect)?;
    Ok(directory)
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
