use crate::cockpit::{limits::*, tmux::BoundedChild};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::Instant,
};

const GIT: &str = "/usr/bin/git";
const LOCAL_HEAD: &str = "refs/heads/";
const LOCATION_BYTES: usize =
    3 * (COCKPIT_PATH_BYTES + 1) + LOCAL_HEAD.len() + COCKPIT_BRANCH_BYTES + 1;
const HISTORY_BYTES: usize = COCKPIT_ROOT_COMMITS * (64 + 1);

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

pub(super) struct GitPoll<'a> {
    home: &'a Path,
    remaining: usize,
    deadline: Instant,
}

impl<'a> GitPoll<'a> {
    pub(super) fn new(home: &'a Path) -> Self {
        Self {
            home,
            remaining: COCKPIT_GIT_PROBES_PER_POLL,
            deadline: Instant::now() + COCKPIT_GIT_TIMEOUT,
        }
    }

    pub(super) fn can_run(&self, count: usize) -> bool {
        self.remaining >= count && Instant::now() < self.deadline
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

    pub(super) fn location(&mut self, cwd: &Path) -> Option<(Location, Option<String>)> {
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
                "--symbolic-full-name",
                "HEAD",
            ],
            LOCATION_BYTES,
        )?;
        // Git's path output is line-delimited. Refuse an ambiguous record.
        let lines: Vec<_> = output.strip_suffix('\n')?.split('\n').collect();
        let [root, common_dir, git_dir, head] = <[&str; 4]>::try_from(lines).ok()?;
        let root = canonical_directory(root)?;
        let root_id = directory_id(&root)?;
        let branch = head
            .strip_prefix(LOCAL_HEAD)
            .filter(|name| !name.is_empty() && name.len() <= COCKPIT_BRANCH_BYTES)
            .filter(|name| !name.chars().any(char::is_control))
            .map(str::to_owned);
        Some((
            Location {
                common_dir: canonical_directory(common_dir)?,
                git_dir: canonical_directory(git_dir)?,
                root,
                root_id,
            },
            branch,
        ))
    }

    pub(super) fn roots(&mut self, location: &Location, base: &str) -> Option<Vec<String>> {
        if base.is_empty() || base.starts_with('-') || base.len() > COCKPIT_BRANCH_BYTES {
            return None;
        }
        let checked = self.read(
            &location.root,
            &["check-ref-format", "--branch", base],
            COCKPIT_BRANCH_BYTES + 1,
        )?;
        // Do not accept a checkout shorthand that expands to another ref.
        if checked.strip_suffix('\n') != Some(base) {
            return None;
        }
        let reference = format!("{LOCAL_HEAD}{base}");
        let output = self.read(
            &location.root,
            &["rev-list", "--max-parents=0", &reference, "--"],
            HISTORY_BYTES,
        )?;
        let mut commits = Vec::new();
        for commit in output.strip_suffix('\n')?.split('\n') {
            if !matches!(commit.len(), 40 | 64)
                || !commit
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || commits.len() == COCKPIT_ROOT_COMMITS
            {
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
