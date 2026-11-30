use super::{
    state::{self, Source},
    worktree::{FileId, GitPoll, Location, Refs, WorktreeKey},
};
use crate::{
    cockpit::limits::{COCKPIT_ASSOC_STATS, COCKPIT_ROOT_CACHE},
    domain::{GoalId, ProjectId, TaskId},
    runtime::control::{CockpitLocationSource, CockpitPhase, CockpitRepositoryIdentity, Shown},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque, hash_map::Entry},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::cockpit) struct Project {
    pub id: ProjectId,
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
}

/// Root-commit sets by `(common_dir, base OID)`, for the server's lifetime
/// and at most `COCKPIT_ROOT_CACHE` entries. The lock is held only to look
/// up or insert, never across Git or the filesystem.
#[derive(Default)]
pub(super) struct RootCache(Mutex<RootEntries>);

#[derive(Default)]
struct RootEntries {
    sets: HashMap<(PathBuf, String), Arc<Vec<String>>>,
    order: VecDeque<(PathBuf, String)>,
}

impl RootCache {
    fn get(&self, common_dir: &Path, oid: &str) -> Option<Arc<Vec<String>>> {
        let entries = self.0.lock().expect("root cache mutex");
        entries
            .sets
            .get(&(common_dir.to_path_buf(), oid.to_owned()))
            .cloned()
    }

    fn insert(&self, common_dir: &Path, oid: &str, roots: Arc<Vec<String>>) {
        let mut entries = self.0.lock().expect("root cache mutex");
        let key = (common_dir.to_path_buf(), oid.to_owned());
        if entries.sets.insert(key.clone(), roots).is_none() {
            entries.order.push_back(key);
        }
        while entries.order.len() > COCKPIT_ROOT_CACHE {
            if let Some(oldest) = entries.order.pop_front() {
                entries.sets.remove(&oldest);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.0.lock().expect("root cache mutex").sets.len()
    }
}

/// The Git work of one poll: its invocation budget and deadline, the shared
/// root cache, and the ref listing of each common directory read so far.
pub(super) struct Session<'a> {
    pub git: GitPoll<'a>,
    roots: &'a RootCache,
    refs: HashMap<PathBuf, Option<Arc<Refs>>>,
}

impl<'a> Session<'a> {
    pub(super) fn new(git: GitPoll<'a>, roots: &'a RootCache) -> Self {
        Self {
            git,
            roots,
            refs: HashMap::new(),
        }
    }

    fn refs(&mut self, location: &Location, bases: &BTreeSet<&str>) -> Option<Arc<Refs>> {
        if let Some(refs) = self.refs.get(&location.common_dir) {
            return refs.clone();
        }
        let refs = self.git.refs(location, bases).map(Arc::new);
        self.refs.insert(location.common_dir.clone(), refs.clone());
        refs
    }

    fn history(&mut self, location: &Location, oid: &str) -> Option<Arc<Vec<String>>> {
        if let Some(roots) = self.roots.get(&location.common_dir, oid) {
            return Some(roots);
        }
        let roots = Arc::new(self.git.roots(location, oid)?);
        self.roots
            .insert(&location.common_dir, oid, Arc::clone(&roots));
        Some(roots)
    }
}

pub(super) struct Probe {
    location: Location,
    histories: BTreeMap<ProjectId, Arc<Vec<String>>>,
    project: Source<ProjectId>,
    branch: Option<String>,
    /// Every candidate base history was read: the key can be compared.
    verified: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyChange {
    Moved,
    Mismatch,
}

impl WorktreeKey<'_> {
    fn matches(&self, repository: &CockpitRepositoryIdentity) -> bool {
        self.location.common_dir == repository.common_dir
            && self.base_root_commits == repository.base_root_commits.as_slice()
    }
}

impl Probe {
    pub(super) fn read(
        cwd: &Path,
        session: &mut Session<'_>,
        projection: &Projection,
    ) -> Option<Self> {
        let location = session.git.location(cwd)?;
        let candidates: Vec<_> = projection
            .projects
            .iter()
            .filter(|project| project.repository.common_dir == location.common_dir)
            .collect();
        let bases: BTreeSet<_> = candidates
            .iter()
            .map(|project| project.base.as_str())
            .collect();
        let refs = session.refs(&location, &bases);
        let branch = refs.as_ref().and_then(|refs| refs.branch(&location.root));
        let mut base_histories = BTreeMap::new();
        for base in &bases {
            let Some(oid) = refs.as_ref().and_then(|refs| refs.bases.get(*base)) else {
                continue;
            };
            if let Some(roots) = session.history(&location, oid) {
                base_histories.insert(*base, roots);
            }
        }
        let mut histories = BTreeMap::new();
        let mut matches = Vec::new();
        for project in candidates {
            if let Some(roots) = base_histories.get(project.base.as_str()) {
                let key = WorktreeKey {
                    location: &location,
                    base_root_commits: roots.as_slice(),
                };
                if key.matches(&project.repository) {
                    matches.push(project.id);
                }
                histories.insert(project.id, Arc::clone(roots));
            }
        }
        let verified = base_histories.len() == bases.len();
        let project = match matches.as_slice() {
            _ if !verified => Source::unknown("git_history_unavailable"),
            _ if !projection.projects_complete => Source::unknown("projects_incomplete"),
            [_, _, ..] => Source::ambiguous(matches),
            [id] => Source::inferred(*id, "git_common_dir_and_base_roots"),
            [] => Source::Unregistered {},
        };
        Some(Self {
            location,
            histories,
            project,
            branch,
            verified,
        })
    }

    /// A verified, unregistered probe of `root` without Git.
    #[cfg(test)]
    pub(super) fn fixture(root: PathBuf) -> Self {
        Self {
            location: Location {
                common_dir: root.join(".git"),
                git_dir: root.join(".git"),
                root_id: super::worktree::directory_id(Path::new("/")).expect("root directory"),
                root,
            },
            histories: BTreeMap::new(),
            project: Source::Unregistered {},
            branch: None,
            verified: true,
        }
    }

    pub(super) fn root_id(&self) -> FileId {
        self.location.root_id
    }

    pub(super) fn root(&self) -> &Path {
        &self.location.root
    }

    pub(super) fn verified(&self) -> bool {
        self.verified
    }

    pub(super) fn compare(&self, previous: &Self) -> Option<KeyChange> {
        if self.location.common_dir != previous.location.common_dir
            || self.histories.iter().any(|(project, roots)| {
                previous
                    .histories
                    .get(project)
                    .is_some_and(|old| old != roots)
            })
        {
            Some(KeyChange::Mismatch)
        } else if self.location.git_dir != previous.location.git_dir
            || self.location.root != previous.location.root
            || self.location.root_id != previous.location.root_id
        {
            Some(KeyChange::Moved)
        } else {
            None
        }
    }
}

/// Paths whose stat has started and not returned, across all workers. A
/// later poll skips them instead of waiting on the same path.
#[derive(Default)]
pub(super) struct Pending(Mutex<HashSet<PathBuf>>);

pub(super) type Stat = dyn Fn(&Path) -> Option<FileId> + Send + Sync;

/// The projected Tasks of each observed root, and whether every distinct
/// projected path was resolved. A path that was skipped, not stat'ed before
/// the deadline or beyond `COCKPIT_ASSOC_STATS` makes the result incomplete.
pub(super) fn resolve_tasks(
    tasks: &[Task],
    roots: &BTreeSet<FileId>,
    stat: &Stat,
    pending: &Pending,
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
                } else if pending
                    .0
                    .lock()
                    .expect("pending stat mutex")
                    .insert(task.path.clone())
                {
                    let root = stat(&task.path);
                    pending
                        .0
                        .lock()
                        .expect("pending stat mutex")
                        .remove(&task.path);
                    root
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

// The caller may supply a verifying binding. The cockpit currently always
// passes None. These values do not come from projected Tasks or from Git.
pub(super) struct Binding {
    project: ProjectId,
    goal: Option<GoalId>,
    issue: Option<u64>,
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
pub(super) const BYTE_LIMIT: &str = "overview_byte_limit";

/// The worktree's projected Tasks as an association can use them.
#[derive(Clone, Copy)]
pub(super) enum WorktreeTasks<'a> {
    Known(&'a [Task]),
    Unknown(&'static str),
}

#[derive(Serialize)]
struct PhaseCandidate<'a> {
    task: TaskId,
    value: Option<&'a CockpitPhase>,
}

#[derive(Serialize)]
pub(in crate::cockpit) struct Attribution<'a> {
    project: Source<ProjectId>,
    worktree: Source<&'a Path>,
    branch: Source<&'a str>,
    goal: Source<GoalId>,
    issue: Source<u64>,
    task: Source<TaskId>,
    phase: Source<PhaseCandidate<'a>>,
    worktree_task: Source<TaskFields<'a>>,
}

impl Attribution<'_> {
    /// Every field reduced to its label, reason and candidate count.
    pub(super) fn summary(self) -> Self {
        Self {
            project: self.project.summary(BYTE_LIMIT),
            worktree: self.worktree.summary(BYTE_LIMIT),
            branch: self.branch.summary(BYTE_LIMIT),
            goal: self.goal.summary(BYTE_LIMIT),
            issue: self.issue.summary(BYTE_LIMIT),
            task: self.task.summary(BYTE_LIMIT),
            phase: self.phase.summary(BYTE_LIMIT),
            worktree_task: self.worktree_task.summary(BYTE_LIMIT),
        }
    }
}

/// `probe` is `None` with the reason `missing`. `stale` names why the
/// projection that the association used is no longer current: then no value
/// that came from it is shown.
pub(super) fn attribute<'a>(
    probe: Option<&'a Probe>,
    missing: &'static str,
    tasks: WorktreeTasks<'a>,
    stale: Option<&'static str>,
    binding: Option<&Binding>,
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
                binding.project == task.project && binding.goal == Some(task.goal)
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
    Attribution {
        project: match (probe, binding, stale) {
            (None, _, _) => Source::unknown(missing),
            (Some(_), _, Some(reason)) => Source::unknown(reason),
            (Some(_), Some(binding), None) => Source::OperatorConfirmed {
                value: binding.project,
            },
            (Some(probe), None, None) => probe.project.clone(),
        },
        worktree: probe.map_or(Source::unknown(missing), |probe| {
            let value = probe.location.root.as_path();
            if binding.is_some() {
                Source::OperatorConfirmed { value }
            } else {
                Source::inferred(value, "git_worktree_root")
            }
        }),
        branch: match probe {
            None => Source::unknown(missing),
            Some(probe) => probe
                .branch
                .as_deref()
                .map_or(Source::unknown("worktree_head_unavailable"), |branch| {
                    Source::inferred(branch, "git_symbolic_head")
                }),
        },
        goal: Source::confirmed(binding.and_then(|binding| binding.goal)),
        issue: Source::confirmed(binding.and_then(|binding| binding.issue)),
        task: binding.map_or(Source::unknown(unbound), |_| {
            Source::candidates(bound_tasks().map(|task| task.id))
        }),
        phase: binding.map_or(Source::unknown(unbound), |_| {
            match Source::candidates(terminal_phase) {
                Source::Runtime { value } if value.value.is_none() => {
                    Source::unknown("projected_phase_unavailable")
                }
                source => source,
            }
        }),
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

/// The candidate Tasks of one worktree, sent once per worktree.
#[derive(Serialize)]
pub(super) struct WorktreeRow<'a> {
    kind: &'static str,
    worktree: &'a Path,
    tasks: Source<TaskFields<'a>>,
}

impl<'a> WorktreeRow<'a> {
    pub(super) fn new(root: &'a Path, tasks: &'a [Task], listed: bool) -> Self {
        Self {
            kind: "worktree",
            worktree: root,
            tasks: if listed {
                Source::candidates(tasks.iter().map(TaskFields::from))
            } else {
                Source::ambiguous_count(tasks.len(), BYTE_LIMIT)
            },
        }
    }
}
