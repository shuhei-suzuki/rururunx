mod matching;
pub(super) mod state;
#[cfg(test)]
mod tests;
mod worktree;

pub(super) use matching::{Project, Projection, Task};

use super::{limits::*, server::TargetToken};
use matching::{
    Attribution, KeyChange, Pending, Probe, RootCache, Session, Stat, WorktreeRow, WorktreeTasks,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};
use worktree::{FileId, GitPoll};

pub(super) const BUSY: &str = "association_busy";
pub(super) const TIMEOUT: &str = "association_timeout";
pub(super) const PROBE_UNAVAILABLE: &str = "worktree_probe_unavailable";
const TASKS_INCOMPLETE: &str = "task_paths_incomplete";
const PROJECTION_UNAVAILABLE: &str = "projection_unavailable";

#[derive(Clone, Copy)]
pub(super) enum TerminalKind {
    Tmux,
    Ghostty,
}

impl TerminalKind {
    const fn index(self) -> usize {
        match self {
            Self::Tmux => 0,
            Self::Ghostty => 1,
        }
    }
}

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

pub(super) struct Observation {
    probe: Arc<Probe>,
    tasks: Option<Arc<Vec<Task>>>,
    tasks_complete: bool,
    /// The projection epoch the association used, or why it had none.
    epoch: Result<u64, &'static str>,
    // Kept with the observation for a binding to consume.
    #[allow(dead_code)]
    change: Option<KeyChange>,
}

impl Observation {
    /// An association of a terminal in `root` with the projected `tasks`,
    /// computed from projection `epoch`, without Git.
    #[cfg(test)]
    pub(in crate::cockpit) fn fixture(root: &Path, tasks: Vec<Task>, epoch: u64) -> Self {
        Self {
            probe: Arc::new(Probe::fixture(root.to_path_buf())),
            tasks: Some(Arc::new(tasks)),
            tasks_complete: true,
            epoch: Ok(epoch),
            change: None,
        }
    }
}

pub(super) type Observations = HashMap<TargetToken, Observation>;

/// What an adapter has for one terminal.
#[derive(Clone, Copy)]
pub(super) enum Lookup<'a> {
    Observed(&'a Observation),
    Missing(&'static str),
}

impl<'a> Lookup<'a> {
    pub(super) fn of(result: &'a Result<Observations, &'static str>, token: &TargetToken) -> Self {
        match result {
            Ok(observations) => observations
                .get(token)
                .map_or(Self::Missing(PROBE_UNAVAILABLE), Self::Observed),
            Err(reason) => Self::Missing(reason),
        }
    }

    fn fresh(self, current: &Current) -> Option<&'a Observation> {
        match self {
            Self::Observed(observation) => (observation.epoch.ok().is_some()
                && observation.epoch.ok() == current.epoch)
                .then_some(observation),
            Self::Missing(_) => None,
        }
    }

    fn attribution(self, current: &Current) -> Attribution<'a> {
        match self {
            Self::Missing(reason) => {
                matching::attribute(None, reason, WorktreeTasks::Unknown(reason), None, None)
            }
            Self::Observed(observation) => {
                let stale = match observation.epoch {
                    Err(reason) => Some(reason),
                    Ok(epoch) if current.epoch == Some(epoch) => None,
                    Ok(_) => Some(current.reason),
                };
                let tasks = if observation.tasks_complete {
                    WorktreeTasks::Known(
                        observation.tasks.as_deref().map_or(&[][..], Vec::as_slice),
                    )
                } else {
                    WorktreeTasks::Unknown(TASKS_INCOMPLETE)
                };
                matching::attribute(
                    Some(observation.probe.as_ref()),
                    PROBE_UNAVAILABLE,
                    tasks,
                    stale,
                    None,
                )
            }
        }
    }
}

/// A terminal's association reduced to labels, reasons and candidate
/// counts. Its size does not depend on paths or candidate lists, so a
/// terminal row reserves it before any detail.
pub(super) fn summary(lookup: Lookup<'_>, current: &Current) -> serde_json::Value {
    serde_json::to_value(lookup.attribution(current).summary()).expect("representable attribution")
}

/// The full association of one terminal, unless it exceeds
/// `COCKPIT_TERMINAL_ASSOC_BYTES`. Candidate Tasks of a worktree are not
/// part of it; they go on the worktree row.
fn detail(lookup: Lookup<'_>, current: &Current) -> Option<serde_json::Value> {
    bounded(&lookup.attribution(current), COCKPIT_TERMINAL_ASSOC_BYTES)
}

fn bounded(value: &impl serde::Serialize, limit: usize) -> Option<serde_json::Value> {
    let mut output = BoundedJson {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut output, value).ok()?;
    Some(serde_json::from_slice(&output.bytes).expect("serialized attribution"))
}

/// The details that fit after the summaries were reserved: for each lookup,
/// the full association that replaces its summary, and then one row per
/// worktree with several candidate Tasks. Every byte added is taken from
/// `budget`. A worktree row that cannot list its candidates keeps their
/// count and `overview_byte_limit`.
pub(super) fn details(
    lookups: &[Lookup<'_>],
    current: &Current,
    budget: &mut usize,
) -> (Vec<Option<serde_json::Value>>, Vec<serde_json::Value>) {
    let mut upgrades = Vec::with_capacity(lookups.len());
    for lookup in lookups {
        let reserved = summary(*lookup, current).to_string().len();
        let upgrade = detail(*lookup, current).filter(|value| {
            let extra = value.to_string().len().saturating_sub(reserved);
            match budget.checked_sub(extra) {
                Some(left) => {
                    *budget = left;
                    true
                }
                None => false,
            }
        });
        upgrades.push(upgrade);
    }
    let mut worktrees = BTreeMap::<&Path, &[Task]>::new();
    for observation in lookups.iter().filter_map(|lookup| lookup.fresh(current)) {
        let tasks = observation.tasks.as_deref().map_or(&[][..], Vec::as_slice);
        if observation.tasks_complete && tasks.len() > 1 {
            worktrees.insert(observation.probe.root(), tasks);
        }
    }
    let mut rows = Vec::new();
    for (root, tasks) in worktrees {
        // The row itself and its separator stay within the budget.
        let room = budget.saturating_sub(1);
        let row = bounded(&WorktreeRow::new(root, tasks, true), room)
            .or_else(|| bounded(&WorktreeRow::new(root, tasks, false), room));
        if let Some(row) = row {
            *budget -= row.to_string().len() + 1;
            rows.push(row);
        }
    }
    (upgrades, rows)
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

/// The comparison state of one adapter's terminals. Keys are HMAC pane
/// tokens or private Ghostty seeds.
#[derive(Default)]
struct Previous {
    /// The last verified probe of each terminal and the poll that last
    /// listed it. A failed, partial or missing observation keeps it.
    kept: HashMap<TargetToken, (Arc<Probe>, u64)>,
    polls: u64,
    start: usize,
}

/// The Git and filesystem results of one poll, before comparison.
struct Raw {
    targets: Vec<TargetToken>,
    probes: Vec<(Vec<TargetToken>, Arc<Probe>)>,
    tasks: HashMap<FileId, Arc<Vec<Task>>>,
    tasks_complete: bool,
}

/// State shared by every association worker. Each lock is held only to read
/// or update it, never across Git or the filesystem.
struct Shared {
    home: PathBuf,
    roots: RootCache,
    pending: Pending,
    stat: Box<Stat>,
    workers: AtomicUsize,
    kinds: [Mutex<Previous>; 2],
}

impl Shared {
    fn start(&self, kind: TerminalKind) -> usize {
        let mut previous = self.kinds[kind.index()]
            .lock()
            .expect("association state mutex");
        previous.start = previous.start.wrapping_add(1);
        previous.start
    }

    /// The blocking part of a poll: Git and the stats of projected Task
    /// paths, within `COCKPIT_GIT_TIMEOUT` and the invocation budget.
    fn work(
        &self,
        projection: &Projection,
        targets: Vec<(TargetToken, PathBuf)>,
        start: usize,
        budget: usize,
    ) -> Raw {
        let listed = targets.iter().map(|(token, _)| *token).collect();
        let mut paths = BTreeMap::<_, Vec<_>>::new();
        for (token, cwd) in targets {
            paths.entry(cwd).or_default().push(token);
        }
        let mut paths: Vec<_> = paths.into_iter().collect();
        if !paths.is_empty() {
            // One cwd can name many terminals. Advance the starting point
            // each time so spending the budget cannot always hide the same rows.
            let start = start % paths.len();
            paths.rotate_left(start);
        }
        let deadline = Instant::now() + COCKPIT_GIT_TIMEOUT;
        let mut session = Session::new(GitPoll::new(&self.home, budget, deadline), &self.roots);
        let mut probes = Vec::new();
        for (cwd, tokens) in paths {
            if !session.git.can_run(1) {
                break;
            }
            if let Some(probe) = Probe::read(&cwd, &mut session, projection) {
                probes.push((tokens, Arc::new(probe)));
            }
        }
        let roots: BTreeSet<_> = probes.iter().map(|(_, probe)| probe.root_id()).collect();
        let (tasks, tasks_complete) = matching::resolve_tasks(
            &projection.tasks,
            &roots,
            &*self.stat,
            &self.pending,
            session.git.deadline(),
        );
        Raw {
            targets: listed,
            probes,
            tasks,
            tasks_complete,
        }
    }

    /// Compare each verified probe with the terminal's kept one and keep it.
    fn merge(
        &self,
        kind: TerminalKind,
        raw: Raw,
        epoch: Result<u64, &'static str>,
    ) -> Observations {
        let mut previous = self.kinds[kind.index()]
            .lock()
            .expect("association state mutex");
        previous.polls += 1;
        let poll = previous.polls;
        for token in &raw.targets {
            if let Some((_, seen)) = previous.kept.get_mut(token) {
                *seen = poll;
            }
        }
        let mut observations = HashMap::new();
        for (tokens, probe) in raw.probes {
            let tasks = raw.tasks.get(&probe.root_id());
            for token in tokens {
                let change = if probe.verified() {
                    let prior = previous.kept.insert(token, (Arc::clone(&probe), poll));
                    prior.and_then(|(old, _)| probe.compare(&old))
                } else {
                    None
                };
                observations.insert(
                    token,
                    Observation {
                        probe: Arc::clone(&probe),
                        tasks: tasks.cloned(),
                        tasks_complete: raw.tasks_complete,
                        epoch,
                        change,
                    },
                );
            }
        }
        if previous.kept.len() > COCKPIT_ASSOC_KEPT {
            let mut seen: Vec<_> = previous
                .kept
                .iter()
                .map(|(token, (_, at))| (*at, *token))
                .collect();
            seen.sort_unstable_by_key(|(at, _)| *at);
            let excess = previous.kept.len() - COCKPIT_ASSOC_KEPT;
            for (_, token) in seen.into_iter().take(excess) {
                previous.kept.remove(&token);
            }
        }
        observations
    }

    /// One poll on the calling thread, with Git budget `budget`.
    #[cfg(test)]
    fn poll_now(
        &self,
        kind: TerminalKind,
        basis: &Basis,
        targets: Vec<(TargetToken, PathBuf)>,
        budget: usize,
    ) -> Observations {
        let raw = self.work(&basis.projection, targets, self.start(kind), budget);
        self.merge(kind, raw, Ok(basis.epoch))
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
}

impl Classifier {
    pub(super) fn new(home: PathBuf) -> Self {
        Self::with_stat(home, Box::new(worktree::directory_id))
    }

    fn with_stat(home: PathBuf, stat: Box<Stat>) -> Self {
        Self {
            shared: Arc::new(Shared {
                home,
                roots: RootCache::default(),
                pending: Pending::default(),
                stat,
                workers: AtomicUsize::new(0),
                kinds: Default::default(),
            }),
        }
    }

    /// Classify `targets` in a worker of its own. The caller waits at most
    /// `COCKPIT_ASSOC_TIMEOUT`; a worker that outlives it keeps its slot
    /// until it ends, and its result is dropped. At most
    /// `COCKPIT_ASSOC_WORKERS` run at once, so a poll of either adapter
    /// proceeds while another poll is stuck.
    pub(super) async fn poll(
        &self,
        kind: TerminalKind,
        basis: impl Future<Output = Option<Basis>>,
        targets: Vec<(TargetToken, PathBuf)>,
    ) -> Result<Observations, &'static str> {
        if targets.is_empty() {
            return Ok(HashMap::new());
        }
        let basis = basis.await;
        let (epoch, projection) = match basis {
            Some(basis) => (Ok(basis.epoch), basis.projection),
            None => (Err(PROJECTION_UNAVAILABLE), Arc::default()),
        };
        if self.shared.workers.fetch_add(1, Ordering::SeqCst) >= COCKPIT_ASSOC_WORKERS {
            self.shared.workers.fetch_sub(1, Ordering::SeqCst);
            return Err(BUSY);
        }
        let slot = Slot(Arc::clone(&self.shared));
        let start = self.shared.start(kind);
        let (send, receive) = tokio::sync::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("rrx-cockpit-association".into())
            .spawn(move || {
                let shared = Arc::clone(&slot.0);
                let raw = shared.work(&projection, targets, start, COCKPIT_GIT_PROBES_PER_POLL);
                // A caller that stopped waiting gets nothing, and the late
                // result does not replace a terminal's kept key.
                if !send.is_closed() {
                    let _ = send.send(shared.merge(kind, raw, epoch));
                }
                drop(slot);
            });
        if spawned.is_err() {
            return Err(BUSY);
        }
        match tokio::time::timeout(COCKPIT_ASSOC_TIMEOUT, receive).await {
            Ok(Ok(observations)) => Ok(observations),
            Ok(Err(_)) | Err(_) => Err(TIMEOUT),
        }
    }
}
