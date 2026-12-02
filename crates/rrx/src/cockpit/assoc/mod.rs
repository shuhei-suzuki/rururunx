mod matching;
pub(super) mod state;
#[cfg(test)]
mod tests;
mod worktree;

pub(super) use matching::{BYTE_LIMIT, Project, Projection, Task};

use super::{limits::*, server::TargetToken};
use crate::{
    domain::ProjectId,
    runtime::control::{TerminalBinding, WorktreeKey},
};
use matching::{Attribution, Found, InFlight, RowDetail, Seen, Stat, WorktreeRow, WorktreeTasks};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use worktree::{FileId, GitPoll};

pub(super) const BUSY: &str = "association_busy";
pub(super) const TIMEOUT: &str = "association_timeout";
pub(super) const PROBE_UNAVAILABLE: &str = "worktree_probe_unavailable";
#[cfg(test)]
const TEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Some projected Task rows were not read or were skipped.
const TASKS_INCOMPLETE: &str = "tasks_incomplete";
/// Some projected Task paths were not resolved in this poll.
const TASK_PATHS_INCOMPLETE: &str = "task_paths_incomplete";
const PROJECTION_UNAVAILABLE: &str = "projection_unavailable";

/// The projection an association reads. `epoch` changes exactly when the
/// association input derived from the rrxd snapshot changes.
pub(in crate::cockpit) struct Basis {
    pub epoch: u64,
    pub current: Current,
    pub projection: Arc<Projection>,
}

/// The projection epoch now, and the reason to show for values that came
/// from an older one.
#[derive(Clone, Copy, Debug)]
pub(in crate::cockpit) struct Current {
    pub epoch: Option<u64>,
    pub reason: &'static str,
}

impl Default for Current {
    fn default() -> Self {
        Self {
            epoch: None,
            reason: PROJECTION_UNAVAILABLE,
        }
    }
}

/// One terminal's association, computed in one poll from one projection.
pub(super) struct Observation {
    found: Found,
    /// The projected Tasks of the probed worktree, or why they are not known.
    tasks: Result<Arc<Vec<Task>>, &'static str>,
    /// The projection epoch the association used, or why it had none.
    epoch: Result<u64, &'static str>,
}

impl Observation {
    /// An association of a terminal in `root` with the projected `tasks`,
    /// computed from projection `epoch`, without Git.
    #[cfg(test)]
    pub(in crate::cockpit) fn fixture(root: &Path, tasks: Vec<Task>, epoch: u64) -> Self {
        Self {
            found: Found::Probe(Arc::new(matching::Probe::fixture(root.to_path_buf()))),
            tasks: Ok(Arc::new(tasks)),
            epoch: Ok(epoch),
        }
    }

    fn worktree_tasks(&self) -> WorktreeTasks<'_> {
        match (&self.found, &self.tasks) {
            (Found::Probe(_), Ok(tasks)) => WorktreeTasks::Known(tasks),
            (Found::Probe(_), Err(reason)) | (Found::Missing(reason), _) => {
                WorktreeTasks::Unknown(reason)
            }
            (Found::Outside { .. }, _) => WorktreeTasks::Unknown(matching::OUTSIDE_ROOTS),
        }
    }
}

pub(super) type Observations = HashMap<TargetToken, Observation>;

/// The worktree a binding confirmation shows for one observed terminal: its
/// key, or why the key is unknown together with every working-directory
/// and location observation the classification used, so a move or a
/// worktree replaced at the same path changes the confirmation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
pub(in crate::cockpit) enum BindingWorktree {
    Key(WorktreeKey),
    Unknown {
        unknown: &'static str,
        /// The working directory exactly as the terminal reported it.
        reported_cwd: Option<PathBuf>,
        cwd: Canonical,
        /// The location Git returned for the directory, whether or not the
        /// base history was read afterwards.
        #[serde(serialize_with = "not_returned")]
        git_location: Option<GitLocation>,
    },
}

/// Every identity of a location Git returned: the canonical root, Git
/// directory and common directory, and the root's device and inode.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(in crate::cockpit) struct GitLocation {
    pub common_dir: PathBuf,
    pub git_dir: PathBuf,
    pub worktree_root: PathBuf,
    pub root_dev: u64,
    pub root_ino: u64,
}

impl GitLocation {
    fn of(location: &worktree::Location) -> Self {
        Self {
            common_dir: location.common_dir.clone(),
            git_dir: location.git_dir.clone(),
            worktree_root: location.root.clone(),
            root_dev: location.root_id.0,
            root_ino: location.root_id.1,
        }
    }
}

fn not_returned<S: serde::Serializer>(
    value: &Option<GitLocation>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => serde::Serialize::serialize(value, serializer),
        None => serializer.serialize_str("not_returned"),
    }
}

/// The canonical form of a reported working directory, or why it was not
/// read. Only a directory inside a Registered Project root is resolved, in
/// the classifier's worker and under its in-flight claim.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
pub(in crate::cockpit) enum Canonical {
    Path(PathBuf),
    Unreadable { unreadable: &'static str },
}

/// A reported working directory could not be resolved.
const CWD_UNREADABLE: &str = "cwd_unreadable";
/// The terminal reported no working directory.
pub(super) const CWD_UNAVAILABLE: &str = "working_directory_unavailable";

/// What an adapter has for one terminal.
#[derive(Clone, Copy)]
pub(super) enum Lookup<'a> {
    Observed(&'a Observation),
    Bound(&'a Observation, &'a TerminalBinding),
    Missing(&'static str),
}

impl<'a> Lookup<'a> {
    fn observation(self) -> Option<&'a Observation> {
        match self {
            Self::Observed(observation) | Self::Bound(observation, _) => Some(observation),
            Self::Missing(_) => None,
        }
    }

    pub(super) fn bind(
        self,
        current: &Current,
        binding: &'a TerminalBinding,
    ) -> (Self, &'static str) {
        let Some(observation) = self.observation() else {
            return (self, "worktree_unverified");
        };
        if observation.epoch.ok() != current.epoch || current.epoch.is_none() {
            return (self, current.reason);
        }
        use matching::KeyCheck;
        match &observation.found {
            Found::Probe(probe) => match probe.check(&binding.worktree, binding.project_id) {
                KeyCheck::Same => (Self::Bound(observation, binding), "verified"),
                KeyCheck::Moved => (self, "moved"),
                KeyCheck::Mismatch => (self, "mismatch"),
                KeyCheck::Unverified => (self, "worktree_unverified"),
            },
            _ => (self, "worktree_unverified"),
        }
    }

    pub(super) fn confirmed(self) -> bool {
        matches!(self, Self::Bound(..))
    }

    pub(super) fn worktree_key(self, project: ProjectId) -> Option<WorktreeKey> {
        match &self.observation()?.found {
            Found::Probe(probe) => probe.key(project),
            _ => None,
        }
    }

    pub(super) fn worktree_root(self) -> Option<&'a Path> {
        match &self.observation()?.found {
            Found::Probe(probe) => Some(probe.root()),
            _ => None,
        }
    }

    pub(super) fn of(result: &'a Result<Observations, &'static str>, token: &TargetToken) -> Self {
        match result {
            Ok(observations) => observations
                .get(token)
                .map_or(Self::Missing(PROBE_UNAVAILABLE), Self::Observed),
            Err(reason) => Self::Missing(reason),
        }
    }

    /// The probed worktree and its several candidate Tasks, if this
    /// association is from the current projection.
    fn candidates(self, current: &Current) -> Option<(FileId, &'a Path, &'a [Task])> {
        let observation = self.observation()?;
        let (Found::Probe(probe), Ok(tasks)) = (&observation.found, &observation.tasks) else {
            return None;
        };
        (current.epoch.is_some() && observation.epoch.ok() == current.epoch && tasks.len() > 1)
            .then(|| (probe.root_id(), probe.root(), tasks.as_slice()))
    }

    fn attribution(self, current: &Current) -> Attribution<'a> {
        match self {
            Self::Missing(reason) => matching::attribute(
                Seen::Missing(reason),
                WorktreeTasks::Unknown(reason),
                None,
                None,
            ),
            Self::Observed(observation) | Self::Bound(observation, _) => {
                let stale = match observation.epoch {
                    Err(reason) => Some(reason),
                    Ok(epoch) if current.epoch == Some(epoch) => None,
                    Ok(_) => Some(current.reason),
                };
                matching::attribute(
                    observation.found.seen(),
                    observation.worktree_tasks(),
                    stale,
                    match self {
                        Self::Bound(_, binding) if stale.is_none() => Some(binding),
                        _ => None,
                    },
                )
            }
        }
    }
}

/// A terminal's association reduced to labels, reasons, candidate counts,
/// the worktree identity and the operator-confirmed Project, Goal and Issue.
/// Its size does not depend on paths or candidate lists, so a terminal row
/// reserves it before any detail.
pub(super) fn summary(lookup: Lookup<'_>, current: &Current) -> serde_json::Value {
    serde_json::to_value(lookup.attribution(current).summary()).expect("representable attribution")
}

/// The full association of one terminal, unless it exceeds
/// `COCKPIT_TERMINAL_ASSOC_BYTES`. Candidate Tasks of a worktree are not
/// part of it; they go on the worktree row.
fn detail(lookup: Lookup<'_>, current: &Current) -> Option<serde_json::Value> {
    bounded(&lookup.attribution(current), COCKPIT_TERMINAL_ASSOC_BYTES)
}

/// When a terminal's full association does not fit: its summary with as
/// many of its candidate Task IDs as fit in `COCKPIT_TERMINAL_ASSOC_BYTES`
/// and in `budget` beyond the `reserved` summary. The Phase and the other
/// cut details name `overview_byte_limit`. `None` when no ID fits.
fn task_ids(
    lookup: Lookup<'_>,
    current: &Current,
    reserved: usize,
    budget: &mut usize,
) -> Option<serde_json::Value> {
    let count = lookup.attribution(current).task_count();
    let limit = COCKPIT_TERMINAL_ASSOC_BYTES.min(*budget + reserved);
    let fits = |keep| bounded(&lookup.attribution(current).with_task_ids(keep), limit);
    // Every Task ID has the same width, so what fits is a prefix.
    let (mut low, mut high, mut best) = (0, count, None);
    while low < high {
        let keep = low + (high - low).div_ceil(2);
        match fits(keep) {
            Some(value) => {
                best = Some(value);
                low = keep;
            }
            None => high = keep - 1,
        }
    }
    let value = best?;
    spend(budget, value.to_string().len().saturating_sub(reserved)).then_some(value)
}

fn bounded(value: &impl serde::Serialize, limit: usize) -> Option<serde_json::Value> {
    let mut output = BoundedJson {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut output, value).ok()?;
    Some(serde_json::from_slice(&output.bytes).expect("serialized attribution"))
}

/// Take `bytes` more from `budget`, if they fit.
fn spend(budget: &mut usize, bytes: usize) -> bool {
    match budget.checked_sub(bytes) {
        Some(left) => {
            *budget = left;
            true
        }
        None => false,
    }
}

/// Replace `row` with the same worktree's row at `detail` if that fits in
/// what is left of `budget` plus the bytes `row` already holds.
fn upgrade_row(
    row: &mut serde_json::Value,
    (id, root, tasks): (FileId, &Path, &[Task]),
    detail: RowDetail,
    budget: &mut usize,
) {
    let room = *budget + row.to_string().len();
    if let Some(upgraded) = bounded(&WorktreeRow::new(id, root, tasks, detail), room) {
        *budget = room - upgraded.to_string().len();
        *row = upgraded;
    }
}

/// `row` and its separator, if they fit in `budget`, which they then take.
fn reserve(row: &WorktreeRow<'_>, budget: &mut usize) -> Option<serde_json::Value> {
    let value = bounded(row, budget.checked_sub(1)?)?;
    spend(budget, value.to_string().len() + 1).then_some(value)
}

/// The details that fit after the terminal summaries were reserved: for each
/// lookup, the association that replaces its summary, and one row per
/// worktree with several candidate Tasks, in `worktree_id` order. `budget`
/// is taken in this order:
///
/// 1. one pass over the worktrees, in ascending size of their row with
///    Task IDs (then `worktree_id`): each takes that row if it fits,
///    otherwise its count row if that fits, otherwise none;
/// 2. each terminal's full association, or else its summary with the
///    candidate Task IDs that fit (the cut details name
///    `overview_byte_limit`); a summary already keeps the
///    operator-confirmed Project, Goal and Issue;
/// 3. each row that carries Task IDs, with candidate fields instead.
///
/// In step 1, once a worktree's Task ID list does not fit, no later one
/// fits either (each is at least as large and the room only shrinks), so
/// every count row is taken after every list that fits: a count row never
/// pushes out a list, and neither does a terminal detail or another row's
/// fields. A list is missing only when the smaller lists ahead of it used
/// the room. A terminal whose worktree got no row at all names
/// `overview_byte_limit`, never `listed_on_worktree_row`; that replacement
/// is shorter than the summary it replaces.
pub(super) fn details(
    lookups: &[Lookup<'_>],
    current: &Current,
    budget: &mut usize,
) -> (Vec<Option<serde_json::Value>>, Vec<serde_json::Value>) {
    let mut worktrees = BTreeMap::<FileId, (&Path, &[Task])>::new();
    for (id, root, tasks) in lookups
        .iter()
        .filter_map(|lookup| lookup.candidates(current))
    {
        worktrees.entry(id).or_insert((root, tasks));
    }
    // A list that does not fit the whole budget never fits; it sorts last
    // without being serialized past the budget.
    let mut order: Vec<_> = worktrees
        .into_iter()
        .map(|(id, (root, tasks))| {
            let listed = WorktreeRow::new(id, root, tasks, RowDetail::TaskIds);
            let bytes = budget
                .checked_sub(1)
                .and_then(|room| bounded(&listed, room))
                .map_or(usize::MAX, |row| row.to_string().len());
            (bytes, (id, root, tasks))
        })
        .collect();
    order.sort_unstable_by_key(|(bytes, (id, _, _))| (*bytes, *id));
    let mut rows = Vec::new();
    for (_, worktree) in order {
        let (id, root, tasks) = worktree;
        if let Some(row) = reserve(
            &WorktreeRow::new(id, root, tasks, RowDetail::TaskIds),
            budget,
        ) {
            rows.push((worktree, true, row));
        } else if let Some(row) =
            reserve(&WorktreeRow::new(id, root, tasks, RowDetail::Count), budget)
        {
            rows.push((worktree, false, row));
        }
    }
    rows.sort_unstable_by_key(|((id, _, _), _, _)| *id);
    let listed: BTreeSet<FileId> = rows.iter().map(|((id, _, _), _, _)| *id).collect();
    let mut upgrades = Vec::with_capacity(lookups.len());
    for lookup in lookups {
        let reserved = summary(*lookup, current).to_string().len();
        let upgrade = detail(*lookup, current)
            .filter(|value| spend(budget, value.to_string().len().saturating_sub(reserved)))
            .or_else(|| task_ids(*lookup, current, reserved, budget));
        let upgrade = match lookup.candidates(current) {
            Some((id, _, _)) if !listed.contains(&id) => {
                let mut value = upgrade.unwrap_or_else(|| summary(*lookup, current));
                value["worktree_task"]["reason"] = matching::BYTE_LIMIT.into();
                Some(value)
            }
            _ => upgrade,
        };
        upgrades.push(upgrade);
    }
    for (worktree, _, row) in rows.iter_mut().filter(|row| row.1) {
        upgrade_row(row, *worktree, RowDetail::Full, budget);
    }
    (upgrades, rows.into_iter().map(|(_, _, row)| row).collect())
}

struct BoundedJson {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for BoundedJson {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("attribution exceeds its byte budget"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// State shared by every association worker: no association result, only
/// the paths whose work is still running and the worker count. Each lock is
/// held only to read or update it, never across Git or the filesystem.
struct Shared {
    home: PathBuf,
    git_timeout: Duration,
    in_flight: InFlight,
    stat: Box<Stat>,
    workers: AtomicUsize,
    /// Where the next poll starts in its sorted working directories, so a
    /// spent budget does not always skip the same ones.
    rotation: AtomicUsize,
}

impl Shared {
    /// One poll, computed from scratch: Git, the filesystem and the
    /// projection `projection` of `epoch`, within `COCKPIT_GIT_TIMEOUT` and
    /// `budget` Git invocations.
    fn work(
        &self,
        projection: &Projection,
        epoch: Result<u64, &'static str>,
        targets: Vec<(TargetToken, PathBuf)>,
        budget: usize,
    ) -> Observations {
        let mut paths = BTreeMap::<_, Vec<_>>::new();
        for (token, cwd) in targets {
            paths.entry(cwd).or_default().push(token);
        }
        let mut paths: Vec<_> = paths.into_iter().collect();
        if !paths.is_empty() {
            let start = self.rotation.fetch_add(1, Ordering::Relaxed) % paths.len();
            paths.rotate_left(start);
        }
        let deadline = Instant::now() + self.git_timeout;
        let mut git = GitPoll::new(&self.home, budget, deadline);
        let cwds: Vec<_> = paths.iter().map(|(cwd, _)| cwd.clone()).collect();
        let found = matching::probe(&cwds, projection, &mut git, &self.in_flight);
        let roots: BTreeSet<_> = found
            .iter()
            .filter_map(|found| match found {
                Found::Probe(probe) => Some(probe.root_id()),
                _ => None,
            })
            .collect();
        let (tasks, paths_complete) = matching::resolve_tasks(
            &projection.tasks,
            &roots,
            &*self.stat,
            &self.in_flight,
            git.deadline(),
        );
        let mut observations = HashMap::new();
        for ((_, tokens), found) in paths.into_iter().zip(found) {
            let tasks = match &found {
                _ if !projection.tasks_complete => Err(TASKS_INCOMPLETE),
                _ if !paths_complete => Err(TASK_PATHS_INCOMPLETE),
                Found::Probe(probe) => Ok(tasks
                    .get(&probe.root_id())
                    .map_or_else(Arc::default, Arc::clone)),
                _ => Ok(Arc::default()),
            };
            for token in tokens {
                observations.insert(
                    token,
                    Observation {
                        found: found.clone(),
                        tasks: tasks.clone(),
                        epoch,
                    },
                );
            }
        }
        observations
    }

    /// The canonical form of `cwd`, read only inside a Registered Project
    /// root of `projection` and only while no other work holds `cwd`.
    fn canonical(&self, projection: &Projection, cwd: &Path) -> Canonical {
        if !projection.inside_root(cwd) {
            return Canonical::Unreadable {
                unreadable: matching::OUTSIDE_ROOTS,
            };
        }
        let Some(_claim) = self.in_flight.claim(cwd) else {
            return Canonical::Unreadable { unreadable: BUSY };
        };
        match std::fs::canonicalize(cwd) {
            Ok(path) if path.as_os_str().len() <= COCKPIT_PATH_BYTES => Canonical::Path(path),
            _ => Canonical::Unreadable {
                unreadable: CWD_UNREADABLE,
            },
        }
    }
}

/// Releases a worker slot when the worker ends, however it ends.
struct Slot(Arc<Shared>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.workers.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) struct Classifier {
    shared: Arc<Shared>,
    assoc_timeout: Duration,
}

impl Classifier {
    pub(super) fn new(home: PathBuf) -> Self {
        Self::with_stat(
            home,
            Box::new(worktree::directory_id),
            COCKPIT_GIT_TIMEOUT,
            COCKPIT_ASSOC_TIMEOUT,
        )
    }

    #[cfg(test)]
    pub(super) fn for_test(home: PathBuf) -> Self {
        Self::with_stat(
            home,
            Box::new(worktree::directory_id),
            TEST_TIMEOUT,
            TEST_TIMEOUT,
        )
    }

    /// Probe only the selected Project from the current confirmation read,
    /// in a worker of this classifier: the same in-flight working
    /// directories and worker cap as every terminal poll. The directory
    /// comes from the adapter's fresh observation. `Err` when no worker ran.
    pub(super) async fn binding_key(
        &self,
        project: Project,
        cwd: Option<PathBuf>,
    ) -> Result<BindingWorktree, &'static str> {
        let Some(cwd) = cwd else {
            return Ok(BindingWorktree::Unknown {
                unknown: CWD_UNAVAILABLE,
                reported_cwd: None,
                cwd: Canonical::Unreadable {
                    unreadable: CWD_UNAVAILABLE,
                },
                git_location: None,
            });
        };
        let id = project.id;
        let projection = Projection {
            projects: vec![project],
            projects_complete: true,
            ..Projection::default()
        };
        self.run(move |shared| {
            let token = TargetToken([0; 32]);
            let mut observed = shared.work(
                &projection,
                Ok(0),
                vec![(token, cwd.clone())],
                COCKPIT_GIT_PROBES_PER_POLL,
            );
            // Whatever Git returned stays in the confirmation, read history
            // or not: a worktree replaced at the same path changes its inode.
            let found = observed.remove(&token).map(|observation| observation.found);
            let (unknown, git_location) = match found {
                Some(Found::Probe(probe)) => match probe.key(id) {
                    Some(key) => return BindingWorktree::Key(key),
                    None => (
                        "git_history_unavailable",
                        Some(GitLocation::of(probe.location())),
                    ),
                },
                Some(Found::Outside { location, .. }) => (
                    matching::OUTSIDE_ROOTS,
                    location.as_deref().map(GitLocation::of),
                ),
                Some(Found::Missing(reason)) => (reason, None),
                None => (PROBE_UNAVAILABLE, None),
            };
            BindingWorktree::Unknown {
                unknown,
                cwd: shared.canonical(&projection, &cwd),
                reported_cwd: Some(cwd),
                git_location,
            }
        })
        .await
    }

    /// The same classifier, shared: every caller then draws on one set of
    /// in-flight working directories and one worker cap.
    #[cfg(test)]
    pub(super) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    fn with_stat(
        home: PathBuf,
        stat: Box<Stat>,
        git_timeout: Duration,
        assoc_timeout: Duration,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                home,
                git_timeout,
                in_flight: InFlight::default(),
                stat,
                workers: AtomicUsize::new(0),
                rotation: AtomicUsize::new(0),
            }),
            assoc_timeout,
        }
    }

    /// Classify `targets` in a worker of its own. The caller waits at most
    /// `COCKPIT_ASSOC_TIMEOUT`; a worker that outlives it keeps its slot
    /// until it ends, and its result is dropped. At most
    /// `COCKPIT_ASSOC_WORKERS` run at once.
    pub(super) async fn poll(
        &self,
        basis: impl Future<Output = Option<Basis>>,
        targets: Vec<(TargetToken, PathBuf)>,
    ) -> Result<Observations, &'static str> {
        if targets.is_empty() {
            return Ok(HashMap::new());
        }
        let (epoch, projection) = match basis.await {
            Some(basis) => (Ok(basis.epoch), basis.projection),
            None => (Err(PROJECTION_UNAVAILABLE), Arc::default()),
        };
        self.run(move |shared| {
            shared.work(&projection, epoch, targets, COCKPIT_GIT_PROBES_PER_POLL)
        })
        .await
    }

    /// Run `work` in a worker of its own. The caller waits at most
    /// `COCKPIT_ASSOC_TIMEOUT`; a worker that outlives it keeps its slot
    /// until it ends, and its result is dropped. At most
    /// `COCKPIT_ASSOC_WORKERS` run at once across every caller.
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Shared) -> T + Send + 'static,
    ) -> Result<T, &'static str> {
        if self.shared.workers.fetch_add(1, Ordering::SeqCst) >= COCKPIT_ASSOC_WORKERS {
            self.shared.workers.fetch_sub(1, Ordering::SeqCst);
            return Err(BUSY);
        }
        let slot = Slot(Arc::clone(&self.shared));
        let (send, receive) = tokio::sync::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("rrx-cockpit-association".into())
            .spawn(move || {
                let result = work(&slot.0);
                // A caller that stopped waiting gets nothing.
                let _ = send.send(result);
                drop(slot);
            });
        if spawned.is_err() {
            return Err(BUSY);
        }
        match tokio::time::timeout(self.assoc_timeout, receive).await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(_)) | Err(_) => Err(TIMEOUT),
        }
    }
}
