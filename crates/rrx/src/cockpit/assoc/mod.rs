mod matching;
pub(super) mod state;
#[cfg(test)]
mod tests;
mod worktree;

pub(super) use matching::{Project, Projection, Task};

use super::server::TargetToken;
use matching::{KeyChange, Probe};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    future::Future,
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::Mutex;
use worktree::GitPoll;

#[derive(Clone, Copy)]
pub(super) enum TerminalKind {
    Tmux,
    Ghostty,
}

pub(super) struct Observation {
    probe: Arc<Probe>,
    tasks: Option<Arc<Vec<Task>>>,
    // Kept with the observation for a binding to consume.
    #[allow(dead_code)]
    change: Option<KeyChange>,
}

pub(super) fn browser_attribution(
    observation: Option<&Observation>,
    limit: usize,
) -> serde_json::Value {
    let probe = observation.map(|observation| observation.probe.as_ref());
    let tasks = observation
        .and_then(|observation| observation.tasks.as_deref())
        .map_or(&[][..], Vec::as_slice);
    // Every candidate contains a Task UUID, even before its other fields.
    if !tasks.is_empty() && tasks.len() <= limit / 36 {
        let mut output = BoundedJson {
            bytes: Vec::new(),
            limit,
        };
        if serde_json::to_writer(&mut output, &matching::attribute(probe, tasks, None, true))
            .is_ok()
        {
            return serde_json::from_slice(&output.bytes).expect("serialized attribution");
        }
    }
    serde_json::to_value(matching::attribute(probe, &[], None, tasks.is_empty()))
        .expect("representable attribution")
}

struct BoundedJson {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for BoundedJson {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("attribution exceeds overview budget"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) type Observations = HashMap<TargetToken, Observation>;

#[derive(Default)]
struct Previous {
    // Keys are HMAC pane tokens or private Ghostty seeds. Retain keys only
    // for terminals still observed by their respective adapter.
    keys: HashMap<TargetToken, Arc<Probe>>,
    start: usize,
}

impl Previous {
    fn poll(
        &mut self,
        home: PathBuf,
        projection: Projection,
        targets: Vec<(TargetToken, PathBuf)>,
    ) -> Observations {
        let mut paths = BTreeMap::<_, Vec<_>>::new();
        let current: HashSet<_> = targets.iter().map(|(token, _)| *token).collect();
        self.keys.retain(|token, _| current.contains(token));
        for (token, cwd) in targets {
            paths.entry(cwd).or_default().push(token);
        }
        if paths.is_empty() {
            self.start = 0;
            return HashMap::new();
        }
        // One cwd can name many terminals. Advance the starting point each
        // time so spending the budget cannot always hide the same rows.
        let mut paths: Vec<_> = paths.into_iter().collect();
        let start = self.start % paths.len();
        paths.rotate_left(start);

        let mut git = GitPoll::new(&home);
        let mut successful = Vec::new();
        for (cwd, tokens) in paths {
            if !git.can_run(1) {
                break;
            }
            if let Some(probe) = Probe::read(&cwd, &mut git, &projection) {
                successful.push((tokens, Arc::new(probe)));
            }
        }
        self.start = start + 1;
        let roots = successful
            .iter()
            .map(|(_, probe)| probe.root_id())
            .collect();
        let tasks = matching::resolve_tasks(projection.tasks, &roots);
        let mut observations = HashMap::new();
        for (tokens, probe) in successful {
            let tasks = tasks.get(&probe.root_id());
            for token in tokens {
                let prior = self.keys.insert(token, Arc::clone(&probe));
                let change = prior.and_then(|previous| probe.compare(&previous));
                observations.insert(
                    token,
                    Observation {
                        probe: Arc::clone(&probe),
                        tasks: tasks.cloned(),
                        change,
                    },
                );
            }
        }
        observations
    }
}

pub(super) struct Classifier {
    home: PathBuf,
    // A busy poll has a single blocking worker, including across adapters.
    previous: Arc<Mutex<[Previous; 2]>>,
}

impl Classifier {
    pub(super) fn new(home: PathBuf) -> Self {
        Self {
            home,
            previous: Arc::default(),
        }
    }

    pub(super) async fn poll(
        &self,
        kind: TerminalKind,
        projection: impl Future<Output = Projection>,
        targets: Vec<(TargetToken, PathBuf)>,
    ) -> Observations {
        let Ok(mut previous) = self.previous.clone().try_lock_owned() else {
            return HashMap::new();
        };
        let projection = projection.await;
        let home = self.home.clone();
        tokio::task::spawn_blocking(move || {
            let previous = &mut previous[match kind {
                TerminalKind::Tmux => 0,
                TerminalKind::Ghostty => 1,
            }];
            previous.poll(home, projection, targets)
        })
        .await
        .unwrap_or_default()
    }
}
