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
    #[cfg(target_os = "macos")]
    Unobservable,
}

#[derive(Default)]
pub(super) struct Candidates {
    pub(super) generations: Vec<Generation>,
    pub(super) unreadable: usize,
}

impl FromIterator<Result<Generation, ()>> for Candidates {
    fn from_iter<T: IntoIterator<Item = Result<Generation, ()>>>(observations: T) -> Self {
        let mut candidates = Self::default();
        for observation in observations {
            match observation {
                Ok(generation) => candidates.generations.push(generation),
                Err(()) => candidates.unreadable += 1,
            }
        }
        candidates
    }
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
pub(super) fn scan() -> Result<Candidates, DiscoveryError> {
    use rrx_process_tracker::macos_metadata::{executable, live_identity, process_ids};
    use std::path::Path;

    fn bundle_contents(path: &Path) -> Option<&Path> {
        if !path.ends_with("Contents/MacOS/ghostty") {
            return None;
        }
        let contents = path.parent()?.parent()?;
        (contents.parent()?.extension()? == "app").then_some(contents)
    }

    let uid = rustix::process::geteuid().as_raw();
    let pids = process_ids().map_err(|_| DiscoveryError::Unobservable)?;
    Ok(pids
        .into_iter()
        .filter_map(|pid| {
            let before = live_identity(pid);
            if before.as_ref().is_ok_and(|identity| identity.uid != uid) {
                return None;
            }
            let path = executable(pid).ok()?;
            if !path.ends_with("Contents/MacOS/ghostty") {
                return None;
            }

            let observe = || {
                let before = before.map_err(|_| ())?;
                let path = path.canonicalize().map_err(|_| ())?;
                let Some(contents) = bundle_contents(&path) else {
                    return Ok(None);
                };
                let (identifier, version) = bundle_identity(contents).ok_or(())?;
                if identifier != "com.mitchellh.ghostty" {
                    return Ok(None);
                }
                // Recheck both birth and executable, including exec under the same PID.
                if executable(pid)
                    .and_then(|path| path.canonicalize())
                    .map_err(|_| ())?
                    != path
                    || live_identity(pid).map_err(|_| ())? != before
                {
                    return Err(());
                }
                Ok(Some(Generation {
                    pid,
                    start_time: before.birth,
                    executable_path: path,
                    version,
                }))
            };
            observe().transpose()
        })
        .collect())
}

#[cfg(target_os = "macos")]
fn bundle_identity(contents: &std::path::Path) -> Option<(String, String)> {
    use std::{fs, io::Read};

    let plist_path = contents.join("Info.plist");
    if !fs::symlink_metadata(&plist_path).ok()?.is_file() {
        return None;
    }
    let plist = fs::File::from(
        rustix::fs::open(
            &plist_path,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::NONBLOCK,
            rustix::fs::Mode::empty(),
        )
        .ok()?,
    );
    if !plist.metadata().ok()?.is_file() {
        return None;
    }
    const MAX_PLIST_BYTES: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    plist
        .take(MAX_PLIST_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_PLIST_BYTES {
        return None;
    }
    rrx_process_tracker::macos_metadata::bundle_identity(&bytes)
}

// The observer must watch every plausible generation for a negative case.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn candidates() -> Result<Vec<Generation>, DiscoveryError> {
    let scan = scan()?;
    if scan.unreadable != 0 {
        return Err(DiscoveryError::Unobservable);
    }
    Ok(scan.generations)
}
