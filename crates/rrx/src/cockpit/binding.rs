//! Confirmed association metadata over the private cockpit socket.
use super::{
    assoc::{self, BindingWorktree, Canonical, Classifier, Current, Lookup},
    limits::*,
    projection::{Discovery, RrxdTransport, Transport},
    server::{Refusal, State},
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

/// No complete binding list has been read yet.
const LIST_NOT_READ: &str = "binding_list_not_read";
/// The last binding list read failed.
const LIST_UNAVAILABLE: &str = "binding_list_unavailable";
/// The last binding list read had rows that could not be read.
const LIST_PARTIAL: &str = "binding_list_partial";
/// A commit changed this binding after the list was read.
const ROW_CHANGED: &str = "binding_changed";

/// The binding list the overview and Discover show. A read that fails or is
/// partial never replaces it: the last complete rows stay, marked with the
/// reason, and every terminal then shows `unknown`, never "no binding".
pub(super) struct Display {
    published: Mutex<(u64, Arc<DisplayIndex>)>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            published: Mutex::new((
                0,
                Arc::new(DisplayIndex {
                    unavailable: Some(LIST_NOT_READ),
                    ..DisplayIndex::default()
                }),
            )),
        }
    }
}

/// One complete binding list read, with what is known to have changed since.
#[derive(Clone, Default)]
pub(super) struct DisplayIndex {
    by_key: BTreeMap<String, TerminalBinding>,
    by_slot: HashMap<Slot, Option<String>>,
    /// Why these rows may not be the current list: the last read failed or
    /// was partial (or none was complete yet).
    unavailable: Option<&'static str>,
    /// Target keys that a commit changed after these rows were read.
    changed: HashSet<String>,
}

/// A terminal's binding as the page shows it: `brief` keeps the state, its
/// reason and the small stored values (Project, Goal, Issue) and is reserved
/// with the terminal row; `full` adds paths and keys and replaces `brief`
/// only when it fits after every terminal row.
pub(super) struct BindingView {
    pub id: Option<BindingId>,
    pub brief: Value,
    pub full: Value,
}

impl BindingView {
    fn new(id: Option<BindingId>, full: Value) -> Self {
        let mut brief = json!({});
        for field in ["id", "version", "state", "reason"] {
            if let Some(value) = full.get(field) {
                brief[field] = value.clone();
            }
        }
        if let Some(old) = full.get("old") {
            brief["old"] = json!({
                "project": old["project"], "goal": old["goal"], "issue": old["issue"],
            });
        }
        if brief != full {
            brief["detail"] = json!(assoc::BYTE_LIMIT);
        }
        Self { id, brief, full }
    }
}

// A reused display slot may show a stale record, never a verifying one.
#[derive(Clone, PartialEq, Eq, Hash)]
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

    /// Publish a complete read that began at `generation`, unless a commit
    /// came after it began.
    fn publish(&self, generation: u64, index: DisplayIndex) {
        let mut published = self.published.lock().expect("binding display mutex");
        if generation == published.0 {
            published.1 = Arc::new(index);
        }
    }

    #[cfg(test)]
    pub(super) fn publish_fixture(&self, index: DisplayIndex) {
        self.publish(self.begin(), index);
    }

    /// Keep the published rows, marked unavailable for `reason`.
    fn fail(&self, reason: &'static str) {
        let mut published = self.published.lock().expect("binding display mutex");
        let mut index = (*published.1).clone();
        index.unavailable = Some(reason);
        published.1 = Arc::new(index);
    }

    /// A commit may have changed the binding of `target_key`: that row alone
    /// shows `unknown` until a complete read that began after the commit.
    fn invalidate(&self, target_key: String) {
        let mut published = self.published.lock().expect("binding display mutex");
        published.0 += 1;
        let mut index = (*published.1).clone();
        index.changed.insert(target_key);
        published.1 = Arc::new(index);
    }
}

impl DisplayIndex {
    /// Read the binding list of one `Reader` into an index: complete, or
    /// the typed reason it is not.
    async fn read(mut reader: Reader<'_>) -> std::result::Result<Self, &'static str> {
        let mut index = Self::default();
        let mut partial = false;
        reader
            .scan::<()>(Scope::Bindings, |row| {
                match row {
                    Row::Binding(row) => partial |= index.insert(row).is_err(),
                    Row::Unreadable => partial = true,
                    _ => {}
                }
                Ok(ControlFlow::Continue(()))
            })
            .await
            .map_err(|_| LIST_UNAVAILABLE)?;
        if partial {
            Err(LIST_PARTIAL)
        } else {
            Ok(index)
        }
    }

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

    /// Why a stored row cannot be shown as verified or stale now: a commit
    /// changed it, or the list it came from is not complete.
    fn unknown_reason(&self, key: &str) -> Option<&'static str> {
        if self.changed.contains(key) {
            Some(ROW_CHANGED)
        } else {
            self.unavailable
        }
    }

    /// The binding display of one observed terminal, exactly one of
    /// `operator_confirmed` (target and worktree verified in this
    /// observation), `stale` (old and current values), `unknown` (typed
    /// reason) or none, which only a complete list with no row for the
    /// target and no change since gives.
    pub(super) fn associate<'a>(
        &'a self,
        target: &TerminalBindingTarget,
        fresh: bool,
        lookup: Lookup<'a>,
        current: &Current,
    ) -> (Lookup<'a>, Option<BindingView>) {
        let unknown = |binding: Option<&TerminalBinding>, reason: &'static str| {
            Some(BindingView::new(
                binding.map(|binding| binding.id),
                unknown_view(binding, reason),
            ))
        };
        let Ok(key) = target.target_key() else {
            return (lookup, unknown(None, READ_FAILED));
        };
        let found = if let Some(binding) = self.by_key.get(&key) {
            Some((key.as_str(), binding, true))
        } else {
            self.by_slot
                .get(&Slot::from(target))
                .and_then(Option::as_ref)
                .and_then(|key| Some((key.as_str(), self.by_key.get(key)?, false)))
        };
        let Some((bound_key, binding, exact)) = found else {
            // No row: "no binding" only from a complete list with no change
            // to this target since.
            return (
                lookup,
                self.unknown_reason(&key)
                    .and_then(|reason| unknown(None, reason)),
            );
        };
        if let Some(reason) = self
            .unknown_reason(&key)
            .or_else(|| self.unknown_reason(bound_key))
        {
            return (lookup, unknown(Some(binding), reason));
        }
        let (lookup, reason) = match (fresh, exact) {
            (false, _) => (lookup, "target_unverified"),
            (true, false) => (lookup, "target_changed"),
            (true, true) => lookup.bind(current, binding),
        };
        let view = if lookup.confirmed() {
            json!({
                "id": binding.id, "version": binding.version.to_string(),
                "state": "operator_confirmed", "old": old_values(binding),
            })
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
        (lookup, Some(BindingView::new(Some(binding.id), view)))
    }

    /// The rows of one terminal kind that no shown terminal took: `stale`
    /// (terminal not observed), or `unknown` when the row cannot be shown.
    pub(super) fn unobserved<'a>(
        &'a self,
        seen: &'a HashSet<BindingId>,
        tmux: bool,
    ) -> impl Iterator<Item = BindingView> + 'a {
        self.by_key
            .iter()
            .filter(move |(_, binding)| {
                matches!(binding.target, TerminalBindingTarget::Tmux { .. }) == tmux
                    && !seen.contains(&binding.id)
            })
            .map(|(key, binding)| {
                let view = match self.unknown_reason(key) {
                    Some(reason) => unknown_view(Some(binding), reason),
                    None => stale_view(
                        binding,
                        "target_not_observed",
                        "not_observed",
                        Lookup::Missing("target_not_observed"),
                    ),
                };
                BindingView::new(Some(binding.id), view)
            })
    }

    /// The unobserved Ghostty rows that fit in `budget`, each in full when
    /// it fits and otherwise brief, and whether a row was left out (the
    /// list is partial).
    pub(super) fn stale_ghostty(
        &self,
        seen: &HashSet<BindingId>,
        mut budget: usize,
    ) -> (Vec<Value>, bool) {
        let mut shown = Vec::new();
        for view in self.unobserved(seen, false) {
            let Some(view) = [view.full, view.brief].into_iter().find(|view| {
                budget
                    .checked_sub(view.to_string().len() + 1)
                    .is_some_and(|left| {
                        budget = left;
                        true
                    })
            }) else {
                return (shown, true);
            };
            shown.push(view);
        }
        (shown, false)
    }
}

/// The stored values of a binding, with its Issue as a decimal string.
fn old_values(binding: &TerminalBinding) -> Value {
    json!({
        "target": "bound", "worktree": binding.worktree.worktree_root.to_string_lossy(),
        "worktree_key": display_key(&binding.worktree),
        "project": binding.project_id, "goal": binding.goal,
        "issue": binding.issue.map(|issue| issue.to_string()),
    })
}

fn stale_view(binding: &TerminalBinding, reason: &str, target: &str, lookup: Lookup<'_>) -> Value {
    json!({
        "id": binding.id, "version": binding.version.to_string(), "state": "stale", "reason": reason,
        "old": old_values(binding),
        "current": {
            "target": target, "worktree": lookup.worktree_root().map(|path| path.to_string_lossy()),
            "worktree_key": lookup.worktree_key(binding.project_id).as_ref().and_then(display_key),
        },
    })
}

/// A binding whose state is not known now, for `reason`, with the last
/// stored values when a row was read.
fn unknown_view(binding: Option<&TerminalBinding>, reason: &str) -> Value {
    let mut view = json!({ "state": "unknown", "reason": reason });
    if let Some(binding) = binding {
        view["id"] = json!(binding.id);
        view["version"] = json!(binding.version.to_string());
        view["old"] = old_values(binding);
    }
    view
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
        // JSON escapes C0 in fields and doubles literal backslashes. Escape
        // the remaining display controls before hashing the text as shown.
        let mut escaped = String::with_capacity(text.len() + 1);
        for ch in text.chars() {
            if ch != '\n' && Self::display_control(ch) {
                use std::fmt::Write;
                write!(escaped, "\\u{{{:04x}}}", u32::from(ch)).expect("write to String");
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

    // Same character ranges as visible() in assets/cockpit.js.
    fn display_control(ch: char) -> bool {
        matches!(
            ch,
            '\u{0000}'..='\u{001f}'
                | '\u{007f}'..='\u{009f}'
                | '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        )
    }

    pub(crate) fn has_safe_text(&self) -> bool {
        // The only raw control in the formatted prompt is its line separator.
        !self
            .text
            .chars()
            .any(|ch| ch != '\n' && Self::display_control(ch))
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
        /// The key, or why it is unknown with the reported and canonical
        /// working directory; `unknown` only when the target is gone.
        #[serde(serialize_with = "unknown")]
        worktree: Option<BindingWorktree>,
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
    /// Shared with the terminal polls (`OverviewClient::with_classifier_of`).
    classifier: Arc<Classifier>,
    transport: tokio::sync::Mutex<RrxdTransport>,
}

impl Control {
    pub(super) fn new(state: PathBuf, classifier: Classifier) -> Self {
        Self {
            transport: tokio::sync::Mutex::new(RrxdTransport::new(state.clone())),
            state_path: state,
            classifier: Arc::new(classifier),
        }
    }

    pub(super) fn classifier(&self) -> Arc<Classifier> {
        Arc::clone(&self.classifier)
    }

    pub(super) async fn observe(&self, state: &State) {
        let mut transport = RrxdTransport::new(self.state_path.clone());
        let mut interval = time::interval(COCKPIT_OBSERVE_INTERVAL);
        interval.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let generation = state.bindings.begin();
            match DisplayIndex::read(Reader::new(&mut transport, None)).await {
                Ok(index) => state.bindings.publish(generation, index),
                Err(reason) => state.bindings.fail(reason),
            }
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
                let Some(BindingWorktree::Key(worktree)) = worktree else {
                    return Err("worktree_unverified");
                };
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

    /// The target as observed now, and its worktree: `(None, None)` only
    /// when the adapter has positive evidence that the target is gone.
    async fn observe_target(
        &self,
        state: &State,
        target: &TerminalBindingTarget,
        project: &CockpitProjectRow,
    ) -> Result<(Option<TerminalBindingTarget>, Option<BindingWorktree>)> {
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
                // The deadline bounds this request's decision, not the worker:
                // a result not accepted by the deadline is dropped, so this
                // request refuses (inside the CLI's reply timeout) and writes
                // nothing. An abandoned worker keeps the adapter's lock until
                // its own script waits end, so a retry meanwhile is refused as
                // unavailable; a native call may outlast its wait.
                let deadline = Instant::now() + GHOSTTY_SCRIPT_TIMEOUT + COCKPIT_HEADER_TIMEOUT;
                let observed = time::timeout_at(
                    deadline,
                    task::spawn_blocking(move || ghostty.binding_observation(&target)),
                )
                .await
                .map_err(|_| "target_unavailable")?
                .map_err(|_| "target_unavailable")?;
                // A result ready but first polled after the deadline is refused too.
                if Instant::now() > deadline {
                    return Err("target_unavailable");
                }
                observed
            }
        }
        .map_err(|refusal| match refusal {
            Refusal::UnreadableCandidate => "target_unreadable",
            Refusal::ConsentRequired => "consent_required",
            _ => "target_unavailable",
        })?;
        let Some((target, cwd)) = observed else {
            return Ok((None, None));
        };
        let worktree = match registered(project) {
            Some(project) => self.classifier.binding_key(project, cwd).await?,
            None => BindingWorktree::Unknown {
                unknown: "project_not_registered",
                cwd: Canonical::Unreadable {
                    unreadable: "project_not_registered",
                },
                reported_cwd: cwd,
                git_location: None,
            },
        };
        Ok((Some(target), Some(worktree)))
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
                    let changed = match &action {
                        ControlAction::TerminalBindingSet { target, .. } => {
                            target.target_key().map_err(|_| READ_FAILED)?
                        }
                        ControlAction::TerminalBindingClear {
                            expected_target_key,
                            ..
                        } => expected_target_key.clone(),
                        _ => return Err(READ_FAILED),
                    };
                    // Even on a lost reply, the write may already have
                    // committed: only this target's row becomes unknown.
                    let result = Reader::new(&mut transport, Some(identity))
                        .request(action)
                        .await;
                    state.bindings.invalidate(changed);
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

    /// A path's directional control is visible in the text covered by the digest.
    #[test]
    fn binding_prompt_escapes_directional_control_in_path() {
        let mut facts = Facts::live();
        let path = "/fixture/a\u{202e}b";
        facts.worktree.as_mut().unwrap().worktree_root = path.into();
        let prompt = facts.prepare(false).prompt;
        assert!(
            prompt
                .text
                .contains(r#""worktree_root": "/fixture/a\u{202e}b""#)
        );
        assert!(!prompt.text.contains('\u{202e}'));
        assert_eq!(prompt.digest, Prompt::digest_of(&prompt.text));

        facts.worktree.as_mut().unwrap().worktree_root = r"/fixture/a\u{202e}b".into();
        assert_ne!(prompt.digest, facts.prepare(false).prompt.digest);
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

    fn live_binding(terminal_id: &str, version: u64) -> TerminalBinding {
        TerminalBinding {
            id: BindingId::new(),
            version,
            project_id: ProjectId::new(),
            goal: None,
            issue: Some(u64::MAX),
            target: target(terminal_id),
            worktree: Facts::live().worktree.unwrap(),
            state: TerminalBindingState::Live,
            confirmed_at: 0,
            updated_at: 0,
        }
    }

    /// The state and reason one terminal shows from the published index.
    fn shown(display: &Display, terminal_id: &str) -> Option<(String, String)> {
        let index = display.snapshot();
        let missing = Lookup::Missing("target_not_observed");
        let (_, view) = index.associate(&target(terminal_id), false, missing, &Current::default());
        view.map(|view| {
            let brief = view.brief;
            (
                brief["state"].as_str().unwrap().to_owned(),
                brief["reason"].as_str().unwrap_or_default().to_owned(),
            )
        })
    }

    fn pair(state: &str, reason: &str) -> Option<(String, String)> {
        Some((state.to_owned(), reason.to_owned()))
    }

    // B2 r1 M4/M5 mutations, each failing this test: start from an index
    // that reads as complete; publish an empty index when a read fails
    // (`fail` replacing the rows) or show a row of an unavailable list as
    // none or stale; empty every row on a commit instead of marking the
    // changed one, or mark none; let a read that began before a commit
    // replace it. B2 r1 M8 mutation: send the stored Issue as a number.
    #[test]
    fn a_failed_read_or_a_commit_shows_unknown_never_none() {
        let display = Display::default();
        assert_eq!(shown(&display, "first"), pair("unknown", LIST_NOT_READ));

        let complete = || {
            let mut index = DisplayIndex::default();
            index.insert(live_binding("first", 3)).unwrap();
            index.insert(live_binding("second", 4)).unwrap();
            index
        };
        display.publish(display.begin(), complete());
        assert_eq!(shown(&display, "first"), pair("stale", "target_unverified"));
        assert_eq!(shown(&display, "third"), None);
        let index = display.snapshot();
        let missing = Lookup::Missing("target_not_observed");
        let view = index
            .associate(&target("first"), false, missing, &Current::default())
            .1
            .unwrap();
        // An Issue keeps every digit of a u64 in both views.
        assert_eq!(view.brief["old"]["issue"], u64::MAX.to_string());
        assert_eq!(view.full["old"]["issue"], u64::MAX.to_string());
        assert_eq!(view.brief["detail"], assoc::BYTE_LIMIT);

        display.fail(LIST_UNAVAILABLE);
        assert_eq!(shown(&display, "first"), pair("unknown", LIST_UNAVAILABLE));
        assert_eq!(shown(&display, "third"), pair("unknown", LIST_UNAVAILABLE));
        let index = display.snapshot();
        let rows: Vec<_> = index.unobserved(&HashSet::new(), false).collect();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.full["state"], "unknown");
            assert_eq!(row.full["old"]["issue"], u64::MAX.to_string());
        }

        display.publish(display.begin(), complete());
        let began = display.begin();
        display.invalidate(target("first").target_key().unwrap());
        assert_eq!(shown(&display, "first"), pair("unknown", ROW_CHANGED));
        assert_eq!(
            shown(&display, "second"),
            pair("stale", "target_unverified")
        );
        assert_eq!(shown(&display, "third"), None);
        // A read that began before the commit does not replace its mark.
        display.publish(began, complete());
        assert_eq!(shown(&display, "first"), pair("unknown", ROW_CHANGED));
        display.publish(display.begin(), complete());
        assert_eq!(shown(&display, "first"), pair("stale", "target_unverified"));
    }

    // B2 r3 M4 mutations, each failing this test: return `false` (never
    // partial) when a row does not fit, so the page treats a cut list as
    // complete and drops the omitted rows' Goal and Issue; or report a list
    // that fits as partial.
    #[test]
    fn stale_ghostty_marks_a_list_cut_at_the_byte_limit_as_partial() {
        let mut index = DisplayIndex::default();
        for terminal in ["first", "second", "third"] {
            index.insert(live_binding(terminal, 1)).unwrap();
        }
        let (rows, partial) = index.stale_ghostty(&HashSet::new(), COCKPIT_OVERVIEW_PAGE_BYTES);
        assert_eq!(rows.len(), 3);
        assert!(!partial, "a list that fits is complete");

        let one = rows[0].to_string().len() + 1;
        let (rows, partial) = index.stale_ghostty(&HashSet::new(), one);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(partial, "a list cut at the byte limit is partial");

        let (rows, partial) = index.stale_ghostty(&HashSet::new(), 0);
        assert!(rows.is_empty());
        assert!(partial, "a list with no room is partial");
    }

    // B2 r3 M4 mutations, each failing this test: drop the partial mark from
    // a Discover refusal (`stale_bindings_partial` never set, or not
    // serialised), so the page cannot tell a cut list from a complete one;
    // serialise the mark on a list that fits.
    #[test]
    fn a_discover_refusal_cut_at_the_byte_limit_says_partial() {
        use crate::cockpit::ghostty::DiscoverRefusal;

        let refused = |count: usize| -> Value {
            let mut index = DisplayIndex::default();
            for n in 0..count {
                index.insert(live_binding(&format!("t{n}"), 1)).unwrap();
            }
            let display = Display::default();
            display.publish_fixture(index);
            let mut refusal = DiscoverRefusal::from(Refusal::Unavailable);
            refusal.show_stale_bindings(&display);
            serde_json::to_value(&refusal).unwrap()
        };
        let small = refused(2);
        assert_eq!(small["stale_bindings"].as_array().unwrap().len(), 2);
        assert!(small.get("stale_bindings_partial").is_none(), "{small}");

        // Each brief row is well over 100 bytes, so this many cannot fit.
        let count = COCKPIT_OVERVIEW_PAGE_BYTES / 100;
        let cut = refused(count);
        let rows = cut["stale_bindings"].as_array().unwrap().len();
        assert!(rows > 0 && rows < count, "{rows} of {count}");
        assert_eq!(cut["stale_bindings_partial"], true);
    }

    struct Facts {
        project: ProjectId,
        project_version: u64,
        goal: TerminalBindingGoal,
        binding_id: BindingId,
        target: Option<TerminalBindingTarget>,
        worktree: Option<WorktreeKey>,
        /// What an Unbind shows instead of `worktree` when its key is unknown.
        unknown: Option<BindingWorktree>,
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
                unknown: None,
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
                    worktree: self
                        .unknown
                        .clone()
                        .or_else(|| self.worktree.clone().map(BindingWorktree::Key)),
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

    // Rule 1 mutations: print a bare "unknown" for a live target's unknown
    // worktree, or leave the reported or the canonical working directory out
    // of the text. A move between two directories whose key is unknown then
    // keeps the digest and the Clear goes out.
    #[tokio::test]
    async fn unbind_confirm_unknown_worktree_carries_the_observed_directory() {
        let unknown = |reported: &str, canonical: Option<&str>| BindingWorktree::Unknown {
            unknown: assoc::BUSY,
            reported_cwd: Some(reported.into()),
            cwd: canonical.map_or(
                Canonical::Unreadable {
                    unreadable: assoc::BUSY,
                },
                |path| Canonical::Path(path.into()),
            ),
            git_location: None,
        };
        let cases = [
            (unknown("/a", None), unknown("/b", None), true),
            (
                unknown("/alias", Some("/a")),
                unknown("/alias", Some("/b")),
                true,
            ),
            (unknown("/a", Some("/a")), unknown("/a", Some("/a")), false),
        ];
        for (shown, observed, changed) in cases {
            let mut facts = Facts::live();
            facts.unknown = Some(shown);
            let before = facts.prepare(true);
            let text = before.prompt.text.clone();
            assert!(text.contains("\"reported_cwd\": "), "{text}");
            assert!(!text.contains("\"worktree\": \"unknown\""), "{text}");
            let digest = before.prompt.digest.clone();
            facts.unknown = Some(observed);
            let sent = Cell::new(0);
            let result = before
                .confirmed(&digest, async { Ok(facts.prepare(true)) }, async |_, _| {
                    sent.set(sent.get() + 1);
                    Ok(())
                })
                .await;
            assert_eq!(result.is_err(), changed, "{text}");
            assert_eq!(sent.get(), usize::from(!changed));
        }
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
        use super::rrxd_fixture::Rrxd;
        use crate::cockpit::{ghostty, local_socket::Reply, tmux};

        let mut rrxd = Rrxd::start().await;
        let mut target = target("fixture-terminal");
        let TerminalBindingTarget::Ghostty { generation, .. } = &mut target else {
            unreachable!()
        };
        generation.pid = 7; // The fake process scan sees only the newer generation.
        let (id, version) = rrxd.set(target).await;
        let fixture = ghostty::Fixture::proven(&[]);
        rrxd.serve(State::with_terminals(
            tmux::Adapter::product().unwrap(),
            fixture.adapter(),
        ))
        .await;

        let reply = rrxd
            .unbind(id, version, |prompt| {
                assert!(prompt.text.contains("\"target\": \"gone\""));
                rrxd.rename();
            })
            .await;
        assert!(matches!(reply, Reply::BindingRefused { reason } if reason == CHANGED));
        assert_eq!(rrxd.clears(), 0);

        // The same binding ID/version is still Live. A new confirmation now
        // prints the new Project version and permits the same record to clear.
        let reply = rrxd
            .unbind(id, version, |prompt| {
                let printed: Value = serde_json::from_str(&prompt.text).unwrap();
                assert_eq!(printed["project_version"], rrxd.project_version());
            })
            .await;
        assert!(matches!(
            reply,
            Reply::BindingChanged { id: cleared, version: bumped, state: TerminalBindingState::Cleared }
                if cleared == id && bumped == version + 1
        ));
        assert_eq!(rrxd.clears(), 1);
        assert_eq!(fixture.calls(), 0);
    }

    // Consent mutations (Ghostty): skip the consent check before the
    // re-observation's List, or map its refusal to `target_unavailable`.
    #[tokio::test]
    async fn unbind_reports_missing_ghostty_consent_without_a_list() {
        use super::rrxd_fixture::Rrxd;
        use crate::cockpit::{ghostty, local_socket::Reply, tmux};

        let mut rrxd = Rrxd::start().await;
        let fixture = ghostty::Fixture::proven(&[ghostty::LISTED]);
        let (id, version) = rrxd.set(fixture.binding_target("fixture-terminal")).await;
        rrxd.serve(State::with_terminals(
            tmux::Adapter::product().unwrap(),
            fixture.adapter(),
        ))
        .await;
        fixture.discover_token();
        fixture.deny_consent();
        let reply = rrxd.unbind(id, version, |_| {}).await;
        assert!(matches!(
            &reply,
            Reply::BindingRefused { reason } if reason == "consent_required"
        ));
        assert_eq!(rrxd.clears(), 0);
        assert_eq!(fixture.calls(), 1);
    }

    // Rule 2 mutations (Ghostty): report gone when the scan omits a live
    // generation whose executable it could not read, so a Clear goes out;
    // or refuse a generation whose process really ended, so none does.
    #[tokio::test]
    async fn unbind_clears_a_ghostty_target_only_when_its_process_ended() {
        use super::rrxd_fixture::Rrxd;
        use crate::cockpit::{ghostty, local_socket::Reply, tmux};

        let mut rrxd = Rrxd::start().await;
        let fixture = ghostty::Fixture::proven(&[]);
        let (id, version) = rrxd.set(fixture.binding_target("fixture-terminal")).await;
        rrxd.serve(State::with_terminals(
            tmux::Adapter::product().unwrap(),
            fixture.adapter(),
        ))
        .await;
        // The scan lists no Ghostty: its executable could not be read.
        fixture.scans(Vec::new());
        fixture.stored_process(Ok(true));
        for _ in 0..2 {
            let reply = rrxd.unbind(id, version, |_| {}).await;
            assert!(matches!(
                &reply,
                Reply::BindingRefused { reason } if reason == "target_unreadable"
            ));
        }
        assert_eq!(rrxd.clears(), 0);

        // Control: the process ended. Both observations say gone.
        fixture.stored_process(Ok(false));
        let reply = rrxd
            .unbind(id, version, |prompt| {
                assert!(prompt.text.contains("\"target\": \"gone\""));
            })
            .await;
        assert!(matches!(reply, Reply::BindingChanged { id: cleared, .. } if cleared == id));
        assert_eq!(rrxd.clears(), 1);
        assert_eq!(fixture.calls(), 0);
    }

    // B2 r2 M1 mutation: drop the location Git returned from an unknown
    // worktree (`git_location: None` for a probe whose base history was not
    // read in `Classifier::binding_key`). The worktree replaced at the same
    // path then prints the same text, the digest holds and the Clear goes out.
    #[tokio::test]
    async fn unbind_refuses_a_same_path_worktree_swap_without_history() {
        use super::rrxd_fixture::Rrxd;
        use crate::cockpit::{ghostty, local_socket::Reply, tmux};

        let mut rrxd = Rrxd::start().await;
        let cwd = rrxd.root().join("w");
        rrxd.git_init(&cwd);
        let listed = serde_json::to_vec(&json!({
            "status": "ok",
            "terminals": [{"id": "fixture-terminal", "title": "Fixture", "cwd": cwd}],
        }))
        .unwrap();
        let listed: &'static [u8] = listed.leak();
        // One Discover, then two observations for each of two confirmations.
        let fixture = ghostty::Fixture::proven(&[listed; 5]);
        let (id, version) = rrxd.set(fixture.binding_target("fixture-terminal")).await;
        rrxd.serve(State::with_terminals(
            tmux::Adapter::product().unwrap(),
            fixture.adapter(),
        ))
        .await;
        fixture.discover_token();

        let reply = rrxd
            .unbind(id, version, |prompt| {
                let printed: Value = serde_json::from_str(&prompt.text).unwrap();
                let worktree = &printed["worktree"];
                assert_eq!(worktree["unknown"], "git_history_unavailable", "{printed}");
                assert_eq!(
                    worktree["git_location"]["worktree_root"],
                    json!(cwd.canonicalize().unwrap()),
                    "{printed}"
                );
                assert!(worktree["git_location"]["root_ino"].is_u64(), "{printed}");
                // Another repository takes the same path. Both directories
                // exist at once, so the new root has another inode.
                let next = rrxd.root().join("w-next");
                rrxd.git_init(&next);
                std::fs::rename(&cwd, rrxd.root().join("w-old")).unwrap();
                std::fs::rename(&next, &cwd).unwrap();
            })
            .await;
        assert!(matches!(&reply, Reply::BindingRefused { reason } if reason == CHANGED));
        assert_eq!(rrxd.clears(), 0);

        // Control: the old row is still Live at the same version, and a
        // confirmation that sees no change clears exactly it.
        let reply = rrxd.unbind(id, version, |_| {}).await;
        assert!(matches!(
            reply,
            Reply::BindingChanged { id: cleared, version: bumped, state: TerminalBindingState::Cleared }
                if cleared == id && bumped == version + 1
        ));
        assert_eq!(rrxd.clears(), 1);
    }

    // Rule 6 mutation: give bind/unbind a classifier of their own instead
    // of the one the terminal polls use.
    #[tokio::test]
    async fn confirmations_share_the_terminal_polls_classifier() {
        use crate::cockpit::{local_socket::LocalSocket, projection::OverviewClient};

        let directory = tempfile::Builder::new()
            .prefix("c")
            .rand_bytes(3)
            .tempdir()
            .unwrap();
        let local = LocalSocket::bind(&directory.path().join("r"))
            .await
            .unwrap();
        let overview = OverviewClient::channel().0.with_classifier_of(&local);
        assert!(overview.classifier_is(&local.classifier()));
        let other = Control::new(
            directory.path().join("r"),
            Classifier::new(directory.path().into()),
        );
        assert!(!overview.classifier_is(&other.classifier()));
    }
}

#[cfg(test)]
pub(in crate::cockpit) mod rrxd_fixture {
    use super::*;
    use crate::{
        adapter::SharedStore,
        cli::{client, endpoint::ControlEndpoint, transport},
        cockpit::local_socket::{self, BindingAnswer, LocalSocket, Reply, Request},
        config::Config,
        domain::Project,
        execution::RuntimeOwner,
        runtime::{Runtime, control::ControlRequest},
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::{io::BufReader, task::JoinHandle};

    /// A Store with one Registered Project, an rrxd that answers for it and
    /// counts every Clear it receives, and the cockpit's local socket.
    pub(in crate::cockpit) struct Rrxd {
        _directory: tempfile::TempDir,
        path: PathBuf,
        project: Mutex<Project>,
        store: SharedStore,
        worktree: WorktreeKey,
        clears: Arc<AtomicUsize>,
        tasks: Vec<JoinHandle<()>>,
    }

    impl Rrxd {
        pub(in crate::cockpit) async fn start() -> Self {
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
                serde_json::to_string(&(&worktree.common_dir, &worktree.base_root_commits))
                    .unwrap(),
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
            Self {
                _directory: directory,
                path,
                project: Mutex::new(project),
                store,
                worktree,
                clears,
                tasks: vec![rrxd],
            }
        }

        /// A Live binding of the Project for `target`.
        pub(in crate::cockpit) async fn set(
            &self,
            target: TerminalBindingTarget,
        ) -> (BindingId, u64) {
            let project = self.project.lock().unwrap().clone();
            let ControlResponse::TerminalBindingChanged {
                id,
                version,
                state: TerminalBindingState::Live,
            } = client::request(
                &self.path,
                ControlAction::TerminalBindingSet {
                    project: project.id,
                    expected_project_version: project.version,
                    goal: None,
                    issue: None,
                    target,
                    worktree: self.worktree.clone(),
                    expected: TerminalBindingExpected::Absent {},
                },
            )
            .await
            .unwrap()
            else {
                panic!("fixture binding must be Live");
            };
            (id, version)
        }

        /// Serve the cockpit's local socket over `state`.
        pub(in crate::cockpit) async fn serve(&mut self, state: Arc<State>) {
            let socket = LocalSocket::bind_for_test(&self.path).await.unwrap();
            self.tasks.push(tokio::spawn(async move {
                let _ = socket.run(0, &state).await;
            }));
        }

        pub(in crate::cockpit) fn clears(&self) -> usize {
            self.clears.load(Ordering::SeqCst)
        }

        pub(in crate::cockpit) fn project_version(&self) -> u64 {
            self.project.lock().unwrap().version
        }

        /// The canonical root of the Registered Project.
        pub(in crate::cockpit) fn root(&self) -> PathBuf {
            self.worktree.worktree_root.clone()
        }

        /// A new Git repository at `path` (inside the Project root) with no
        /// commit, so no base history can be read from it.
        pub(in crate::cockpit) fn git_init(&self, path: &std::path::Path) {
            let mut command = std::process::Command::new("/usr/bin/git");
            command
                .current_dir("/")
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", self.root())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(["init", "--quiet"])
                .arg(path);
            let output = rrx_spawn_hygiene::output_std(command).unwrap();
            assert!(
                output.status.success(),
                "fixture git init: {}",
                output.status
            );
        }

        /// Change the Project, which bumps its version.
        pub(in crate::cockpit) fn rename(&self) {
            let mut project = self.project.lock().unwrap();
            project.name = format!("{}-renamed", project.name);
            self.store
                .lock()
                .unwrap()
                .put_project(&mut project)
                .unwrap();
        }

        /// One `rrx cockpit unbind`: the reply to the request, or, after a
        /// confirmation, `between` runs and the reply to its digest follows.
        pub(in crate::cockpit) async fn unbind(
            &self,
            id: BindingId,
            expected: u64,
            between: impl FnOnce(&Prompt),
        ) -> Reply {
            let mut peer = local_socket::connect(&self.path, &Request::Unbind { id, expected })
                .await
                .unwrap();
            let prompt = match local_socket::receive_binding(&mut peer).await.unwrap() {
                Reply::ConfirmBinding { prompt } => prompt,
                reply => return reply,
            };
            between(&prompt);
            local_socket::send(
                &mut peer,
                &BindingAnswer {
                    digest: prompt.digest,
                },
            )
            .await
            .unwrap();
            local_socket::receive_binding(&mut peer).await.unwrap()
        }
    }

    impl Drop for Rrxd {
        fn drop(&mut self) {
            for task in &self.tasks {
                task.abort();
            }
        }
    }
}
