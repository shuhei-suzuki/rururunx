use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Generation {
    pub pid: u32,
    pub start_time: (u64, u64),
    pub executable_path: PathBuf,
    pub version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiscoveryError {
    NotRunning,
    UnsupportedVersion,
    AmbiguousInstances,
    Unobservable,
}

pub(crate) fn select(
    candidates: impl IntoIterator<Item = Generation>,
    proven_versions: &[&str],
) -> Result<Generation, DiscoveryError> {
    let mut seen = false;
    let mut qualified = None;
    for candidate in candidates {
        seen = true;
        if proven_versions.contains(&candidate.version.as_str())
            && qualified.replace(candidate).is_some()
        {
            return Err(DiscoveryError::AmbiguousInstances);
        }
    }
    qualified.ok_or(if seen {
        DiscoveryError::UnsupportedVersion
    } else {
        DiscoveryError::NotRunning
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn discover() -> Result<Generation, DiscoveryError> {
    select(candidates()?, super::super::limits::GHOSTTY_PROVEN_VERSIONS)
}

#[cfg(target_os = "macos")]
pub(crate) fn candidates() -> Result<Vec<Generation>, DiscoveryError> {
    use rrx_process_tracker::macos_metadata::{executable, live_identity, process_ids};
    use std::{fs, io::Read};

    // The effective UID, as in the process tracker's own discovery.
    let uid = rustix::process::geteuid().as_raw();
    let mut result = Vec::new();
    for pid in process_ids().map_err(|_| DiscoveryError::Unobservable)? {
        let Ok(before) = live_identity(pid) else {
            continue;
        };
        if before.uid != uid {
            continue;
        }
        let Ok(path) = executable(pid) else { continue };
        if !path.ends_with("Contents/MacOS/ghostty") {
            continue;
        }
        let path = path
            .canonicalize()
            .map_err(|_| DiscoveryError::Unobservable)?;
        if !path.ends_with("Contents/MacOS/ghostty") {
            continue;
        }
        let contents = path
            .parent()
            .and_then(std::path::Path::parent)
            .ok_or(DiscoveryError::Unobservable)?;
        if !contents.parent().is_some_and(|bundle| {
            bundle
                .extension()
                .is_some_and(|extension| extension == "app")
        }) {
            continue;
        }
        let plist_path = contents.join("Info.plist");
        if !fs::symlink_metadata(&plist_path).is_ok_and(|m| m.file_type().is_file()) {
            return Err(DiscoveryError::Unobservable);
        }
        let plist = rustix::fs::open(
            &plist_path,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::NONBLOCK,
            rustix::fs::Mode::empty(),
        )
        .map(fs::File::from)
        .map_err(|_| DiscoveryError::Unobservable)?;
        if !plist.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err(DiscoveryError::Unobservable);
        }
        const MAX_PLIST_BYTES: u64 = 1024 * 1024;
        let mut bytes = Vec::new();
        plist
            .take(MAX_PLIST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| DiscoveryError::Unobservable)?;
        if bytes.len() as u64 > MAX_PLIST_BYTES {
            return Err(DiscoveryError::Unobservable);
        }
        let (identifier, version) = rrx_process_tracker::macos_metadata::bundle_identity(&bytes)
            .ok_or(DiscoveryError::Unobservable)?;
        if identifier != "com.mitchellh.ghostty" {
            continue;
        }
        // Recheck both birth and executable, including exec under the same PID.
        if executable(pid)
            .and_then(|path| path.canonicalize())
            .as_ref()
            .ok()
            != Some(&path)
            || live_identity(pid).ok() != Some(before)
        {
            return Err(DiscoveryError::Unobservable);
        }
        result.push(Generation {
            pid,
            start_time: before.birth,
            executable_path: path,
            version,
        });
    }
    Ok(result)
}
