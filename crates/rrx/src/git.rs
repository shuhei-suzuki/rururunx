//! Scoped Git operations and durable advisory locks. Native Git guards remain authoritative.
use crate::{domain::*, state::Store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeLock {
    pub active: bool,
    pub revision: String,
    pub worktree: PathBuf,
    pub branch: String,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct WorktreeStatus {
    pub worktree: PathBuf,
    pub branch: String,
    pub revision: String,
    /// Includes ignored files: cleanup must not silently remove build/user artifacts.
    pub dirty: bool,
}

/// Observed Git metadata, validated identically by synchronous management and
/// bounded asynchronous adapter preflight. Collectors must use native Git.
pub struct WorktreeOwnershipFacts {
    pub source_top: PathBuf,
    pub source_git_dir: PathBuf,
    pub source_common: PathBuf,
    pub source_roots: Vec<String>,
    pub task_top: PathBuf,
    pub task_common: PathBuf,
    pub branch: String,
    pub revision: String,
}

pub fn validate_worktree_ownership(
    project: &Project,
    task: &Task,
    facts: WorktreeOwnershipFacts,
) -> Result<WorktreeStatus> {
    let root = project.root.canonicalize()?;
    ensure!(
        root == project.root && facts.source_top.canonicalize()? == root,
        "Project root must be exact canonical Git top-level"
    );
    let common = facts.source_common.canonicalize()?;
    ensure!(
        facts.source_git_dir.canonicalize()? == common,
        "Project source root cannot be a linked worktree"
    );
    let mut roots = facts.source_roots;
    roots.sort();
    ensure!(
        !roots.is_empty()
            && serde_json::to_string(&(common.clone(), roots))? == project.repository_identity,
        "Project repository identity changed"
    );
    ensure!(task.project_id == project.id, "foreign Task Project");
    let ns = namespace(project, &root)?;
    let path = task.worktree.as_ref().context("task has no worktree")?;
    ensure!(
        path.parent() == Some(ns.as_path()) && path.canonicalize()? == *path,
        "task path must be canonical direct child of namespace"
    );
    ensure!(
        facts.task_top.canonicalize()? == *path && *path != root,
        "Task must use exact independent worktree"
    );
    ensure!(
        facts.task_common.canonicalize()? == common,
        "Task worktree belongs to another repository"
    );
    protect_branch(&facts.branch, &project.base_branch)?;
    ensure!(
        task.branch.as_deref() == Some(facts.branch.as_str()),
        "task branch mismatch"
    );
    ensure!(
        !facts.revision.trim().is_empty(),
        "missing worktree revision"
    );
    Ok(WorktreeStatus {
        worktree: path.clone(),
        branch: facts.branch,
        revision: facts.revision,
        dirty: false,
    })
}

pub struct WorktreeManager;
impl WorktreeManager {
    pub fn create(store: &mut Store, task_id: TaskId) -> Result<WorktreeStatus> {
        let mut task = store.legacy_worktree_task(task_id)?;
        let project = project(store, &task)?;
        let root = project_root(&project)?;
        ensure!(
            task.worktree.is_none() && task.branch.is_none(),
            "task already has a worktree binding; reconcile existing intent instead"
        );
        ensure_no_executor(store, &task.scope())?;
        ensure_no_lock(store, &task.scope())?;
        let suffix = task
            .issue
            .map(|n| format!("issue-{n}"))
            .unwrap_or_else(|| format!("task-{}", task.id));
        let branch = format!("feature/{suffix}");
        protect_branch(&branch, &project.base_branch)?;
        git(&root, &["check-ref-format", "--branch", &branch])?;
        git(
            &root,
            &[
                "show-ref",
                "--verify",
                &format!("refs/heads/{}", project.base_branch),
            ],
        )?;
        ensure!(
            !git_success(
                &root,
                &[
                    "show-ref",
                    "--quiet",
                    "--verify",
                    &format!("refs/heads/{branch}")
                ]
            )?,
            "branch already exists"
        );
        let namespace = namespace(&project, &root)?;
        let path = namespace.join(suffix);
        ensure!(
            !path.exists() && path.symlink_metadata().is_err(),
            "worktree path already exists"
        );
        // Persist intent before Git/hook side effects. Never erase a failed hook's worktree.
        task.worktree = Some(path.clone());
        task.branch = Some(branch.clone());
        store.put_task(&mut task)?;
        store.audit(
            &task.scope(),
            "worktree.create_intent",
            json!({"path":path,"branch":branch}),
        )?;
        let base_revision = git_text(
            &root,
            &["rev-parse", &format!("refs/heads/{}", project.base_branch)],
        )?;
        let mut reservation = Record::new(
            task.scope(),
            RecordKind::WorktreeLock,
            serde_json::to_value(WorktreeLock {
                active: true,
                revision: base_revision,
                worktree: path.clone(),
                branch: branch.clone(),
                reason: "worktree creation".into(),
            })?,
        );
        store.put_record(&mut reservation)?;
        std::fs::create_dir_all(&namespace)?;
        git(
            &root,
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                text_path(&path)?,
                &format!("refs/heads/{}", project.base_branch),
            ],
        )?;
        let status = Self::status(store, task_id)?;
        release(store, &mut reservation)?;
        store.audit(
            &task.scope(),
            "worktree.created",
            serde_json::to_value(&status)?,
        )?;
        Ok(status)
    }

    pub fn status(store: &Store, task_id: TaskId) -> Result<WorktreeStatus> {
        let task = store.legacy_worktree_task(task_id)?;
        let project = project(store, &task)?;
        owned_status(&project, &task)
    }

    /// Call before every runtime-controlled mutating operation, including continuation.
    pub fn ensure_mutation_allowed(store: &Store, task_id: TaskId) -> Result<WorktreeStatus> {
        let task = store.legacy_worktree_task(task_id)?;
        ensure_no_lock(store, &task.scope())?;
        let project = project(store, &task)?;
        owned_status(&project, &task)
    }

    pub fn lock_review(
        store: &mut Store,
        task_id: TaskId,
        expected_revision: &str,
        reason: &str,
    ) -> Result<RecordId> {
        ensure!(!reason.trim().is_empty(), "lock reason required");
        let task = store.legacy_worktree_task(task_id)?;
        let project = project(store, &task)?;
        let status = owned_status(&project, &task)?;
        ensure!(!status.dirty, "review requires a clean worktree");
        ensure!(
            status.revision == expected_revision,
            "review revision changed"
        );
        let lock = WorktreeLock {
            active: true,
            revision: status.revision,
            worktree: status.worktree,
            branch: status.branch,
            reason: reason.into(),
        };
        let mut record = Record::new(
            task.scope(),
            RecordKind::WorktreeLock,
            serde_json::to_value(lock)?,
        );
        // Store checks sessions/locks under the same SQLite write transaction as reservation.
        store.put_record(&mut record)?;
        if let Err(error) = Self::verify_review(store, record.id) {
            release(store, &mut record).with_context(|| {
                format!(
                    "failed to release provisional lock {} after verification failed: {error}",
                    record.id
                )
            })?;
            store.audit(
                &task.scope(),
                "worktree.lock_acquisition_failed",
                json!({"lock_id":record.id,"error":error.to_string()}),
            )?;
            return Err(error);
        }
        Ok(record.id)
    }

    pub fn verify_review(store: &Store, lock_id: RecordId) -> Result<WorktreeStatus> {
        let record = store.record(lock_id)?.context("unknown review lock")?;
        let task =
            store.legacy_worktree_task(record.scope.task_id.context("lock needs Task scope")?)?;
        verify_review_snapshot(store, &record, &task)
    }

    pub fn unlock_review(store: &mut Store, lock_id: RecordId) -> Result<()> {
        let mut record = store.record(lock_id)?.context("unknown review lock")?;
        let task =
            store.legacy_worktree_task(record.scope.task_id.context("lock needs Task scope")?)?;
        ensure!(
            record.scope == task.scope(),
            "review lock Task scope differs"
        );
        ensure!(
            record.kind == RecordKind::WorktreeLock,
            "not a worktree lock"
        );
        let mut lock: WorktreeLock = serde_json::from_value(record.data.clone())?;
        // Verify this same admitted Task snapshot before release.
        verify_review_snapshot(store, &record, &task)?;
        lock.active = false;
        record.data = serde_json::to_value(lock)?;
        store.put_record(&mut record)
    }

    /// Only clean, merged, task-owned worktrees can be removed. Binding remains as provenance.
    pub fn cleanup(store: &mut Store, task_id: TaskId) -> Result<()> {
        let task = store.legacy_worktree_task(task_id)?;
        ensure_no_executor(store, &task.scope())?;
        ensure_no_lock(store, &task.scope())?;
        let project = project(store, &task)?;
        let status = owned_status(&project, &task)?;
        ensure!(
            !status.dirty,
            "refusing cleanup of dirty/ignored worktree files"
        );
        let root = project_root(&project)?;
        ensure!(
            git_success(
                &root,
                &[
                    "merge-base",
                    "--is-ancestor",
                    &status.revision,
                    &format!("refs/heads/{}", project.base_branch)
                ]
            )?,
            "task branch is not merged into project base"
        );
        // Native branch -d uses upstream when set, otherwise root HEAD. Check it first.
        let upstream = run(command(
            &root,
            &[
                "rev-parse",
                "--verify",
                &format!("{}@{{upstream}}", status.branch),
            ],
        )?)?;
        let delete_target = if upstream.status.success() {
            String::from_utf8(upstream.stdout)?.trim().to_owned()
        } else {
            git_text(&root, &["rev-parse", "HEAD"])?
        };
        ensure!(
            git_success(
                &root,
                &[
                    "merge-base",
                    "--is-ancestor",
                    &status.revision,
                    &delete_target
                ]
            )?,
            "native branch deletion would reject task revision"
        );
        let lock_id = Self::lock_review(store, task_id, &status.revision, "worktree cleanup")?;
        Self::verify_review(store, lock_id)?;
        store.audit(
            &task.scope(),
            "worktree.cleanup_intent",
            serde_json::to_value(&status)?,
        )?;
        git(&root, &["worktree", "remove", text_path(&status.worktree)?])?;
        git(&root, &["branch", "-d", &status.branch])?;
        let mut reservation = store.record(lock_id)?.context("cleanup lock disappeared")?;
        release(store, &mut reservation)?;
        store.audit(
            &task.scope(),
            "worktree.cleaned",
            serde_json::to_value(&status)?,
        )?;
        Ok(())
    }
}

fn verify_review_snapshot(store: &Store, record: &Record, task: &Task) -> Result<WorktreeStatus> {
    ensure!(
        record.scope == task.scope(),
        "review lock Task scope differs"
    );
    ensure!(
        record.kind == RecordKind::WorktreeLock,
        "not a worktree lock"
    );
    let lock: WorktreeLock = serde_json::from_value(record.data.clone())?;
    ensure!(lock.active, "review lock is inactive");
    let project = project(store, task)?;
    let status = owned_status(&project, task)?;
    ensure!(
        status.worktree == lock.worktree
            && status.branch == lock.branch
            && status.revision == lock.revision
            && !status.dirty,
        "immutable review worktree changed externally"
    );
    Ok(status)
}

fn release(store: &mut Store, record: &mut Record) -> Result<()> {
    let mut lock: WorktreeLock = serde_json::from_value(record.data.clone())?;
    lock.active = false;
    record.data = serde_json::to_value(lock)?;
    store.put_record(record)
}

pub(crate) fn executor_reserved(session: &Session) -> bool {
    session.role == SessionRole::Executor
        && matches!(
            session.state,
            SessionState::Starting
                | SessionState::Running
                | SessionState::WaitingApproval
                | SessionState::WaitingHuman
                | SessionState::Lost
        )
}
fn ensure_no_executor(store: &Store, scope: &Scope) -> Result<()> {
    for record in store.records(scope, RecordKind::Session)? {
        let session: Session = serde_json::from_value(record.data)?;
        ensure!(
            !executor_reserved(&session),
            "executor is reserved/live; reconcile stale sessions before Git changes"
        );
    }
    Ok(())
}
fn ensure_no_lock(store: &Store, scope: &Scope) -> Result<()> {
    for record in store.records(scope, RecordKind::WorktreeLock)? {
        let lock: WorktreeLock = serde_json::from_value(record.data)?;
        ensure!(!lock.active, "worktree is locked for immutable review");
    }
    Ok(())
}
fn project(store: &Store, task: &Task) -> Result<Project> {
    let project = store.project(task.project_id)?.context("unknown project")?;
    ensure!(
        project.state == ProjectState::Registered,
        "project is not registered/active"
    );
    let goal = store.goal(task.goal_id)?.context("unknown goal")?;
    ensure!(goal.project_id == project.id, "foreign goal");
    Ok(project)
}
fn project_root(project: &Project) -> Result<PathBuf> {
    let root = project.root.canonicalize()?;
    ensure!(root == project.root, "project root must be canonical");
    let git_root =
        PathBuf::from(git_text(&root, &["rev-parse", "--show-toplevel"])?).canonicalize()?;
    ensure!(git_root == root, "project root must be exact Git top-level");
    ensure!(
        repository_identity(&root, &project.base_branch)? == project.repository_identity,
        "Project repository identity changed"
    );
    Ok(root)
}

/// Registry identity: canonical primary common-dir plus configured base's root commits.
/// Missing/moved/replaced or rewritten repositories require explicit reconciliation.
pub fn repository_identity(root: &Path, base_branch: &str) -> Result<String> {
    git(root, &["check-ref-format", "--branch", base_branch])?;
    let resolve = |arg| -> Result<PathBuf> {
        Ok(PathBuf::from(git_text(
            root,
            &["rev-parse", "--path-format=absolute", arg],
        )?)
        .canonicalize()?)
    };
    let common = resolve("--git-common-dir")?;
    ensure!(
        resolve("--git-dir")? == common,
        "Project source root cannot be a linked worktree"
    );
    let roots = git_text(
        root,
        &[
            "rev-list",
            "--max-parents=0",
            &format!("refs/heads/{base_branch}"),
        ],
    )?;
    encode_repository_identity(&common, &roots)
}

pub(crate) fn encode_repository_identity(common: &Path, roots: &str) -> Result<String> {
    let mut roots: Vec<_> = roots.lines().collect();
    roots.sort();
    ensure!(!roots.is_empty(), "repository has no base history");
    Ok(serde_json::to_string(&(common, roots))?)
}
fn namespace(project: &Project, root: &Path) -> Result<PathBuf> {
    let path = &project.worktree_root;
    let (common, _): (PathBuf, Vec<String>) = serde_json::from_str(&project.repository_identity)?;
    ensure!(
        !path.starts_with(&common) && !common.starts_with(path),
        "Task namespace overlaps Git metadata"
    );
    ensure!(
        !path.starts_with(root.join(".git")),
        "worktree namespace cannot use Git metadata"
    );
    ensure!(
        path.is_absolute() && path.starts_with(root) && path != root,
        "worktree namespace must be below project root"
    );
    ensure!(
        path.components().all(|c| !matches!(
            c,
            std::path::Component::ParentDir | std::path::Component::CurDir
        )),
        "non-normal worktree namespace"
    );
    let mut ancestor = path.as_path();
    while !ancestor.exists() {
        ancestor = ancestor
            .parent()
            .context("namespace has no existing parent")?;
    }
    ensure!(
        ancestor.canonicalize()? == ancestor,
        "symlink worktree namespace rejected"
    );
    Ok(path.clone())
}
fn owned_status(project: &Project, task: &Task) -> Result<WorktreeStatus> {
    let root = project_root(project)?;
    let ns = namespace(project, &root)?;
    let path = task.worktree.as_ref().context("task has no worktree")?;
    ensure!(
        path.parent() == Some(ns.as_path()),
        "task path outside project worktree namespace"
    );
    ensure!(path.canonicalize()? == *path, "symlink task path rejected");
    let top = PathBuf::from(git_text(path, &["rev-parse", "--show-toplevel"])?).canonicalize()?;
    ensure!(
        top == *path && top != root,
        "task must use exact independent worktree"
    );
    let common = |cwd: &Path| -> Result<PathBuf> {
        Ok(PathBuf::from(git_text(
            cwd,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?)
        .canonicalize()?)
    };
    ensure!(
        common(path)? == common(&root)?,
        "task worktree belongs to another repository"
    );
    let branch = git_text(path, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    let revision = git_text(path, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    // project_root has just verified these source facts against native Git.
    let (source_common, source_roots): (PathBuf, Vec<String>) =
        serde_json::from_str(&project.repository_identity)?;
    let mut status = validate_worktree_ownership(
        project,
        task,
        WorktreeOwnershipFacts {
            source_top: root.clone(),
            source_git_dir: source_common.clone(),
            source_common,
            source_roots,
            task_top: top,
            task_common: common(path)?,
            branch,
            revision,
        },
    )?;
    let dirty = !git(
        path,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
        ],
    )?
    .stdout
    .is_empty();
    status.dirty = dirty;
    Ok(status)
}
fn protect_branch(branch: &str, base: &str) -> Result<()> {
    ensure!(
        branch != "main" && branch != "master" && branch != base,
        "protected branch cannot be used for development"
    );
    Ok(())
}
fn text_path(path: &Path) -> Result<&str> {
    path.to_str().context("Git path is not UTF-8")
}
/// Runtime/native configuration is authoritative for all Git ownership collectors.
pub(crate) fn native_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    const ROUTING: &[&str] = &[
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_CEILING_DIRECTORIES",
        "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    ];
    std::env::vars_os()
        .filter(|(name, _)| !ROUTING.iter().any(|route| name == route))
        .collect()
}
fn command(cwd: &Path, args: &[&str]) -> Result<Command> {
    let executable = crate::adapter::resolve_executable("git")
        .map_err(|e| anyhow::anyhow!("native Git unavailable: {e:?}"))?;
    let mut cmd = Command::new(executable);
    cmd.current_dir(cwd)
        .args(args)
        .env_clear()
        .envs(native_environment());
    Ok(cmd)
}

/// S3 D5: the Git children of one bounded Project preflight. Each child runs
/// in its own process group, registered here while it runs, so a timeout or
/// a Runtime stop can kill every group; the blocking caller reaps its own
/// child (`wait_with_output`) before the preflight task can join.
#[derive(Default)]
pub(crate) struct PreflightGroups {
    state: std::sync::Mutex<PreflightGroupsState>,
    /// Children spawned and not yet reaped.
    unreaped: std::sync::atomic::AtomicUsize,
}
#[derive(Default)]
struct PreflightGroupsState {
    cancelled: bool,
    live: std::collections::BTreeSet<i32>,
    /// Groups whose leader was reaped but which were not seen empty within
    /// the bound (Sol 6080740320 M3); still owned, never counted as reaped.
    lingering: std::collections::BTreeSet<i32>,
}
impl PreflightGroups {
    /// Refuses further Git children and kills every live group.
    pub(crate) fn cancel(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cancelled = true;
        for pid in &state.live {
            kill_group(*pid);
        }
    }
    /// D5, C-S3d4: kills every owned group and waits, bounded, until every
    /// killed child is reaped, so a cut-off response follows the reap. A
    /// child that does not die within the bound still keeps its preflight's
    /// in-flight entry held until the join.
    pub(crate) async fn cancel_and_await_reap(&self) {
        const REAP_BOUND: std::time::Duration = std::time::Duration::from_secs(2);
        self.cancel();
        let deadline = tokio::time::Instant::now() + REAP_BOUND;
        while !self.all_reaped() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
    /// Whether every child started so far has been reaped and every group it
    /// led is confirmed empty. A lingering group is re-checked here, and
    /// dropped only once `kill(-pgid, 0)` reports it gone.
    pub(crate) fn all_reaped(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .lingering
            .retain(|pgid| rustix::process::Pid::from_raw(*pgid).is_some_and(group_alive));
        state.lingering.is_empty() && self.unreaped.load(std::sync::atomic::Ordering::SeqCst) == 0
    }
    #[cfg(test)]
    pub(crate) fn live(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live
            .len()
    }
}
/// How long a killed group's members may take to be gone.
const GROUP_EXIT_BOUND: std::time::Duration = std::time::Duration::from_secs(2);
fn group_alive(pgid: rustix::process::Pid) -> bool {
    rustix::process::test_kill_process_group(pgid) != Err(rustix::io::Errno::SRCH)
}
/// Whether the group was seen empty within the bound.
fn await_group_empty(pgid: rustix::process::Pid) -> bool {
    let deadline = std::time::Instant::now() + GROUP_EXIT_BOUND;
    while group_alive(pgid) {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    true
}
// C-S3d4 (Sol 6079932858 L1): delays this thread's reap of a preflight child,
// so a response that does not wait for the reap is observable. It changes no
// authority, ownership or outcome.
#[cfg(test)]
std::thread_local! {
    static REAP_DELAY: std::cell::Cell<std::time::Duration> =
        const { std::cell::Cell::new(std::time::Duration::ZERO) };
}
/// C-S3d4 (L1): sets this thread's reap delay for preflight children.
#[cfg(test)]
pub(crate) fn set_reap_delay(delay: std::time::Duration) {
    REAP_DELAY.with(|d| d.set(delay));
}
/// Runs `command` as a preflight child would be run (owned group, reaped
/// before return) for runtime controls; it grants nothing a Git call does not.
#[cfg(test)]
pub(crate) fn run_owned(command: Command) -> Result<Output> {
    run(command)
}
fn kill_group(pid: i32) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid) {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
}
std::thread_local! {
    static PREFLIGHT: std::cell::RefCell<Option<std::sync::Arc<PreflightGroups>>> =
        const { std::cell::RefCell::new(None) };
}
/// Runs `f` with every Git child on this thread owned by `groups`.
pub(crate) fn with_preflight_groups<T>(
    groups: std::sync::Arc<PreflightGroups>,
    f: impl FnOnce() -> T,
) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PREFLIGHT.with(|p| p.borrow_mut().take());
        }
    }
    PREFLIGHT.with(|p| *p.borrow_mut() = Some(groups));
    let _reset = Reset;
    f()
}
fn run(mut command: Command) -> Result<Output> {
    let Some(groups) = PREFLIGHT.with(|p| p.borrow().clone()) else {
        return rrx_spawn_hygiene::output_std(command).context("cannot start Git");
    };
    use std::os::unix::process::CommandExt;
    command
        .process_group(0)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = {
        let mut state = groups.state.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(!state.cancelled, "Project preflight cancelled");
        let child = rrx_spawn_hygiene::spawn_std(command).context("cannot start Git")?;
        groups
            .unreaped
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        state.live.insert(child.id() as i32);
        child
    };
    finish_owned(&groups, child).context("cannot reap Git")
}
/// Waits for the child to exit while its pipes drain on reader threads, then
/// unregisters its group while it is still an unreaped zombie (`WNOWAIT`), so
/// `cancel` can never signal a reused pid, and only then reaps it. The reap
/// does not wait for the pipes: a descendant that left the group may hold them
/// open, and is waited for only afterwards, before this call returns.
fn finish_owned(
    groups: &PreflightGroups,
    mut child: std::process::Child,
) -> std::io::Result<Output> {
    use std::io::Read;
    fn drain(pipe: Option<impl Read>) -> std::io::Result<Vec<u8>> {
        let mut buffer = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut buffer)?;
        }
        Ok(buffer)
    }
    let pid = child.id() as i32;
    let (stdout_pipe, stderr_pipe) = (child.stdout.take(), child.stderr.take());
    std::thread::scope(|scope| {
        let stdout = scope.spawn(move || drain(stdout_pipe));
        let stderr = scope.spawn(move || drain(stderr_pipe));
        let joined = |reader: std::thread::ScopedJoinHandle<'_, std::io::Result<Vec<u8>>>| {
            reader
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("pipe reader panicked")))
        };
        let reaped = (|| {
            let raw = rustix::process::Pid::from_raw(pid)
                .ok_or_else(|| std::io::Error::other("invalid pid"))?;
            let observed = loop {
                match rustix::process::waitid(
                    rustix::process::WaitId::Pid(raw),
                    rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT,
                ) {
                    Err(rustix::io::Errno::INTR) => continue,
                    result => break result,
                }
            };
            // Sol 6079932858 M3: the group is owned beyond its leader. While
            // the leader is an unreaped zombie its pid still names this group,
            // so every member it left behind is killed here.
            kill_group(pid);
            groups
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .live
                .remove(&pid);
            #[cfg(test)]
            std::thread::sleep(REAP_DELAY.with(std::cell::Cell::get));
            let status = child.wait();
            // The reaped leader's pid stays reserved while any member lives,
            // so the group is counted as reaped only once it is empty. One
            // not seen empty within the bound stays owned as lingering, and
            // this Git call fails: its exit is not proof the group ended.
            let empty = await_group_empty(raw);
            {
                let mut state = groups.state.lock().unwrap_or_else(|e| e.into_inner());
                if !empty {
                    state.lingering.insert(pid);
                }
                groups
                    .unreaped
                    .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
            observed?;
            if !empty {
                return Err(std::io::Error::other("Git process group did not exit"));
            }
            status
        })();
        let (stdout, stderr) = (joined(stdout), joined(stderr));
        Ok(Output {
            status: reaped?,
            stdout: stdout?,
            stderr: stderr?,
        })
    })
}
fn git(cwd: &Path, args: &[&str]) -> Result<Output> {
    let output = run(command(cwd, args)?)?;
    #[cfg(test)]
    GIT_OUTPUTS.with(|n| n.set(n.get() + 1));
    ensure!(
        output.status.success(),
        "Git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}
fn git_success(cwd: &Path, args: &[&str]) -> Result<bool> {
    let status = run(command(cwd, args)?)?.status;
    ensure!(
        matches!(status.code(), Some(0 | 1)),
        "Git check failed: {status}"
    );
    Ok(status.success())
}
pub(crate) fn git_text(cwd: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(git(cwd, args)?.stdout)?
        .trim_end_matches(['\n', '\r'])
        .to_owned())
}

// Observes completed native Git subprocess outputs on this test's actual thread;
// it supplies no source, Unit, native readiness or authority.
#[cfg(test)]
std::thread_local! { static GIT_OUTPUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
pub(crate) fn observed_git_outputs() -> usize {
    GIT_OUTPUTS.with(std::cell::Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    /// C-S3f: a cancelled preflight kills its child's whole group (the
    /// grandchild `sleep` included), reaps the child before the scope can
    /// return, leaves no registered group, and refuses later children.
    #[test]
    fn cancelled_preflight_group_is_killed_and_reaped() {
        let groups = Arc::new(PreflightGroups::default());
        let started = Instant::now();
        let worker = {
            let groups = groups.clone();
            std::thread::spawn(move || {
                with_preflight_groups(groups, || {
                    let mut child = Command::new("sh");
                    child.args(["-c", "sleep 30; echo late"]);
                    let first = run(child);
                    let mut again = Command::new("true");
                    again.arg("unused");
                    (first, run(again))
                })
            })
        };
        while groups.live() == 0 {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "child never registered"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        groups.cancel();
        let (first, again) = worker.join().unwrap();
        let first = first.unwrap();
        assert!(!first.status.success(), "the group was not killed");
        assert!(first.stdout.is_empty());
        assert_eq!(groups.live(), 0, "a reaped child stayed registered");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            again
                .unwrap_err()
                .to_string()
                .contains("Project preflight cancelled")
        );
    }

    /// C-S3d4 (Sol 6079932858 L1): with the reap delayed, a cut-off returns
    /// only after the killed child is reaped. Mutant: return without waiting
    /// for the reap → FAIL.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cut_off_returns_only_after_a_slow_reap() {
        let groups = Arc::new(PreflightGroups::default());
        let worker = {
            let groups = groups.clone();
            std::thread::spawn(move || {
                REAP_DELAY.with(|delay| delay.set(Duration::from_millis(500)));
                with_preflight_groups(groups, || {
                    let mut child = Command::new("sh");
                    child.args(["-c", "sleep 30"]);
                    run(child)
                })
            })
        };
        let started = Instant::now();
        while groups.live() == 0 {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "child never registered"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        groups.cancel_and_await_reap().await;
        assert!(groups.all_reaped(), "the cut-off returned before the reap");
        assert!(!worker.join().unwrap().unwrap().status.success());
    }

    /// Sol 6079932858 M3, 6080740320 N1: a member the Git leader leaves in
    /// its group is killed when the leader exits, before the call returns,
    /// even on a normal exit and with the member holding no pipe. Gone is
    /// `kill(pid, 0)` = ESRCH, observable on Linux and macOS alike.
    #[test]
    fn a_member_left_in_the_group_dies_with_its_leader() {
        let groups = Arc::new(PreflightGroups::default());
        let output = with_preflight_groups(groups.clone(), || {
            let mut child = Command::new("sh");
            child.args(["-c", "sleep 30 >/dev/null 2>&1 & echo $!"]);
            run(child)
        })
        .unwrap();
        assert!(output.status.success());
        let member: i32 = String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let member = rustix::process::Pid::from_raw(member).unwrap();
        assert_eq!(
            rustix::process::test_kill_process(member),
            Err(rustix::io::Errno::SRCH),
            "the left member outlived its leader"
        );
        assert!(groups.all_reaped());
        assert_eq!(groups.live(), 0);
    }

    /// Sol 6080740320 M3: a group not seen empty within the bound is not
    /// turned into a completed call: the call fails, the group stays owned
    /// (not reaped) until it is gone, and only then counts as reaped. The
    /// member is this test's own child joined to the group, left an unreaped
    /// zombie after the kill. Mutant: treat the bound as empty → FAIL.
    #[test]
    fn a_group_not_seen_empty_stays_owned_and_fails_the_call() {
        use std::os::unix::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let go = dir.path().join("go");
        let groups = Arc::new(PreflightGroups::default());
        let worker = {
            let (groups, go) = (groups.clone(), go.clone());
            std::thread::spawn(move || {
                with_preflight_groups(groups, || {
                    let mut child = Command::new("sh");
                    child.args([
                        "-c",
                        &format!("while [ ! -e '{}' ]; do sleep 0.01; done", go.display()),
                    ]);
                    run(child)
                })
            })
        };
        let started = Instant::now();
        let leader = loop {
            if let Some(pid) = groups.state.lock().unwrap().live.first().copied() {
                break pid;
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "child never registered"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let mut member = rrx_spawn_hygiene::spawn_std({
            let mut command = Command::new("sleep");
            command.arg("30").process_group(leader);
            command
        })
        .unwrap();
        std::fs::write(&go, "").unwrap();
        let error = worker.join().unwrap().unwrap_err();
        assert!(
            format!("{error:#}").contains("Git process group did not exit"),
            "{error:#}"
        );
        assert!(
            !groups.all_reaped(),
            "an unconfirmed group counted as reaped"
        );
        member.wait().unwrap();
        assert!(groups.all_reaped(), "a gone group stayed lingering");
    }

    /// Sol 6079932858 M4, 6080527668: the public reason is one of a finite
    /// set and copies no part of the error text: a Git failure's stderr, a
    /// path, a parser message or an unknown error's text all stay out.
    #[test]
    fn public_reason_is_finite_and_copies_no_input() {
        use crate::project::public_reason;
        let dir = tempfile::tempdir().unwrap();
        let error = git(dir.path(), &["rev-parse", "--verify", "HEAD"]).unwrap_err();
        let full = format!("{:#}", error.context("project root check"));
        assert!(full.contains("fatal"), "SETUP: no stderr captured: {full}");
        assert_eq!(public_reason(&full), "Git check failed");
        let sentinel = "SENTINEL-81-path";
        for (text, public) in [
            (
                format!("missing project reference /tmp/{sentinel}/rules.md: No such file"),
                "missing project reference",
            ),
            (
                format!("invalid project config /tmp/{sentinel}.toml: TOML parse error {sentinel}"),
                "invalid project config",
            ),
            (
                format!("repository root missing: /tmp/{sentinel}"),
                "repository root missing",
            ),
            (
                format!("an unknown failure {sentinel}"),
                "Project check failed",
            ),
            (
                format!("{sentinel}: repository identity already registered"),
                "repository identity already registered",
            ),
        ] {
            let reason = public_reason(&text);
            assert_eq!(reason, public, "{text}");
            assert!(!reason.contains(sentinel));
        }
    }
}
