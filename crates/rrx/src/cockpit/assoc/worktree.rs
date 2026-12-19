use crate::cockpit::{limits::*, tmux::BoundedChild};
use std::{
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::Instant,
};

const GIT: &str = "/usr/bin/git";
const LOCAL_HEAD: &str = "refs/heads/";
const SYMBOLIC_HEAD: &str = "ref: refs/heads/";
const LOCATION_BYTES: usize = 3 * (COCKPIT_PATH_BYTES + 1);
const OBJECT_ID_BYTES: usize = 64 + 1;
const HISTORY_BYTES: usize = COCKPIT_ROOT_COMMITS * OBJECT_ID_BYTES;
/// One `for-each-ref` line for a branch the cockpit can read: its full name,
/// a NUL and its object ID. A longer listing (several refs under the name)
/// is refused as a whole.
const REF_LINE_BYTES: usize = LOCAL_HEAD.len() + COCKPIT_BRANCH_BYTES + 1 + OBJECT_ID_BYTES;
/// The longest `HEAD` file that can name a branch the cockpit shows.
const HEAD_BYTES: usize = SYMBOLIC_HEAD.len() + COCKPIT_BRANCH_BYTES + 1;
pub(super) const HEAD_UNAVAILABLE: &str = "worktree_head_unavailable";
pub(super) const HEAD_NOT_A_BRANCH: &str = "worktree_head_not_a_branch";

#[cfg(test)]
thread_local! {
    pub(super) static HEAD_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Location {
    pub common_dir: PathBuf,
    pub git_dir: PathBuf,
    pub root: PathBuf,
    pub root_id: FileId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct FileId(pub(super) u64, pub(super) u64);

impl FileId {
    /// The server-side identity of a worktree in the page: its root's device
    /// and inode, never its path.
    pub(super) fn label(self) -> String {
        format!("{:x}.{:x}", self.0, self.1)
    }
}

pub(super) fn directory_id(path: &Path) -> Option<FileId> {
    let metadata = fs::metadata(path).ok()?;
    metadata
        .is_dir()
        .then(|| FileId(metadata.dev(), metadata.ino()))
}

pub(super) fn git_command(home: &Path, cwd: &Path) -> Command {
    let mut command = Command::new(GIT);
    command
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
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

/// Whether `name` is a branch name Git accepts after `refs/heads/`, checked
/// without Git (the `git check-ref-format` rules). Only such a name reaches
/// Git argv, always as the full `refs/heads/<name>`, so it is never read as
/// an option, a range or a reflog expression.
pub(super) fn branch_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= COCKPIT_BRANCH_BYTES
        && !name.starts_with(['-', '/'])
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && name
            .bytes()
            .all(|b| b > b' ' && b != 0x7f && !b"~^:?*[\\".contains(&b))
        && name
            .split('/')
            .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

/// The branch the worktree's own `HEAD` names, read from `<git_dir>/HEAD`
/// without Git. A detached or otherwise non-branch `HEAD` has none. Only the
/// branch depends on this file: the location and the Project match do not.
pub(super) fn head_branch(git_dir: &Path) -> Result<String, &'static str> {
    #[cfg(test)]
    HEAD_READS.with(|reads| reads.set(reads.get() + 1));
    let path = git_dir.join("HEAD");
    let metadata = fs::symlink_metadata(&path).map_err(|_| HEAD_UNAVAILABLE)?;
    if !metadata.is_file() {
        return Err(HEAD_UNAVAILABLE);
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .and_then(|file| file.take(HEAD_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| HEAD_UNAVAILABLE)?;
    if bytes.len() > HEAD_BYTES {
        return Err(HEAD_NOT_A_BRANCH);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| HEAD_UNAVAILABLE)?;
    let name = text
        .strip_suffix('\n')
        .unwrap_or(text)
        .strip_prefix(SYMBOLIC_HEAD)
        .ok_or(HEAD_NOT_A_BRANCH)?;
    if name.is_empty() || name.len() > COCKPIT_BRANCH_BYTES || name.chars().any(char::is_control) {
        return Err(HEAD_UNAVAILABLE);
    }
    Ok(name.to_owned())
}

/// The Git children of one poll: an invocation budget and a deadline.
pub(super) struct GitPoll<'a> {
    home: &'a Path,
    #[cfg(test)]
    budget: usize,
    remaining: usize,
    deadline: Instant,
}

impl<'a> GitPoll<'a> {
    pub(super) fn new(home: &'a Path, budget: usize, deadline: Instant) -> Self {
        Self {
            home,
            #[cfg(test)]
            budget,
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

    /// Git children started so far.
    #[cfg(test)]
    pub(super) fn started(&self) -> usize {
        self.budget - self.remaining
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

    /// The sorted root commits reachable from the local branch `base` of the
    /// repository at `location`, in two Git invocations. The branch is read
    /// from the stored ref names that `for-each-ref` lists, and only a name
    /// that is byte for byte `refs/heads/<base>` is accepted. So no other
    /// ref stands in for it: neither one that revision lookup would complete
    /// the name to (such as `refs/tags/refs/heads/<base>`) nor a branch whose
    /// name differs only in case, which a case-insensitive filesystem would
    /// open for the requested name. Its object ID is then the only revision
    /// `rev-list` gets. `None` when no such branch is listed, the name is not
    /// a branch name, or the budget or deadline is spent.
    pub(super) fn roots(&mut self, location: &Location, base: &str) -> Option<Vec<String>> {
        if !branch_name(base) || !self.can_run(2) {
            return None;
        }
        let reference = format!("{LOCAL_HEAD}{base}");
        let listing = self.read(
            &location.root,
            &[
                "for-each-ref",
                "--format=%(refname)%00%(objectname)",
                &reference,
            ],
            REF_LINE_BYTES,
        )?;
        let tip = exact_ref(&listing, &reference)?;
        let output = self.read(
            &location.root,
            &["rev-list", "--max-parents=0", tip, "--"],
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

/// The object ID of the one listed ref whose stored name is byte for byte
/// `reference`. Each line of `listing` is `<name> NUL <object ID>`; a ref
/// name has no NUL, so the split is unambiguous. Other listed names (a ref
/// below `reference/`, or another case of it) are not it.
fn exact_ref<'a>(listing: &'a str, reference: &str) -> Option<&'a str> {
    let mut found = None;
    for line in listing.strip_suffix('\n')?.split('\n') {
        let (name, object) = line.split_once('\0')?;
        if name.as_bytes() == reference.as_bytes() {
            if found.is_some() || !object_id(object) {
                return None;
            }
            found = Some(object);
        }
    }
    found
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
