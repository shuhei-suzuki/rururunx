//! Confirmed association metadata over the private cockpit socket.
use super::{
    assoc::{self, Classifier, Current, Lookup},
    limits::*,
    projection::{Discovery, RrxdTransport, Transport},
    server::State,
};
use crate::{
    cli::transport::ServiceIdentity,
    domain::{BindingId, GoalId, ProjectId, ProjectState},
    runtime::control::{
        CockpitCursor, CockpitProjectRow, ControlAction, ControlResponse, Shown, TerminalBinding,
        TerminalBindingExpected, TerminalBindingGoal, TerminalBindingState, TerminalBindingTarget,
        WorktreeKey,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet, hash_map::Entry},
    ops::ControlFlow,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::{
    task,
    time::{self, Instant},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, &'static str>;

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const READ_FAILED: &str = "binding_read_unavailable";
const CHANGED: &str = "changed_while_confirming";

fn random_code() -> Option<String> {
    let mut bits = [0u8; 8];
    getrandom::fill(&mut bits[3..]).ok()?;
    let bits = u64::from_be_bytes(bits);
    Some(
        (0..8)
            .rev()
            .map(|i| char::from(BASE32[((bits >> (5 * i)) & 31) as usize]))
            .collect(),
    )
}

#[derive(Default)]
pub(super) struct Candidates {
    entries: Mutex<CandidateEntries>,
}

#[derive(Default)]
struct CandidateEntries {
    live: HashMap<String, Candidate>,
    by_target: HashMap<String, String>,
    issued: HashSet<String>,
}

struct Candidate {
    target: TerminalBindingTarget,
    key: String,
    expires: Instant,
}

impl Candidates {
    pub(super) fn issue(&self, target: TerminalBindingTarget) -> Option<String> {
        let key = target.target_key().ok()?;
        self.entries.lock().expect("candidate mutex").issue(
            target,
            key,
            Instant::now(),
            random_code,
        )
    }

    fn resolve(&self, code: &str, now: Instant) -> Option<TerminalBindingTarget> {
        let entries = self.entries.lock().expect("candidate mutex");
        let candidate = entries.live.get(code)?;
        (now < candidate.expires).then(|| candidate.target.clone())
    }
}

impl CandidateEntries {
    fn issue(
        &mut self,
        target: TerminalBindingTarget,
        key: String,
        now: Instant,
        mut random: impl FnMut() -> Option<String>,
    ) -> Option<String> {
        self.live.retain(|_, candidate| {
            if now < candidate.expires {
                true
            } else {
                self.by_target.remove(&candidate.key);
                false
            }
        });
        if let Some(code) = self.by_target.get(&key) {
            return Some(code.clone());
        }
        if self.live.len() >= COCKPIT_CANDIDATES
            || self.issued.len() >= COCKPIT_ISSUED_CANDIDATE_CODES
        {
            return None;
        }
        for _ in 0..8 {
            let code = random()?;
            if self.issued.insert(code.clone()) {
                self.by_target.insert(key.clone(), code.clone());
                self.live.insert(
                    code.clone(),
                    Candidate {
                        target,
                        key,
                        expires: now + CANDIDATE_CODE_TTL,
                    },
                );
                return Some(code);
            }
        }
        None
    }
}

#[derive(Default)]
pub(super) struct Display {
    published: Mutex<(u64, Arc<DisplayIndex>)>,
}

#[derive(Default)]
pub(super) struct DisplayIndex {
    by_key: BTreeMap<String, TerminalBinding>,
    by_slot: HashMap<Slot, Option<String>>,
}

// A reused display slot may show a stale record, never a verifying one.
#[derive(PartialEq, Eq, Hash)]
enum Slot {
    Tmux(String, String),
    Ghostty(String),
}

impl From<&TerminalBindingTarget> for Slot {
    fn from(target: &TerminalBindingTarget) -> Self {
        match target {
            TerminalBindingTarget::Tmux {
                generation,
                pane_id,
                ..
            } => Self::Tmux(generation.socket_path.clone(), pane_id.clone()),
            TerminalBindingTarget::Ghostty { terminal_id, .. } => {
                Self::Ghostty(terminal_id.clone())
            }
        }
    }
}

impl Display {
    pub(super) fn snapshot(&self) -> Arc<DisplayIndex> {
        Arc::clone(&self.published.lock().expect("binding display mutex").1)
    }

    fn begin(&self) -> u64 {
        self.published.lock().expect("binding display mutex").0
    }

    fn publish(&self, generation: u64, index: DisplayIndex) {
        let mut published = self.published.lock().expect("binding display mutex");
        if generation == published.0 {
            published.1 = Arc::new(index);
        }
    }

    fn invalidate(&self) {
        let mut published = self.published.lock().expect("binding display mutex");
        published.0 += 1;
        published.1 = Arc::default();
    }
}

impl DisplayIndex {
    pub(super) fn insert(&mut self, binding: TerminalBinding) -> Result<()> {
        if binding.state != TerminalBindingState::Live {
            return Ok(());
        }
        let key = binding.target.target_key().map_err(|_| READ_FAILED)?;
        match self.by_slot.entry(Slot::from(&binding.target)) {
            Entry::Occupied(mut entries) => {
                entries.insert(None);
            }
            Entry::Vacant(entry) => {
                entry.insert(Some(key.clone()));
            }
        }
        self.by_key.insert(key, binding);
        Ok(())
    }

    pub(super) fn associate<'a>(
        &'a self,
        target: &TerminalBindingTarget,
        fresh: bool,
        lookup: Lookup<'a>,
        current: &Current,
    ) -> (Lookup<'a>, Option<(BindingId, Value)>) {
        let Ok(key) = target.target_key() else {
            return (lookup, None);
        };
        let (binding, exact) = if let Some(binding) = self.by_key.get(&key) {
            (binding, true)
        } else if let Some(binding) = self
            .by_slot
            .get(&Slot::from(target))
            .and_then(Option::as_ref)
            .and_then(|key| self.by_key.get(key))
        {
            (binding, false)
        } else {
            return (lookup, None);
        };
        let (lookup, reason) = match (fresh, exact) {
            (false, _) => (lookup, "target_unverified"),
            (true, false) => (lookup, "target_changed"),
            (true, true) => lookup.bind(current, binding),
        };
        let view = if lookup.confirmed() {
            json!({ "id": binding.id, "version": binding.version.to_string(), "state": "operator_confirmed" })
        } else {
            stale_view(
                binding,
                reason,
                if !fresh {
                    "unverified"
                } else if exact {
                    "same"
                } else {
                    "changed"
                },
                lookup,
            )
        };
        (lookup, Some((binding.id, view)))
    }

    pub(super) fn unobserved<'a>(
        &'a self,
        seen: &'a HashSet<BindingId>,
        tmux: bool,
    ) -> impl Iterator<Item = Value> + 'a {
        self.by_key
            .values()
            .filter(move |binding| {
                matches!(binding.target, TerminalBindingTarget::Tmux { .. }) == tmux
                    && !seen.contains(&binding.id)
            })
            .map(|binding| {
                stale_view(
                    binding,
                    "target_not_observed",
                    "not_observed",
                    Lookup::Missing("target_not_observed"),
                )
            })
    }

    pub(super) fn stale_ghostty(&self, seen: &HashSet<BindingId>, mut budget: usize) -> Vec<Value> {
        self.unobserved(seen, false)
            .take_while(|view| {
                let Some(left) = budget.checked_sub(view.to_string().len() + 1) else {
                    return false;
                };
                budget = left;
                true
            })
            .collect()
    }
}

fn stale_view(binding: &TerminalBinding, reason: &str, target: &str, lookup: Lookup<'_>) -> Value {
    json!({
        "id": binding.id, "version": binding.version.to_string(), "state": "stale", "reason": reason,
        "old": {
            "target": "bound", "worktree": binding.worktree.worktree_root.to_string_lossy(),
            "worktree_key": display_key(&binding.worktree),
            "project": binding.project_id, "goal": binding.goal, "issue": binding.issue,
        },
        "current": {
            "target": target, "worktree": lookup.worktree_root().map(|path| path.to_string_lossy()),
            "worktree_key": lookup.worktree_key(binding.project_id).as_ref().and_then(display_key),
        },
    })
}

fn display_key(key: &WorktreeKey) -> Option<Value> {
    let paths = [&key.worktree_root, &key.git_dir, &key.common_dir];
    if paths
        .iter()
        .any(|path| path.as_os_str().len() > COCKPIT_PATH_BYTES)
        || key.base_root_commits.len() > COCKPIT_ROOT_COMMITS
        || key.base_root_commits.iter().any(|oid| oid.len() > 64)
    {
        return None;
    }
    let mut value = serde_json::to_value(key).ok()?;
    // Keep the full filesystem identity in a browser whose Number is f64.
    value["root_dev"] = json!(key.root_dev.to_string());
    value["root_ino"] = json!(key.root_ino.to_string());
    Some(value)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Prompt {
    pub text: String,
    pub digest: String,
}

impl Prompt {
    fn new(confirmation: &Confirmation) -> Result<Self> {
        let text = serde_json::to_string_pretty(confirmation).map_err(|_| READ_FAILED)?;
        // JSON escapes C0. Also escape DEL and C1, which include terminal
        // control bytes. Hash the exact displayed text, including its newline.
        let mut escaped = String::with_capacity(text.len() + 1);
        for ch in text.chars() {
            if ('\u{7f}'..='\u{9f}').contains(&ch) {
                use std::fmt::Write;
                write!(escaped, "\\u{:04x}", u32::from(ch)).expect("write to String");
            } else {
                escaped.push(ch);
            }
        }
        escaped.push('\n');
        let digest = Self::digest_of(&escaped);
        Ok(Self {
            text: escaped,
            digest,
        })
    }

    pub(crate) fn digest_of(text: &str) -> String {
        format!("{:x}", Sha256::digest(text.as_bytes()))
    }
}

#[derive(Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Confirmation {
    Bind {
        project: ProjectId,
        project_version: u64,
        goal: Option<TerminalBindingGoal>,
        issue: Option<u64>,
        target: TerminalBindingTarget,
        worktree: WorktreeKey,
        #[serde(serialize_with = "absent")]
        binding: Option<Preimage>,
    },
    Unbind {
        binding: Preimage,
        project: ProjectId,
        project_version: u64,
        goal: Option<TerminalBindingGoal>,
        #[serde(serialize_with = "gone")]
        target: Option<TerminalBindingTarget>,
        #[serde(serialize_with = "unknown")]
        worktree: Option<WorktreeKey>,
    },
}

fn gone<T: Serialize, S: serde::Serializer>(
    value: &Option<T>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    match value {
        Some(value) => value.serialize(serializer),
        None => serializer.serialize_str("gone"),
    }
}

fn unknown<T: Serialize, S: serde::Serializer>(
    value: &Option<T>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    match value {
        Some(value) => value.serialize(serializer),
        None => serializer.serialize_str("unknown"),
    }
}

fn absent<T: Serialize, S: serde::Serializer>(
    value: &Option<T>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    match value {
        Some(value) => value.serialize(serializer),
        None => serializer.serialize_str("absent"),
    }
}

#[derive(Serialize)]
struct Preimage {
    id: BindingId,
    version: u64,
    target_key: String,
}

impl Preimage {
    fn of(binding: TerminalBinding) -> Result<Self> {
        let target_key = binding.target.target_key().map_err(|_| READ_FAILED)?;
        Ok(Self {
            id: binding.id,
            version: binding.version,
            target_key,
        })
    }
}

struct Prepared {
    prompt: Prompt,
    identity: ServiceIdentity,
    action: ControlAction,
}

impl Prepared {
    fn new(confirmation: Confirmation, identity: ServiceIdentity) -> Result<Self> {
        let prompt = Prompt::new(&confirmation)?;
        let action = match confirmation {
            Confirmation::Bind {
                project,
                project_version,
                goal,
                issue,
                target,
                worktree,
                binding,
            } => ControlAction::TerminalBindingSet {
                project,
                expected_project_version: project_version,
                goal,
                issue,
                target,
                worktree,
                expected: binding.map_or(TerminalBindingExpected::Absent {}, |row| {
                    TerminalBindingExpected::Record {
                        id: row.id,
                        version: row.version,
                    }
                }),
            },
            Confirmation::Unbind {
                binding,
                project,
                project_version,
                goal,
                ..
            } => ControlAction::TerminalBindingClear {
                id: binding.id,
                expected_version: binding.version,
                expected_target_key: binding.target_key,
                project,
                expected_project_version: project_version,
                goal,
            },
        };
        Ok(Self {
            prompt,
            identity,
            action,
        })
    }

    async fn confirmed<T>(
        self,
        digest: &str,
        reread: impl std::future::Future<Output = Result<Self>>,
        send: impl AsyncFnOnce(ServiceIdentity, ControlAction) -> Result<T>,
    ) -> Result<T> {
        if self.prompt.digest != digest {
            return Err(CHANGED);
        }
        let after = reread.await.map_err(|_| CHANGED)?;
        if self.prompt.digest != after.prompt.digest || self.identity != after.identity {
            return Err(CHANGED);
        }
        // Send the exact versions from the displayed preimage.
        send(self.identity, self.action).await
    }
}

pub(super) enum Operation {
    Bind {
        candidate: String,
        selector: String,
        goal: Option<GoalId>,
        issue: Option<u64>,
    },
    Unbind {
        id: BindingId,
        expected: u64,
    },
}

#[derive(Clone, Copy)]
enum Scope {
    Projects,
    Goals(ProjectId),
    Bindings,
}

enum Row {
    Project(CockpitProjectRow),
    Goal(GoalId, u64),
    Binding(TerminalBinding),
    Unreadable,
}

struct Reader<'a> {
    transport: &'a mut RrxdTransport,
    identity: Option<ServiceIdentity>,
    deadline: Instant,
    bytes: usize,
}

impl<'a> Reader<'a> {
    fn new(transport: &'a mut RrxdTransport, identity: Option<ServiceIdentity>) -> Self {
        Self {
            transport,
            identity,
            deadline: Instant::now() + COCKPIT_BINDING_READ_TIMEOUT,
            bytes: COCKPIT_SNAPSHOT_BYTES,
        }
    }

    async fn request(&mut self, action: ControlAction) -> Result<ControlResponse> {
        let discovered = time::timeout_at(
            self.deadline.min(Instant::now() + COCKPIT_DISCOVER_TIMEOUT),
            self.transport.discover(),
        )
        .await
        .map_err(|_| READ_FAILED)?;
        let Discovery::Valid(identity, connection) = discovered else {
            return Err(READ_FAILED);
        };
        if self
            .identity
            .as_ref()
            .is_some_and(|previous| previous != &identity)
        {
            return Err(READ_FAILED);
        }
        let (response, bytes) = time::timeout_at(
            self.deadline.min(Instant::now() + COCKPIT_REQUEST_TIMEOUT),
            self.transport
                .request(connection, &identity, Uuid::new_v4(), action),
        )
        .await
        .map_err(|_| READ_FAILED)?
        .map_err(|_| READ_FAILED)?;
        self.identity = Some(identity);
        self.bytes = self.bytes.checked_sub(bytes).ok_or(READ_FAILED)?;
        Ok(response)
    }

    async fn scan<B>(
        &mut self,
        scope: Scope,
        mut visit: impl FnMut(Row) -> Result<ControlFlow<B>>,
    ) -> Result<Option<B>> {
        let mut after: Option<CockpitCursor> = None;
        loop {
            let maximum = COCKPIT_PAGE_MAXIMUM;
            let action = match scope {
                Scope::Projects => ControlAction::CockpitProjects {
                    after: after.clone(),
                    maximum,
                },
                Scope::Goals(project) => ControlAction::CockpitGoals {
                    project,
                    after: after.clone(),
                    maximum,
                },
                Scope::Bindings => ControlAction::TerminalBindingList {
                    project: None,
                    after: after.clone(),
                    maximum,
                },
            };
            let (rows, invalid, next, epoch): (Vec<Row>, _, _, _) =
                match (scope, self.request(action).await?) {
                    (
                        Scope::Projects,
                        ControlResponse::CockpitProjectPage {
                            rows,
                            invalid_rows,
                            next,
                            epoch,
                        },
                    ) => (
                        rows.into_iter().map(Row::Project).collect(),
                        invalid_rows,
                        next,
                        epoch,
                    ),
                    (
                        Scope::Goals(expected),
                        ControlResponse::CockpitGoalPage {
                            project,
                            rows,
                            invalid_rows,
                            next,
                            epoch,
                        },
                    ) if expected == project => (
                        rows.into_iter()
                            .map(|row| Row::Goal(row.id, row.version))
                            .collect(),
                        invalid_rows,
                        next,
                        epoch,
                    ),
                    (
                        Scope::Bindings,
                        ControlResponse::TerminalBindingPage {
                            project: None,
                            rows,
                            invalid_rows,
                            next,
                            epoch,
                        },
                    ) => (
                        rows.into_iter()
                            .map(|row| match row.body {
                                Shown::Value { value } => Row::Binding(value),
                                _ => Row::Unreadable,
                            })
                            .collect(),
                        invalid_rows,
                        next,
                        epoch,
                    ),
                    _ => return Err(READ_FAILED),
                };
            if self.identity.as_ref().is_none_or(|id| id.epoch != epoch)
                || next.as_ref().is_some_and(|next| {
                    next.epoch != epoch
                        || after
                            .as_ref()
                            .is_some_and(|old| next.after.as_str() <= old.after.as_str())
                })
            {
                return Err(READ_FAILED);
            }
            if invalid != 0 {
                let _ = visit(Row::Unreadable)?;
            }
            for row in rows {
                if let ControlFlow::Break(found) = visit(row)? {
                    return Ok(Some(found));
                }
            }
            if next.is_none() {
                return Ok(None);
            }
            after = next;
        }
    }

    async fn project(&mut self, selector: &str) -> Result<CockpitProjectRow> {
        if selector.trim().is_empty() || selector.len() > COCKPIT_NAME_BYTES {
            return Err("project_unavailable");
        }
        let id = selector.parse::<ProjectId>().ok();
        let mut named = None;
        let by_id = self
            .scan(Scope::Projects, |row| {
                match row {
                    Row::Project(row) if id == Some(row.id) => return Ok(ControlFlow::Break(row)),
                    Row::Project(row) if id.is_none() => {
                        let Shown::Value { value } = &row.body else {
                            return Err(READ_FAILED);
                        };
                        match &value.name {
                            Shown::Value { value: name } if name == selector => {
                                if named.replace(row).is_some() {
                                    return Err("ambiguous_project");
                                }
                            }
                            Shown::Value { .. } => {}
                            _ => return Err(READ_FAILED),
                        }
                    }
                    Row::Unreadable if id.is_none() => return Err(READ_FAILED),
                    _ => {}
                }
                Ok(ControlFlow::Continue(()))
            })
            .await?;
        by_id.or(named).ok_or("project_unavailable")
    }

    async fn goal(
        &mut self,
        project: ProjectId,
        goal: Option<GoalId>,
    ) -> Result<Option<TerminalBindingGoal>> {
        let Some(id) = goal else {
            return Ok(None);
        };
        self.scan(Scope::Goals(project), |row| match row {
            Row::Goal(found, expected_version) if found == id => {
                Ok(ControlFlow::Break(TerminalBindingGoal {
                    id,
                    expected_version,
                }))
            }
            _ => Ok(ControlFlow::Continue(())),
        })
        .await?
        .map(Some)
        .ok_or("goal_unavailable")
    }

    async fn binding(&mut self, target: &TerminalBindingTarget) -> Result<Option<TerminalBinding>> {
        let key = target.target_key().map_err(|_| READ_FAILED)?;
        let mut unreadable = false;
        let binding = self
            .scan(Scope::Bindings, |row| {
                match row {
                    Row::Binding(row)
                        if row.state == TerminalBindingState::Live
                            && row.target.target_key().map_err(|_| READ_FAILED)? == key =>
                    {
                        return Ok(ControlFlow::Break(row));
                    }
                    Row::Unreadable => unreadable = true,
                    _ => {}
                }
                Ok(ControlFlow::Continue(()))
            })
            .await?;
        if binding.is_none() && unreadable {
            Err(READ_FAILED)
        } else {
            Ok(binding)
        }
    }

    async fn binding_id(&mut self, id: BindingId, expected: u64) -> Result<TerminalBinding> {
        self.scan(Scope::Bindings, |row| match row {
            Row::Binding(row) if row.id == id => Ok(ControlFlow::Break(row)),
            _ => Ok(ControlFlow::Continue(())),
        })
        .await?
        .filter(|row| row.state == TerminalBindingState::Live && row.version == expected)
        .ok_or("binding_preimage_changed")
    }
}

pub(super) struct Control {
    state_path: PathBuf,
    classifier: Classifier,
    transport: tokio::sync::Mutex<RrxdTransport>,
}

impl Control {
    pub(super) fn new(state: PathBuf, home: PathBuf) -> Self {
        Self {
            transport: tokio::sync::Mutex::new(RrxdTransport::new(state.clone())),
            state_path: state,
            classifier: Classifier::new(home),
        }
    }

    pub(super) async fn observe(&self, state: &State) {
        let mut transport = RrxdTransport::new(self.state_path.clone());
        let mut interval = time::interval(COCKPIT_OBSERVE_INTERVAL);
        interval.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let generation = state.bindings.begin();
            let mut index = DisplayIndex::default();
            let read = Reader::new(&mut transport, None)
                .scan::<()>(Scope::Bindings, |row| {
                    if let Row::Binding(row) = row {
                        index.insert(row)?;
                    }
                    Ok(ControlFlow::Continue(()))
                })
                .await;
            state.bindings.publish(
                generation,
                read.map_or_else(|_| DisplayIndex::default(), |_| index),
            );
        }
    }

    async fn prepare(&self, state: &State, operation: &Operation) -> Result<Prepared> {
        let mut transport = self.transport.try_lock().map_err(|_| "binding_busy")?;
        let mut reader = Reader::new(&mut transport, None);
        let confirmation = match operation {
            Operation::Bind {
                candidate,
                selector,
                goal,
                issue,
            } => {
                let target = state
                    .candidates
                    .resolve(candidate, Instant::now())
                    .ok_or("candidate_unavailable")?;
                let project = reader.project(selector).await?;
                let goal = reader.goal(project.id, *goal).await?;
                let binding = reader
                    .binding(&target)
                    .await?
                    .map(Preimage::of)
                    .transpose()?;
                let (observed, worktree) = self.observe_target(state, &target, &project).await?;
                let target = observed.ok_or("target_gone")?;
                let worktree = worktree.ok_or("worktree_unverified")?;
                let registered = registered(&project).ok_or("project_unavailable")?;
                if worktree.common_dir != registered.repository.common_dir
                    || worktree.base_root_commits != registered.repository.base_root_commits
                {
                    return Err("repository_mismatch");
                }
                if state.candidates.resolve(candidate, Instant::now()).as_ref() != Some(&target) {
                    return Err("candidate_unavailable");
                }
                Confirmation::Bind {
                    project: project.id,
                    project_version: project.version,
                    goal,
                    issue: *issue,
                    target,
                    worktree,
                    binding,
                }
            }
            Operation::Unbind { id, expected } => {
                let binding = reader.binding_id(*id, *expected).await?;
                let project = reader.project(&binding.project_id.to_string()).await?;
                let goal = reader.goal(project.id, binding.goal).await?;
                let (target, worktree) = self
                    .observe_target(state, &binding.target, &project)
                    .await?;
                Confirmation::Unbind {
                    binding: Preimage::of(binding)?,
                    project: project.id,
                    project_version: project.version,
                    goal,
                    target,
                    worktree,
                }
            }
        };
        Prepared::new(confirmation, reader.identity.ok_or(READ_FAILED)?)
    }

    async fn observe_target(
        &self,
        state: &State,
        target: &TerminalBindingTarget,
        project: &CockpitProjectRow,
    ) -> Result<(Option<TerminalBindingTarget>, Option<WorktreeKey>)> {
        let observed = match target {
            TerminalBindingTarget::Tmux { .. } => {
                let tmux = state.tmux.as_ref().ok_or("target_unavailable")?;
                time::timeout(
                    TMUX_COMMAND_TIMEOUT + COCKPIT_HEADER_TIMEOUT,
                    tmux.binding_observation(target),
                )
                .await
                .map_err(|_| "target_unavailable")?
            }
            TerminalBindingTarget::Ghostty { .. } => {
                let ghostty = state.ghostty.clone().ok_or("target_unavailable")?;
                let target = target.clone();
                time::timeout(
                    GHOSTTY_SCRIPT_TIMEOUT + COCKPIT_HEADER_TIMEOUT,
                    task::spawn_blocking(move || ghostty.binding_observation(&target)),
                )
                .await
                .map_err(|_| "target_unavailable")?
                .map_err(|_| "target_unavailable")?
            }
        }
        .map_err(|_| "target_unavailable")?;
        let Some((target, cwd)) = observed else {
            return Ok((None, None));
        };
        let key = match (registered(project), cwd) {
            (Some(project), Some(cwd)) => self.classifier.binding_key(project, cwd).await?,
            _ => None,
        };
        Ok((Some(target), key))
    }

    pub(super) async fn prompt(
        &self,
        state: &State,
        operation: Operation,
    ) -> Result<(Prompt, Pending<'_>)> {
        let prepared = self.prepare(state, &operation).await?;
        Ok((
            prepared.prompt.clone(),
            Pending {
                control: self,
                operation,
                prepared,
            },
        ))
    }
}

pub(super) struct Pending<'a> {
    control: &'a Control,
    operation: Operation,
    prepared: Prepared,
}

impl Pending<'_> {
    pub(super) async fn commit(self, state: &State, digest: &str) -> Result<ControlResponse> {
        let control = self.control;
        self.prepared
            .confirmed(
                digest,
                control.prepare(state, &self.operation),
                async |identity, action| {
                    let mut transport = control.transport.try_lock().map_err(|_| "binding_busy")?;
                    // Even on a lost reply, the write may already have committed.
                    let result = Reader::new(&mut transport, Some(identity))
                        .request(action)
                        .await;
                    state.bindings.invalidate();
                    result.map_err(|_| "binding_commit_unconfirmed")
                },
            )
            .await
    }
}

fn registered(row: &CockpitProjectRow) -> Option<assoc::Project> {
    let Shown::Value { value } = &row.body else {
        return None;
    };
    if value.state != ProjectState::Registered {
        return None;
    }
    let (
        Shown::Value { value: root },
        Shown::Value { value: base },
        Shown::Value { value: repository },
    ) = (&value.root, &value.base_branch, &value.repository)
    else {
        return None;
    };
    Some(assoc::Project {
        id: row.id,
        root: root.clone(),
        base: base.clone(),
        repository: repository.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::control::GhosttyGeneration;
    use std::cell::Cell;

    fn target(terminal_id: &str) -> TerminalBindingTarget {
        TerminalBindingTarget::Ghostty {
            generation: GhosttyGeneration {
                pid: 42,
                start_time: (1, 2),
                executable_path: "/fixture/ghostty".into(),
                version: "1.2.3".into(),
            },
            terminal_id: terminal_id.into(),
        }
    }

    // Mutations: issue a constant or non-base32 code, extend the original
    // deadline on redisplay, reuse a colliding expired code, or share the
    // registry across cockpit processes.
    #[test]
    fn candidate_codes_name_one_target_until_the_original_expiry() {
        let candidates = Candidates::default();
        let first = target("first");
        let second = target("second");
        let now = Instant::now();
        let code = candidates.issue(first.clone()).unwrap();
        assert_eq!(code.len(), 8);
        assert!(code.bytes().all(|byte| BASE32.contains(&byte)));
        let next = candidates.issue(second.clone()).unwrap();
        assert_ne!(code, next);
        assert_eq!(
            candidates.resolve(&code, Instant::now()),
            Some(first.clone())
        );
        assert_eq!(
            candidates.resolve(&next, Instant::now()),
            Some(second.clone())
        );
        assert!(Candidates::default().resolve(&code, now).is_none());

        let issued = now + CANDIDATE_CODE_TTL;
        let expiry = {
            let entries = candidates.entries.lock().unwrap();
            entries.live[&code].expires
        };
        assert!(expiry >= issued);
        let mut entries = candidates.entries.lock().unwrap();
        let first_key = first.target_key().unwrap();
        let second_key = second.target_key().unwrap();
        assert_eq!(
            entries.issue(
                first.clone(),
                first_key.clone(),
                expiry - std::time::Duration::from_secs(1),
                || panic!("active code must be reused")
            ),
            Some(code.clone()),
        );
        drop(entries);
        assert!(candidates.resolve(&code, expiry).is_none());

        let mut entries = candidates.entries.lock().unwrap();
        // Force a collision with an expired code before supplying a fresh one.
        let unused = ["ZZZZZZZZ", "YYYYYYYY", "XXXXXXXX"]
            .into_iter()
            .find(|sample| *sample != code && *sample != next)
            .unwrap();
        let mut samples = [code.clone(), unused.into()].into_iter();
        let new_code = entries
            .issue(first, first_key.clone(), expiry, || samples.next())
            .unwrap();
        assert_eq!(new_code, unused);
        assert!(!entries.live.contains_key(&code));
        assert_eq!(entries.by_target[&first_key], new_code);
        assert_eq!(
            entries.by_target.get(&second_key),
            entries.live.get(&next).map(|_| &next)
        );
    }

    struct Facts {
        project: ProjectId,
        project_version: u64,
        goal: TerminalBindingGoal,
        binding_id: BindingId,
        target: Option<TerminalBindingTarget>,
        worktree: Option<WorktreeKey>,
        identity: ServiceIdentity,
    }

    impl Facts {
        fn live() -> Self {
            Self {
                project: ProjectId::new(),
                project_version: 7,
                goal: TerminalBindingGoal {
                    id: GoalId::new(),
                    expected_version: 9,
                },
                binding_id: BindingId::new(),
                target: Some(target("first")),
                worktree: Some(WorktreeKey {
                    common_dir: "/fixture/.git".into(),
                    git_dir: "/fixture/.git/worktrees/tree".into(),
                    worktree_root: "/fixture/worktree/tree".into(),
                    root_dev: 1,
                    root_ino: 2,
                    base_root_commits: vec!["1".repeat(40)],
                }),
                identity: ServiceIdentity {
                    state: "/fixture/store".into(),
                    instance: Uuid::new_v4().to_string(),
                    epoch: 3,
                },
            }
        }

        fn prepare(&self, clear: bool) -> Prepared {
            let binding = Preimage {
                id: self.binding_id,
                version: 5,
                target_key: target("first").target_key().unwrap(),
            };
            let confirmation = if clear {
                Confirmation::Unbind {
                    binding,
                    project: self.project,
                    project_version: self.project_version,
                    goal: Some(self.goal),
                    target: self.target.clone(),
                    worktree: self.worktree.clone(),
                }
            } else {
                Confirmation::Bind {
                    project: self.project,
                    project_version: self.project_version,
                    goal: Some(self.goal),
                    issue: Some(122),
                    target: self.target.clone().unwrap(),
                    worktree: self.worktree.clone().unwrap(),
                    binding: Some(binding),
                }
            };
            Prepared::new(confirmation, self.identity.clone()).unwrap()
        }
    }

    // T-BIND-CONFIRM mutations: skip the post-y read, omit the target,
    // WorktreeKey or either version from either digest, or send before the
    // second digest comparison. The fixture changes facts before the final
    // observation. A native change after its return can still race rrxd:
    // Clear CAS protects store versions and identity, not terminal liveness.
    #[tokio::test]
    async fn t_bind_confirm_changes_send_no_write_and_keep_the_preimage() {
        for clear in [false, true] {
            let changes: [fn(&mut Facts); 4] = [
                |facts: &mut Facts| facts.target = Some(target("replacement")),
                |facts: &mut Facts| facts.worktree.as_mut().unwrap().root_ino += 1,
                |facts: &mut Facts| facts.project_version += 1,
                |facts: &mut Facts| facts.goal.expected_version += 1,
            ];
            for change in changes {
                let mut facts = Facts::live();
                let before = facts.prepare(clear);
                let digest = before.prompt.digest.clone();
                let reads = Cell::new(0);
                let old = (facts.binding_id, 5u64);
                let store = Cell::new(Some(old));
                change(&mut facts);
                let result = before
                    .confirmed(
                        &digest,
                        async {
                            reads.set(reads.get() + 1);
                            Ok(facts.prepare(clear))
                        },
                        async |_, _| {
                            store.set(None);
                            Ok(())
                        },
                    )
                    .await;
                assert_eq!(reads.get(), 1);
                assert_eq!(result, Err(CHANGED));
                assert_eq!(store.get(), Some(old));
            }
        }
    }

    // T-BIND-CONFIRM mutations: refuse a proven absent target, omit gone
    // from the displayed text, or send a Clear with different CAS values.
    #[tokio::test]
    async fn t_unbind_confirm_gone_twice_sends_the_printed_clear() {
        let mut facts = Facts::live();
        facts.target = None;
        facts.worktree = None;
        let before = facts.prepare(true);
        assert!(before.prompt.text.contains("\"target\": \"gone\""));
        assert!(before.prompt.text.contains("\"worktree\": \"unknown\""));
        let digest = before.prompt.digest.clone();
        let action = before
            .confirmed(
                &digest,
                async { Ok(facts.prepare(true)) },
                async |identity, action| {
                    assert_eq!(identity, facts.identity);
                    Ok(action)
                },
            )
            .await
            .unwrap();
        let ControlAction::TerminalBindingClear {
            id,
            expected_version,
            expected_target_key,
            project,
            expected_project_version,
            goal,
        } = action
        else {
            panic!("Clear required")
        };
        assert_eq!(id, facts.binding_id);
        assert_eq!(expected_version, 5);
        assert_eq!(expected_target_key, target("first").target_key().unwrap());
        assert_eq!(project, facts.project);
        assert_eq!(expected_project_version, facts.project_version);
        assert_eq!(goal, Some(facts.goal));
    }

    // Mutations: send a Set with an absent preimage instead of the printed
    // record, use another Project or Goal version, or omit Issue/worktree.
    #[tokio::test]
    async fn t_bind_confirm_unchanged_sends_the_printed_set() {
        let facts = Facts::live();
        let before = facts.prepare(false);
        let digest = before.prompt.digest.clone();
        let action = before
            .confirmed(
                &digest,
                async { Ok(facts.prepare(false)) },
                async |_, action| Ok(action),
            )
            .await
            .unwrap();
        let ControlAction::TerminalBindingSet {
            project,
            expected_project_version,
            goal,
            issue,
            target,
            worktree,
            expected,
        } = action
        else {
            panic!("Set required")
        };
        assert_eq!(project, facts.project);
        assert_eq!(expected_project_version, facts.project_version);
        assert_eq!(goal, Some(facts.goal));
        assert_eq!(issue, Some(122));
        assert_eq!(Some(target), facts.target);
        assert_eq!(Some(worktree), facts.worktree);
        assert_eq!(
            expected,
            TerminalBindingExpected::Record {
                id: facts.binding_id,
                version: 5
            }
        );
    }

    // T-BIND-CONFIRM mutations: bypass the product socket's re-read, pass old
    // versions to the Store, or fail to send the Clear of a gone terminal.
    #[tokio::test]
    async fn unbind_socket_rechecks_and_clears_a_gone_terminal() {
        use crate::{
            cli::{client, endpoint::ControlEndpoint, transport},
            cockpit::{
                ghostty,
                local_socket::{self, BindingAnswer, LocalSocket, Reply, Request},
                tmux,
            },
            config::Config,
            domain::Project,
            execution::RuntimeOwner,
            runtime::{Runtime, control::ControlRequest},
        };
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::BufReader;

        let directory = tempfile::Builder::new()
            .prefix("c")
            .rand_bytes(3)
            .tempdir()
            .unwrap();
        let path = directory.path().join("r");
        let owner = RuntimeOwner::open(&path).unwrap();
        let root = directory.path().canonicalize().unwrap();
        let worktree = WorktreeKey {
            common_dir: root.join(".git"),
            git_dir: root.join(".git"),
            worktree_root: root.clone(),
            root_dev: 1,
            root_ino: 2,
            base_root_commits: vec!["a".repeat(40)],
        };
        let mut project = Project::new(
            "fixture".into(),
            root,
            serde_json::to_string(&(&worktree.common_dir, &worktree.base_root_commits)).unwrap(),
            "main".into(),
        );
        let store = owner.store();
        store.lock().unwrap().put_project(&mut project).unwrap();
        let endpoint = ControlEndpoint::bind(owner.clone()).unwrap();
        let runtime = Runtime::new(owner, Config::default()).unwrap();
        let clears = Arc::new(AtomicUsize::new(0));
        let rrxd = tokio::spawn({
            let clears = clears.clone();
            async move {
                loop {
                    let mut peer = BufReader::new(endpoint.accept().await.unwrap());
                    let request: ControlRequest =
                        transport::receive(&mut peer, transport::REQUEST_BYTES)
                            .await
                            .unwrap();
                    if matches!(request.action, ControlAction::TerminalBindingClear { .. }) {
                        clears.fetch_add(1, Ordering::SeqCst);
                    }
                    let response = runtime
                        .handle_control(peer.get_ref().stream(), request)
                        .await
                        .unwrap();
                    transport::send(peer.get_mut(), &response, transport::RESPONSE_BYTES)
                        .await
                        .unwrap();
                }
            }
        });
        let mut target = target("fixture-terminal");
        let TerminalBindingTarget::Ghostty { generation, .. } = &mut target else {
            unreachable!()
        };
        generation.pid = 7; // The fake process scan sees only the newer generation.
        let ControlResponse::TerminalBindingChanged {
            id,
            version,
            state: TerminalBindingState::Live,
        } = client::request(
            &path,
            ControlAction::TerminalBindingSet {
                project: project.id,
                expected_project_version: project.version,
                goal: None,
                issue: None,
                target,
                worktree,
                expected: TerminalBindingExpected::Absent {},
            },
        )
        .await
        .unwrap()
        else {
            panic!("fixture binding must be Live");
        };
        let fixture = ghostty::Fixture::proven(&[]);
        let state = State::with_terminals(tmux::Adapter::product().unwrap(), fixture.adapter());
        let socket = LocalSocket::bind(&path).await.unwrap();
        let cockpit = tokio::spawn(async move { socket.run(0, &state).await });
        let unbind = Request::Unbind {
            id,
            expected: version,
        };

        let mut peer = local_socket::connect(&path, &unbind).await.unwrap();
        let Reply::ConfirmBinding { prompt } =
            local_socket::receive_binding(&mut peer).await.unwrap()
        else {
            panic!("confirmation expected");
        };
        assert!(prompt.text.contains("\"target\": \"gone\""));
        project.name = "renamed-during-confirmation".into();
        store.lock().unwrap().put_project(&mut project).unwrap();
        local_socket::send(
            &mut peer,
            &BindingAnswer {
                digest: prompt.digest,
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            local_socket::receive_binding(&mut peer).await.unwrap(),
            Reply::BindingRefused { reason } if reason == CHANGED
        ));
        assert_eq!(clears.load(Ordering::SeqCst), 0);

        // The same binding ID/version is still Live. A new confirmation now
        // prints the new Project version and permits the same record to clear.
        let mut peer = local_socket::connect(&path, &unbind).await.unwrap();
        let Reply::ConfirmBinding { prompt } =
            local_socket::receive_binding(&mut peer).await.unwrap()
        else {
            panic!("confirmation of the retained preimage expected");
        };
        let printed: Value = serde_json::from_str(&prompt.text).unwrap();
        assert_eq!(printed["project_version"], project.version);
        local_socket::send(
            &mut peer,
            &BindingAnswer {
                digest: prompt.digest,
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            local_socket::receive_binding(&mut peer).await.unwrap(),
            Reply::BindingChanged { id: cleared, version: bumped, state: TerminalBindingState::Cleared }
                if cleared == id && bumped == version + 1
        ));
        assert_eq!(clears.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.calls(), 0);

        cockpit.abort();
        rrxd.abort();
        assert!(cockpit.await.unwrap_err().is_cancelled());
        assert!(rrxd.await.unwrap_err().is_cancelled());
    }
}
