use crate::runtime::control::{GhosttyGeneration, TerminalBindingTarget};
use std::path::PathBuf;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Generation {
    pub pid: u32,
    pub start_time: (u64, u64),
    pub executable_path: PathBuf,
    pub version: String,
}

impl Generation {
    pub(super) fn binding_generation(&self) -> GhosttyGeneration {
        GhosttyGeneration {
            pid: self.pid,
            start_time: self.start_time,
            executable_path: self.executable_path.clone(),
            version: self.version.clone(),
        }
    }

    pub(super) fn binding_target(&self, id: &str) -> TerminalBindingTarget {
        TerminalBindingTarget::Ghostty {
            generation: self.binding_generation(),
            terminal_id: id.to_owned(),
        }
    }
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

/// The process metadata one scan reads. Tests replace it to inject read
/// failures behind a plausible candidate.
#[cfg(target_os = "macos")]
trait Metadata {
    fn process_ids(&self) -> std::io::Result<Vec<u32>>;
    fn identity(&self, pid: u32) -> std::io::Result<rrx_process_tracker::Identity>;
    fn executable(&self, pid: u32) -> std::io::Result<PathBuf>;
    fn canonical(&self, path: &std::path::Path) -> std::io::Result<PathBuf>;
    /// The bundle identifier and version from `<contents>/Info.plist`.
    fn bundle(&self, contents: &std::path::Path) -> Option<(String, String)>;
}

#[cfg(target_os = "macos")]
struct Libproc;

#[cfg(target_os = "macos")]
impl Metadata for Libproc {
    fn process_ids(&self) -> std::io::Result<Vec<u32>> {
        rrx_process_tracker::macos_metadata::process_ids()
    }

    fn identity(&self, pid: u32) -> std::io::Result<rrx_process_tracker::Identity> {
        rrx_process_tracker::macos_metadata::live_identity(pid)
    }

    fn executable(&self, pid: u32) -> std::io::Result<PathBuf> {
        rrx_process_tracker::macos_metadata::executable(pid)
    }

    fn canonical(&self, path: &std::path::Path) -> std::io::Result<PathBuf> {
        path.canonicalize()
    }

    fn bundle(&self, contents: &std::path::Path) -> Option<(String, String)> {
        bundle_identity(contents)
    }
}

#[cfg(target_os = "macos")]
pub(super) fn scan() -> Result<Candidates, DiscoveryError> {
    scan_with(&Libproc, rustix::process::geteuid().as_raw())
}

#[cfg(target_os = "macos")]
fn scan_with(metadata: &dyn Metadata, uid: u32) -> Result<Candidates, DiscoveryError> {
    use rustix::io::Errno;
    use std::path::Path;

    fn bundle_contents(path: &Path) -> Option<&Path> {
        if !path.ends_with("Contents/MacOS/ghostty") {
            return None;
        }
        let contents = path.parent()?.parent()?;
        (contents.parent()?.extension()? == "app").then_some(contents)
    }

    let pids = metadata
        .process_ids()
        .map_err(|_| DiscoveryError::Unobservable)?;
    Ok(pids
        .into_iter()
        .filter_map(|pid| {
            let before = match metadata.identity(pid) {
                Ok(identity) if identity.uid != uid => return None,
                // libproc can deny another user's identity even when its
                // executable path is readable. Do not report that process.
                Err(error) if error.raw_os_error() == Some(Errno::PERM.raw_os_error()) => {
                    return None;
                }
                result => result,
            };
            let path = metadata.executable(pid).ok()?;
            if !path.ends_with("Contents/MacOS/ghostty") {
                return None;
            }

            let observe = || {
                let before = before.map_err(|_| ())?;
                let path = metadata.canonical(&path).map_err(|_| ())?;
                let Some(contents) = bundle_contents(&path) else {
                    return Ok(None);
                };
                let (identifier, version) = metadata.bundle(contents).ok_or(())?;
                if identifier != "com.mitchellh.ghostty" {
                    return Ok(None);
                }
                // Recheck both birth and executable, including exec under the same PID.
                if metadata
                    .executable(pid)
                    .and_then(|path| metadata.canonical(&path))
                    .map_err(|_| ())?
                    != path
                    || metadata.identity(pid).map_err(|_| ())? != before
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

/// Whether the process of a stored generation is still that generation.
/// `Ok(false)` needs positive evidence: no process has the PID, or the
/// process at the PID is another user's, was born at another time, or runs
/// another readable executable. A process whose identity or executable
/// cannot be read is `Err`, never gone.
#[cfg(target_os = "macos")]
pub(super) fn generation_present(generation: &GhosttyGeneration) -> Result<bool, ()> {
    present_with(&Libproc, rustix::process::geteuid().as_raw(), generation)
}

#[cfg(target_os = "macos")]
fn present_with(
    metadata: &dyn Metadata,
    uid: u32,
    generation: &GhosttyGeneration,
) -> Result<bool, ()> {
    use rustix::io::Errno;

    let identity = match metadata.identity(generation.pid) {
        Err(error) if error.raw_os_error() == Some(Errno::SRCH.raw_os_error()) => {
            return Ok(false);
        }
        result => result.map_err(|_| ())?,
    };
    if identity.uid != uid || identity.birth != generation.start_time {
        return Ok(false);
    }
    let path = metadata
        .executable(generation.pid)
        .and_then(|path| metadata.canonical(&path))
        .map_err(|_| ())?;
    Ok(path == generation.executable_path)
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use rrx_process_tracker::Identity;
    use std::{cell::Cell, io, path::Path};

    const UID: u32 = 501;

    /// Pid 10 is readable; pid 11 has an unreadable Info.plist; pid 12
    /// changes its identity between the two reads; pid 13 is another
    /// user's; pid 14 is not a Ghostty executable; pid 18 is alive with an
    /// unreadable executable.
    struct Fake {
        pids: &'static [u32],
        reads_of_12: Cell<u32>,
    }

    fn bundle(pid: u32) -> PathBuf {
        format!("/fixture/{pid}.app/Contents/MacOS/ghostty").into()
    }

    impl Metadata for Fake {
        fn process_ids(&self) -> io::Result<Vec<u32>> {
            Ok(self.pids.to_vec())
        }

        fn identity(&self, pid: u32) -> io::Result<Identity> {
            use rustix::io::Errno;

            match pid {
                15 => return Err(Errno::PERM.into()),
                16 => return Err(Errno::SRCH.into()),
                17 => return Err(Errno::ACCESS.into()),
                _ => {}
            }
            let mut birth: (u64, u64) = (pid.into(), 0);
            if pid == 12 {
                self.reads_of_12.set(self.reads_of_12.get() + 1);
                birth.1 = self.reads_of_12.get().into();
            }
            let uid = if pid == 13 { UID + 1 } else { UID };
            Ok(Identity { pid, uid, birth })
        }

        fn executable(&self, pid: u32) -> io::Result<PathBuf> {
            match pid {
                14 => Ok("/usr/bin/true".into()),
                18 => Err(rustix::io::Errno::ACCESS.into()),
                _ => Ok(bundle(pid)),
            }
        }

        fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
            Ok(path.into())
        }

        fn bundle(&self, contents: &Path) -> Option<(String, String)> {
            (!contents.starts_with("/fixture/11.app"))
                .then(|| ("com.mitchellh.ghostty".into(), "fixture-version".into()))
        }
    }

    // L8 mutations: drop the failed observations in `scan_with` (for
    // example `observe().ok().flatten().map(Ok)`), skip the identity
    // recheck, stop the scan at the first failure, or count another user's
    // process or a non-Ghostty executable.
    #[test]
    fn t_ghostty_l8_scan_counts_unreadable_candidates() {
        let fake = Fake {
            pids: &[10, 11, 12, 13, 14],
            reads_of_12: Cell::new(0),
        };
        let scan = scan_with(&fake, UID).unwrap();
        assert_eq!(scan.unreadable, 2);
        assert_eq!(
            scan.generations,
            [Generation {
                pid: 10,
                start_time: (10, 0),
                executable_path: bundle(10),
                version: "fixture-version".into(),
            }]
        );
    }

    // Opus L2 mutation: count initial EPERM, or suppress other identity
    // errors (including ESRCH or EACCES) along with EPERM.
    #[test]
    fn t_ghostty_scan_omits_eperm_only() {
        let cases: [(&[u32], usize); 2] = [(&[15], 0), (&[15, 16, 17], 2)];
        for (pids, unreadable) in cases {
            let scan = scan_with(
                &Fake {
                    pids,
                    reads_of_12: Cell::new(0),
                },
                UID,
            )
            .unwrap();
            assert_eq!(scan.unreadable, unreadable);
            assert!(scan.generations.is_empty());
        }
    }

    // Mutations: report gone for an unreadable executable (pid 18) or an
    // unreadable identity (EACCES, EPERM), or report present for a PID that
    // no longer exists, another birth, another user or another executable.
    #[test]
    fn generation_present_needs_positive_evidence_of_absence() {
        let fake = Fake {
            pids: &[],
            reads_of_12: Cell::new(0),
        };
        let stored = |pid: u32| GhosttyGeneration {
            pid,
            start_time: (pid.into(), 0),
            executable_path: bundle(pid),
            version: "fixture-version".into(),
        };
        assert_eq!(present_with(&fake, UID, &stored(10)), Ok(true));
        for unreadable in [18, 17, 15] {
            assert_eq!(present_with(&fake, UID, &stored(unreadable)), Err(()));
        }
        let mut reborn = stored(10);
        reborn.start_time.1 += 1;
        let mut replaced = stored(10);
        replaced.executable_path = bundle(11);
        for gone in [stored(16), stored(13), reborn, replaced] {
            assert_eq!(present_with(&fake, UID, &gone), Ok(false));
        }
    }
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
