use super::{
    BUSY, PROBE_UNAVAILABLE,
    state::{self, Source},
    worktree::{self, FileId, GitPoll, Location},
};
use crate::{
    cockpit::limits::{COCKPIT_ASSOC_STATS, COCKPIT_PATH_BYTES},
    domain::{GoalId, ProjectId, TaskId},
    runtime::control::{
        CockpitLocationSource, CockpitPhase, CockpitRepositoryIdentity, Shown, TerminalBinding,
        WorktreeKey,
    },
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, hash_map::Entry},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

/// The reason for rejecting a working directory or Git-resolved location.
pub(super) const OUTSIDE_ROOTS: &str = "outside_project_roots";
const GIT_BUDGET: &str = "git_probe_budget";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::cockpit) struct Project {
    pub id: ProjectId,
    /// The canonical Project root that rrxd registered.
    pub root: PathBuf,
    pub base: String,
    pub repository: CockpitRepositoryIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::cockpit) struct Task {
    pub project: ProjectId,
    pub goal: GoalId,
    pub id: TaskId,
    pub issue: Option<u64>,
    pub path: PathBuf,
    pub phase: Shown<CockpitPhase>,
    pub branch: Shown<String>,
    pub location_source: CockpitLocationSource,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::cockpit) struct Projection {
    pub projects: Vec<Project>,
    pub projects_complete: bool,
    pub tasks: Vec<Task>,
    /// Every Task row of every readable Goal was read and none was skipped.
    pub tasks_complete: bool,
}

impl Projection {
    /// Whether `path` lies inside a Registered Project's canonical root, from
    /// its path components alone: no filesystem or Git call. A `..` component
    /// or a relative path is never inside.
    pub(super) fn inside_root(&self, path: &Path) -> bool {
        path.is_absolute()
            && path.as_os_str().len() <= COCKPIT_PATH_BYTES
            && path
                .components()
                .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
            && self.projects.iter().any(|project| {
                project.root.is_absolute()
                    && project.root.components().count() > 1
                    && path.starts_with(&project.root)
            })
    }

    /// Check all canonical paths returned by the location probe before using
    /// them. A registered common directory can authorize Git metadata outside
    /// the roots, as with `--separate-git-dir`.
    fn allows_location(&self, location: &Location) -> bool {
        self.inside_root(&location.root)
            && ((self.inside_root(&location.git_dir) && self.inside_root(&location.common_dir))
                || self
                    .projects
                    .iter()
                    .any(|project| project.repository.common_dir == location.common_dir))
    }
}

/// Paths whose filesystem or Git work has started and not returned, across
/// all workers. Another poll skips such a path instead of waiting on it, so
/// one path that never returns holds at most one worker.
#[derive(Default)]
pub(super) struct InFlight(Mutex<HashSet<PathBuf>>);

pub(super) struct Claim<'a> {
    set: &'a InFlight,
    path: PathBuf,
}

impl InFlight {
    pub(super) fn claim(&self, path: &Path) -> Option<Claim<'_>> {
        self.0
            .lock()
            .expect("in-flight path mutex")
            .insert(path.to_path_buf())
            .then(|| Claim {
                set: self,
                path: path.to_path_buf(),
            })
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.set
            .0
            .lock()
            .expect("in-flight path mutex")
            .remove(&self.path);
    }
}

pub(super) struct Probe {
    location: Location,
    branch: Result<String, &'static str>,
    /// The root commits of each candidate Project's base that were read.
    histories: BTreeMap<ProjectId, Arc<Vec<String>>>,
    project: Source<ProjectId>,
}

/// What one poll found for one working directory.
#[derive(Clone)]
pub(super) enum Found {
    Probe(Arc<Probe>),
    /// The reported directory or resolved location failed the Registered
    /// Project path checks.
    Outside {
        projects_complete: bool,
        /// The location Git returned, when it was the location that failed.
        location: Option<Arc<Location>>,
    },
    /// Not probed, for this reason.
    Missing(&'static str),
}

/// The Git work of one poll over distinct working directories, in order.
/// Each directory costs one location call, made only for paths lexically
/// inside a Registered Project root and while no other worker is working on
/// the same directory. The resolved location must pass the path checks
/// before reading HEAD or history. Each distinct `(common_dir, base)` costs two
/// calls in the poll: the exact base branch and its history. Nothing is kept
/// for a later poll.
pub(super) fn probe(
    cwds: &[PathBuf],
    projection: &Projection,
    git: &mut GitPoll<'_>,
    in_flight: &InFlight,
) -> Vec<Found> {
    let mut histories: HashMap<(PathBuf, String), Option<Arc<Vec<String>>>> = HashMap::new();
    let mut found = Vec::with_capacity(cwds.len());
    for cwd in cwds {
        if !projection.inside_root(cwd) {
            found.push(Found::Outside {
                projects_complete: projection.projects_complete,
                location: None,
            });
            continue;
        }
        if !git.can_run(1) {
            found.push(Found::Missing(GIT_BUDGET));
            continue;
        }
        let Some(claim) = in_flight.claim(cwd) else {
            found.push(Found::Missing(BUSY));
            continue;
        };
        let Some(location) = git.location(cwd) else {
            found.push(Found::Missing(PROBE_UNAVAILABLE));
            continue;
        };
        if !projection.allows_location(&location) {
            found.push(Found::Outside {
                projects_complete: projection.projects_complete,
                location: Some(Arc::new(location)),
            });
            continue;
        }
        let branch = worktree::head_branch(&location.git_dir);
        drop(claim);
        let candidates: Vec<_> = projection
            .projects
            .iter()
            .filter(|project| project.repository.common_dir == location.common_dir)
            .collect();
        for project in &candidates {
            let key = (location.common_dir.clone(), project.base.clone());
            if let Entry::Vacant(entry) = histories.entry(key) {
                entry.insert(git.roots(&location, &project.base).map(Arc::new));
            }
        }
        found.push(Found::Probe(Arc::new(Probe::new(
            location,
            branch,
            &candidates,
            &histories,
            projection.projects_complete,
        ))));
    }
    found
}

/// How a probe compares with the key a binding stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyCheck {
    Same,
    Moved,
    Mismatch,
    /// The probe did not read the bound Project's base history.
    Unverified,
}

impl Probe {
    fn new(
        location: Location,
        branch: Result<String, &'static str>,
        candidates: &[&Project],
        read: &HashMap<(PathBuf, String), Option<Arc<Vec<String>>>>,
        projects_complete: bool,
    ) -> Self {
        let mut histories = BTreeMap::new();
        let mut matches = Vec::new();
        let mut verified = true;
        for project in candidates {
            let key = (location.common_dir.clone(), project.base.clone());
            let Some(Some(roots)) = read.get(&key) else {
                verified = false;
                continue;
            };
            if location.common_dir == project.repository.common_dir
                && roots.as_slice() == project.repository.base_root_commits.as_slice()
            {
                matches.push(project.id);
            }
            histories.insert(project.id, Arc::clone(roots));
        }
        let project = match matches.as_slice() {
            _ if !verified => Source::unknown("git_history_unavailable"),
            _ if !projects_complete => Source::unknown("projects_incomplete"),
            [_, _, ..] => Source::ambiguous(matches),
            [id] => Source::inferred(*id, "git_common_dir_and_base_roots"),
            [] => Source::Unregistered {},
        };
        Self {
            location,
            branch,
            histories,
            project,
        }
    }

    /// An unregistered probe of `root` without Git.
    #[cfg(test)]
    pub(super) fn fixture(root: PathBuf) -> Self {
        Self {
            location: Location {
                common_dir: root.join(".git"),
                git_dir: root.join(".git"),
                root_id: worktree::directory_id(Path::new("/")).expect("root directory"),
                root,
            },
            branch: Err(worktree::HEAD_UNAVAILABLE),
            histories: BTreeMap::new(),
            project: Source::Unregistered {},
        }
    }

    pub(super) fn root_id(&self) -> FileId {
        self.location.root_id
    }

    pub(super) fn root(&self) -> &Path {
        &self.location.root
    }

    /// Everything Git returned for the probed directory.
    pub(super) fn location(&self) -> &Location {
        &self.location
    }

    /// The key a binding of `project` stores, if this probe read its base
    /// history.
    pub(super) fn key(&self, project: ProjectId) -> Option<WorktreeKey> {
        Some(WorktreeKey {
            common_dir: self.location.common_dir.clone(),
            git_dir: self.location.git_dir.clone(),
            worktree_root: self.location.root.clone(),
            root_dev: self.location.root_id.0,
            root_ino: self.location.root_id.1,
            base_root_commits: self.histories.get(&project)?.as_ref().clone(),
        })
    }

    /// Compare this probe with the key stored for `project`. A changed common
    /// directory or base history is a `Mismatch`; a changed root, root
    /// identity or Git directory is `Moved`.
    pub(super) fn check(&self, stored: &WorktreeKey, project: ProjectId) -> KeyCheck {
        if self.location.common_dir != stored.common_dir {
            return KeyCheck::Mismatch;
        }
        let Some(roots) = self.histories.get(&project) else {
            return KeyCheck::Unverified;
        };
        if roots.as_slice() != stored.base_root_commits.as_slice() {
            KeyCheck::Mismatch
        } else if self.location.git_dir != stored.git_dir
            || self.location.root != stored.worktree_root
            || self.location.root_id != FileId(stored.root_dev, stored.root_ino)
        {
            KeyCheck::Moved
        } else {
            KeyCheck::Same
        }
    }
}

pub(super) type Stat = dyn Fn(&Path) -> Option<FileId> + Send + Sync;

/// The projected Tasks of each observed root, and whether every distinct
/// projected path was resolved. A path that another worker is still
/// stat'ing, that was not stat'ed before the deadline, or that is beyond
/// `COCKPIT_ASSOC_STATS` makes the result incomplete.
pub(super) fn resolve_tasks(
    tasks: &[Task],
    roots: &BTreeSet<FileId>,
    stat: &Stat,
    in_flight: &InFlight,
    deadline: Instant,
) -> (HashMap<FileId, Arc<Vec<Task>>>, bool) {
    if roots.is_empty() {
        return (HashMap::new(), true);
    }
    let mut complete = true;
    let mut paths: HashMap<PathBuf, Option<FileId>> = HashMap::new();
    let mut resolved: HashMap<_, Vec<_>> = HashMap::new();
    for task in tasks {
        let stats = paths.len();
        let root = match paths.entry(task.path.clone()) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                let root = if !task.path.is_absolute() {
                    None
                } else if stats >= COCKPIT_ASSOC_STATS || Instant::now() >= deadline {
                    complete = false;
                    None
                } else if let Some(_claim) = in_flight.claim(&task.path) {
                    stat(&task.path)
                } else {
                    complete = false;
                    None
                };
                *entry.insert(root)
            }
        };
        if let Some(root) = root.filter(|root| roots.contains(root)) {
            resolved.entry(root).or_default().push(task.clone());
        }
    }
    let resolved = resolved
        .into_iter()
        .map(|(id, tasks)| (id, Arc::new(tasks)))
        .collect();
    (resolved, complete)
}

#[derive(Serialize)]
pub(super) struct TaskFields<'a> {
    id: TaskId,
    project: ProjectId,
    goal: GoalId,
    phase: Source<&'a CockpitPhase>,
    issue: Source<u64>,
    branch: Source<&'a str>,
    location_source: CockpitLocationSource,
}

impl<'a> From<&'a Task> for TaskFields<'a> {
    fn from(task: &'a Task) -> Self {
        let branch = match &task.branch {
            Shown::Value { value } => Source::Runtime {
                value: value.as_str(),
            },
            _ => Source::unknown("projected_branch_unavailable"),
        };
        Self {
            id: task.id,
            project: task.project,
            goal: task.goal,
            phase: state::phase(&task.phase),
            issue: task
                .issue
                .map_or(Source::unknown("projected_issue_absent"), |value| {
                    Source::Runtime { value }
                }),
            branch,
            location_source: task.location_source,
        }
    }
}

/// The reason a terminal names, instead of the list, when its worktree has
/// several Task candidates: they are sent once, on the worktree row.
pub(super) const ON_WORKTREE_ROW: &str = "listed_on_worktree_row";
pub(in crate::cockpit) const BYTE_LIMIT: &str = "overview_byte_limit";
/// A worktree row that lists its candidates by Task ID only. Each ID is a
/// Task of the paged Goals and Tasks overview.
pub(super) const BY_TASK_ID: &str = "listed_by_task_id";

/// The worktree's projected Tasks as an association can use them.
#[derive(Clone, Copy)]
pub(super) enum WorktreeTasks<'a> {
    Known(&'a [Task]),
    Unknown(&'static str),
}

/// What an association attributes from.
#[derive(Clone, Copy)]
pub(super) enum Seen<'a> {
    Probe(&'a Probe),
    Outside { projects_complete: bool },
    Missing(&'static str),
}

impl Found {
    pub(super) fn seen(&self) -> Seen<'_> {
        match self {
            Self::Probe(probe) => Seen::Probe(probe),
            Self::Outside {
                projects_complete, ..
            } => Seen::Outside {
                projects_complete: *projects_complete,
            },
            Self::Missing(reason) => Seen::Missing(reason),
        }
    }
}

#[derive(Serialize)]
struct PhaseCandidate<'a> {
    task: TaskId,
    value: Option<&'a CockpitPhase>,
}

#[derive(Serialize)]
pub(in crate::cockpit) struct Attribution<'a> {
    /// The matched worktree's server-side identity. The page groups and links
    /// terminals by it, never by path.
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree_id: Option<String>,
    project: Source<ProjectId>,
    worktree: Source<&'a Path>,
    branch: Source<&'a str>,
    goal: Source<GoalId>,
    /// A decimal string, so a browser whose Number is f64 shows the exact
    /// digits the CLI printed.
    issue: Source<String>,
    task: Source<TaskId>,
    phase: Source<PhaseCandidate<'a>>,
    worktree_task: Source<TaskFields<'a>>,
}

/// `source` without its value, unless it is an operator-confirmed ID or
/// Issue: those are small and bounded (a UUID, or at most the 20 digits of
/// `u64::MAX`), so a terminal keeps them in its summary, before any path,
/// Task or Phase detail.
fn keep_confirmed<T>(source: Source<T>) -> Source<T> {
    match source {
        Source::OperatorConfirmed { .. } => source,
        source => source.summary(BYTE_LIMIT),
    }
}

impl Attribution<'_> {
    /// Every field reduced to its label, reason and candidate count, except
    /// the operator-confirmed Project, Goal and Issue, which keep their
    /// values. The worktree identity stays: its size is fixed too.
    pub(super) fn summary(self) -> Self {
        Self {
            worktree_id: self.worktree_id,
            project: keep_confirmed(self.project),
            worktree: self.worktree.summary(BYTE_LIMIT),
            branch: self.branch.summary(BYTE_LIMIT),
            goal: keep_confirmed(self.goal),
            issue: keep_confirmed(self.issue),
            task: self.task.summary(BYTE_LIMIT),
            phase: self.phase.summary(BYTE_LIMIT),
            worktree_task: self.worktree_task.summary(BYTE_LIMIT),
        }
    }

    /// The summary with the terminal's first `keep` candidate Task IDs. A
    /// list cut short keeps its full count and names `overview_byte_limit`;
    /// the Phase and every other detail are cut with that reason.
    pub(super) fn with_task_ids(mut self, keep: usize) -> Self {
        let task = std::mem::replace(&mut self.task, Source::unknown(BYTE_LIMIT));
        let task = match task {
            Source::Ambiguous {
                count,
                candidates: Some(ids),
                ..
            } => Source::Ambiguous {
                count,
                candidates: Some(ids.into_iter().take(keep).collect()),
                reason: (keep < count).then_some(BYTE_LIMIT),
            },
            Source::Runtime { value } if keep > 0 => Source::Runtime { value },
            task => task.summary(BYTE_LIMIT),
        };
        let mut summary = self.summary();
        summary.task = task;
        summary
    }

    /// How many candidate Task IDs this terminal names.
    pub(super) fn task_count(&self) -> usize {
        match &self.task {
            Source::Ambiguous {
                candidates: Some(ids),
                ..
            } => ids.len(),
            Source::Runtime { .. } => 1,
            _ => 0,
        }
    }
}

/// `stale` names why the projection that the association used is no longer
/// current: then no value that came from it is shown.
pub(super) fn attribute<'a>(
    seen: Seen<'a>,
    tasks: WorktreeTasks<'a>,
    stale: Option<&'static str>,
    binding: Option<&TerminalBinding>,
) -> Attribution<'a> {
    let tasks = match (stale, tasks) {
        (Some(reason), _) => WorktreeTasks::Unknown(reason),
        (None, tasks) => tasks,
    };
    let task_list = match tasks {
        WorktreeTasks::Known(tasks) => tasks,
        WorktreeTasks::Unknown(_) => &[][..],
    };
    let bound_tasks = || {
        task_list.iter().filter(|task| {
            binding.is_some_and(|binding| {
                binding.project_id == task.project && binding.goal == Some(task.goal)
            })
        })
    };
    let terminal_phase = bound_tasks().map(|task| PhaseCandidate {
        task: task.id,
        value: match &task.phase {
            Shown::Value { value } => Some(value),
            _ => None,
        },
    });
    let unbound = stale.unwrap_or("no_verifying_binding");
    let (project, worktree, branch, worktree_id) = match seen {
        Seen::Missing(reason) => (
            Source::unknown(reason),
            Source::unknown(reason),
            Source::unknown(reason),
            None,
        ),
        Seen::Outside { projects_complete } => (
            match stale {
                Some(reason) => Source::unknown(reason),
                None if projects_complete => Source::Unregistered {},
                None => Source::unknown("projects_incomplete"),
            },
            Source::unknown(OUTSIDE_ROOTS),
            Source::unknown(OUTSIDE_ROOTS),
            None,
        ),
        Seen::Probe(probe) => {
            let value = probe.location.root.as_path();
            (
                match (binding, stale) {
                    (_, Some(reason)) => Source::unknown(reason),
                    (Some(binding), None) => Source::OperatorConfirmed {
                        value: binding.project_id,
                    },
                    (None, None) => probe.project.clone(),
                },
                if binding.is_some() {
                    Source::OperatorConfirmed { value }
                } else {
                    Source::inferred(value, "git_worktree_root")
                },
                match &probe.branch {
                    Ok(branch) => Source::inferred(branch.as_str(), "git_head_file"),
                    Err(reason) => Source::unknown(reason),
                },
                Some(probe.location.root_id.label()),
            )
        }
    };
    Attribution {
        worktree_id,
        project,
        worktree,
        branch,
        goal: Source::confirmed(binding.and_then(|binding| binding.goal)),
        issue: Source::confirmed(
            binding
                .and_then(|binding| binding.issue)
                .map(|issue| issue.to_string()),
        ),
        task: match (binding, tasks) {
            (None, _) => Source::unknown(unbound),
            (Some(_), WorktreeTasks::Unknown(reason)) => Source::unknown(reason),
            (Some(_), WorktreeTasks::Known(_)) => {
                Source::candidates(bound_tasks().map(|task| task.id))
            }
        },
        phase: match (binding, tasks) {
            (None, _) => Source::unknown(unbound),
            (Some(_), WorktreeTasks::Unknown(reason)) => Source::unknown(reason),
            (Some(_), WorktreeTasks::Known(_)) => match Source::candidates(terminal_phase) {
                Source::Runtime { value } if value.value.is_none() => {
                    Source::unknown("projected_phase_unavailable")
                }
                source => source,
            },
        },
        worktree_task: match tasks {
            WorktreeTasks::Unknown(reason) => Source::unknown(reason),
            WorktreeTasks::Known([]) => Source::unknown("no_projected_task"),
            WorktreeTasks::Known([task]) => Source::Runtime {
                value: TaskFields::from(task),
            },
            WorktreeTasks::Known(tasks) => Source::ambiguous_count(tasks.len(), ON_WORKTREE_ROW),
        },
    }
}

/// How much of a worktree's candidate list a row carries.
#[derive(Clone, Copy)]
pub(super) enum RowDetail {
    /// The count and `overview_byte_limit`.
    Count,
    /// The worktree path and each candidate's Task ID.
    TaskIds,
    /// The worktree path and each candidate's fields.
    Full,
}

/// The candidate Tasks of one worktree, sent once per worktree and keyed by
/// its server-side identity.
#[derive(Serialize)]
pub(super) struct WorktreeRow<'a> {
    kind: &'static str,
    worktree_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree: Option<&'a Path>,
    tasks: Source<TaskFields<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_ids: Option<Vec<TaskId>>,
}

impl<'a> WorktreeRow<'a> {
    pub(super) fn new(id: FileId, root: &'a Path, tasks: &'a [Task], detail: RowDetail) -> Self {
        let (worktree, list, task_ids) = match detail {
            RowDetail::Count => (None, Source::ambiguous_count(tasks.len(), BYTE_LIMIT), None),
            RowDetail::TaskIds => (
                Some(root),
                Source::ambiguous_count(tasks.len(), BY_TASK_ID),
                Some(tasks.iter().map(|task| task.id).collect()),
            ),
            RowDetail::Full => (
                Some(root),
                Source::candidates(tasks.iter().map(TaskFields::from)),
                None,
            ),
        };
        Self {
            kind: "worktree",
            worktree_id: id.label(),
            worktree,
            tasks: list,
            task_ids,
        }
    }
}
