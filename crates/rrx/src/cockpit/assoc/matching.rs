use super::{
    state::{self, Source},
    worktree::{FileId, GitPoll, Location, WorktreeKey, directory_id},
};
use crate::{
    domain::{GoalId, ProjectId, TaskId},
    runtime::control::{CockpitLocationSource, CockpitPhase, CockpitRepositoryIdentity, Shown},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(in crate::cockpit) struct Project {
    pub id: ProjectId,
    pub base: String,
    pub repository: CockpitRepositoryIdentity,
}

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

#[derive(Default)]
pub(in crate::cockpit) struct Projection {
    pub projects: Vec<Project>,
    pub projects_complete: bool,
    pub tasks: Vec<Task>,
}

pub(super) struct Probe {
    location: Location,
    histories: BTreeMap<ProjectId, Arc<Vec<String>>>,
    project: Source<ProjectId>,
    branch: Option<String>,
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
    pub(super) fn read(cwd: &Path, git: &mut GitPoll<'_>, projection: &Projection) -> Option<Self> {
        let (location, branch) = git.location(cwd)?;
        let mut base_histories = BTreeMap::new();
        let candidates: Vec<_> = projection
            .projects
            .iter()
            .filter(|project| project.repository.common_dir == location.common_dir)
            .collect();
        let bases: BTreeSet<_> = candidates
            .iter()
            .map(|project| project.base.as_str())
            .collect();
        if git.can_run(2 * bases.len()) {
            for base in &bases {
                if let Some(roots) = git.roots(&location, base) {
                    base_histories.insert(*base, Arc::new(roots));
                }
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
        let project = match matches.as_slice() {
            _ if base_histories.len() != bases.len() => Source::unknown("git_history_unavailable"),
            _ if !projection.projects_complete => Source::unknown("projects_incomplete"),
            [_, _, ..] => Source::Ambiguous {
                candidates: matches,
            },
            [id] => Source::inferred(*id, "git_common_dir_and_base_roots"),
            [] => Source::Unregistered {},
        };
        Some(Self {
            location,
            histories,
            project,
            branch,
        })
    }

    pub(super) fn root_id(&self) -> FileId {
        self.location.root_id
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

pub(super) fn resolve_tasks(
    tasks: Vec<Task>,
    roots: &BTreeSet<FileId>,
) -> HashMap<FileId, Arc<Vec<Task>>> {
    if roots.is_empty() {
        return HashMap::new();
    }
    let mut paths = HashMap::new();
    let mut resolved: HashMap<_, Vec<_>> = HashMap::new();
    for task in tasks {
        let root = *paths.entry(task.path.clone()).or_insert_with(|| {
            task.path
                .is_absolute()
                .then(|| directory_id(&task.path))
                .flatten()
        });
        if let Some(root) = root.filter(|root| roots.contains(root)) {
            resolved.entry(root).or_default().push(task);
        }
    }
    resolved
        .into_iter()
        .map(|(id, tasks)| (id, Arc::new(tasks)))
        .collect()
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

pub(super) fn attribute<'a>(
    probe: Option<&'a Probe>,
    tasks: &'a [Task],
    binding: Option<&Binding>,
    worktree_details_fit: bool,
) -> Attribution<'a> {
    let bound_tasks = || {
        tasks.iter().filter(|task| {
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
    Attribution {
        project: match (probe, binding) {
            (Some(_), Some(binding)) => Source::OperatorConfirmed {
                value: binding.project,
            },
            (Some(probe), None) => probe.project.clone(),
            (None, _) => Source::unknown("worktree_probe_unavailable"),
        },
        worktree: probe.map_or(Source::unknown("worktree_probe_unavailable"), |probe| {
            let value = probe.location.root.as_path();
            if binding.is_some() {
                Source::OperatorConfirmed { value }
            } else {
                Source::inferred(value, "git_worktree_root")
            }
        }),
        branch: probe
            .and_then(|probe| probe.branch.as_deref())
            .map_or(Source::unknown("worktree_head_unavailable"), |branch| {
                Source::inferred(branch, "git_symbolic_head")
            }),
        goal: Source::confirmed(binding.and_then(|binding| binding.goal)),
        issue: Source::confirmed(binding.and_then(|binding| binding.issue)),
        task: binding.map_or(Source::unknown("no_verifying_binding"), |_| {
            Source::candidates(bound_tasks().map(|task| task.id))
        }),
        phase: binding.map_or(
            Source::unknown("no_verifying_binding"),
            |_| match Source::candidates(terminal_phase) {
                Source::Runtime { value } if value.value.is_none() => {
                    Source::unknown("projected_phase_unavailable")
                }
                source => source,
            },
        ),
        worktree_task: if worktree_details_fit {
            Source::candidates(tasks.iter().map(TaskFields::from))
        } else {
            Source::unavailable("overview_byte_limit")
        },
    }
}
