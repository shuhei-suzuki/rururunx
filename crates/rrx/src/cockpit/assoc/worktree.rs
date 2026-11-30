use crate::cockpit::{limits::*, tmux::BoundedChild};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::Instant,
};

const GIT: &str = "/usr/bin/git";
const LOCAL_HEAD: &str = "refs/heads/";
const LOCATION_BYTES: usize = 3 * (COCKPIT_PATH_BYTES + 1);
const HISTORY_BYTES: usize = COCKPIT_ROOT_COMMITS * (64 + 1);
// A refname holds no space or control character, so the worktree path,
// which may hold spaces, is the rest of the line.
const REFS_FORMAT: &str = "--format=%(objectname) %(refname) %(worktreepath)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Location {
    pub common_dir: PathBuf,
    pub git_dir: PathBuf,
    pub root: PathBuf,
    pub root_id: FileId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct FileId(u64, u64);

pub(super) fn directory_id(path: &Path) -> Option<FileId> {
    let metadata = fs::metadata(path).ok()?;
    metadata
        .is_dir()
        .then(|| FileId(metadata.dev(), metadata.ino()))
}

pub(super) struct WorktreeKey<'a> {
    pub location: &'a Location,
    pub base_root_commits: &'a [String],
}

/// The local branches of one repository, read once per poll and common
/// directory: the OID of each requested base, and the branch checked out in
/// each worktree that has one.
pub(super) struct Refs {
    pub bases: BTreeMap<String, String>,
    checked_out: Vec<(PathBuf, String)>,
}

impl Refs {
    /// The branch checked out in the worktree at canonical `root`. A detached
    /// or unborn HEAD has none.
    pub(super) fn branch(&self, root: &Path) -> Option<String> {
        let found = self
            .checked_out
            .iter()
            .find(|(path, _)| path == root)
            .or_else(|| {
                self.checked_out
                    .iter()
                    .find(|(path, _)| path.canonicalize().is_ok_and(|path| path == root))
            })?;
        Some(found.1.clone())
    }
}

pub(super) fn git_command(home: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(GIT);
    command
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .arg("-C")
        .arg(cwd);
    command
}

fn object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) struct GitPoll<'a> {
    home: &'a Path,
    remaining: usize,
    deadline: Instant,
}

impl<'a> GitPoll<'a> {
    pub(super) fn new(home: &'a Path, budget: usize, deadline: Instant) -> Self {
        Self {
            home,
            remaining: budget,
            deadline,
        }
    }

    pub(super) fn can_run(&self, count: usize) -> bool {
        self.remaining >= count && Instant::now() < self.deadline
    }

    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }

    fn read(&mut self, cwd: &Path, args: &[&str], limit: usize) -> Option<String> {
        if !self.can_run(1) {
            return None;
        }
        self.remaining -= 1;
        let mut command = git_command(self.home, cwd);
        command.args(args);
        let output = BoundedChild::piped(command)
            .ok()?
            .collect(limit, self.deadline, &AtomicBool::new(false))
            .ok()?;
        if !output.success {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }

    /// The worktree location of `cwd`. It needs no HEAD, so an unborn or
    /// unreadable HEAD does not hide the worktree.
    pub(super) fn location(&mut self, cwd: &Path) -> Option<Location> {
        if !cwd.is_absolute() || cwd.as_os_str().len() > COCKPIT_PATH_BYTES {
            return None;
        }
        let output = self.read(
            cwd,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-common-dir",
                "--git-dir",
            ],
            LOCATION_BYTES,
        )?;
        // Git's path output is line-delimited. Refuse an ambiguous record.
        let lines: Vec<_> = output.strip_suffix('\n')?.split('\n').collect();
        let [root, common_dir, git_dir] = <[&str; 3]>::try_from(lines).ok()?;
        let root = canonical_directory(root)?;
        Some(Location {
            root_id: directory_id(&root)?,
            common_dir: canonical_directory(common_dir)?,
            git_dir: canonical_directory(git_dir)?,
            root,
        })
    }

    /// The local branches of the repository at `location`. A base name is
    /// never passed to Git: it is compared with the refnames Git lists.
    pub(super) fn refs(&mut self, location: &Location, bases: &BTreeSet<&str>) -> Option<Refs> {
        let output = self.read(
            &location.root,
            &["for-each-ref", REFS_FORMAT, LOCAL_HEAD],
            COCKPIT_LIST_BYTES,
        )?;
        let mut refs = Refs {
            bases: BTreeMap::new(),
            checked_out: Vec::new(),
        };
        let Some(body) = output.strip_suffix('\n') else {
            return output.is_empty().then_some(refs);
        };
        for line in body.split('\n') {
            if line.chars().any(char::is_control) {
                return None;
            }
            let (oid, rest) = line.split_once(' ')?;
            let (refname, path) = rest.split_once(' ')?;
            let name = refname.strip_prefix(LOCAL_HEAD)?;
            if !object_id(oid) || name.is_empty() {
                return None;
            }
            if bases.contains(name) {
                refs.bases.insert(name.to_owned(), oid.to_owned());
            }
            if !path.is_empty() && name.len() <= COCKPIT_BRANCH_BYTES {
                let path = Path::new(path);
                if !path.is_absolute() || path.as_os_str().len() > COCKPIT_PATH_BYTES {
                    return None;
                }
                refs.checked_out.push((path.to_path_buf(), name.to_owned()));
            }
        }
        Some(refs)
    }

    /// The sorted root commits reachable from commit `oid`.
    pub(super) fn roots(&mut self, location: &Location, oid: &str) -> Option<Vec<String>> {
        if !object_id(oid) {
            return None;
        }
        let output = self.read(
            &location.root,
            &["rev-list", "--max-parents=0", oid, "--"],
            HISTORY_BYTES,
        )?;
        let mut commits = Vec::new();
        for commit in output.strip_suffix('\n')?.split('\n') {
            if !object_id(commit) || commits.len() == COCKPIT_ROOT_COMMITS {
                return None;
            }
            commits.push(commit.to_owned());
        }
        commits.sort_unstable();
        commits.dedup();
        Some(commits)
    }
}

fn canonical_directory(text: &str) -> Option<PathBuf> {
    let path = Path::new(text);
    if !path.is_absolute() || text.len() > COCKPIT_PATH_BYTES || text.chars().any(char::is_control)
    {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    let text = canonical.to_str()?;
    (text.len() <= COCKPIT_PATH_BYTES && !text.chars().any(char::is_control)).then_some(canonical)
}
