use super::*;
use crate::{
    cockpit::limits::*,
    domain::{GoalId, ProjectId, TaskId},
    runtime::control::{
        CockpitLocationSource, CockpitPhase, CockpitPipelineStep, CockpitPipelineStepState,
        CockpitRepositoryIdentity, Shown,
    },
};
use matching::{RootCache, Session};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};
use worktree::{GitPoll, git_command};

fn git(home: &Path, cwd: &Path, args: &[&str]) -> String {
    let mut command = git_command(home, cwd);
    command.args(args);
    let output = rrx_spawn_hygiene::output_std(command).unwrap();
    assert!(
        output.status.success(),
        "fixture Git {args:?}: {}",
        output.status
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

struct Repo {
    _directory: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
    project: ProjectId,
}

impl Repo {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().join("home");
        let root = directory.path().join("repo");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let repo = Self {
            _directory: directory,
            home,
            root,
            project: ProjectId::new(),
        };
        repo.git(&["init", "--initial-branch=main"]);
        repo.git(&["config", "user.name", "Cockpit test"]);
        repo.git(&["config", "user.email", "cockpit@example.invalid"]);
        repo.git(&["commit", "--allow-empty", "-m", "initial"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.home, &self.root, args)
    }

    fn project(&self) -> Project {
        let roots = self.git(&["rev-list", "--max-parents=0", "main"]);
        let mut roots: Vec<_> = roots.lines().map(str::to_owned).collect();
        roots.sort_unstable();
        Project {
            id: self.project,
            base: "main".into(),
            repository: CockpitRepositoryIdentity {
                common_dir: self.root.join(".git"),
                base_root_commits: roots,
            },
        }
    }

    fn worktree(&self, branch: &str) -> PathBuf {
        let path = self.root.parent().unwrap().join(branch);
        self.git(&[
            "worktree",
            "add",
            "-b",
            branch,
            path.to_str().unwrap(),
            "main",
        ]);
        path.canonicalize().unwrap()
    }
}

fn deadline() -> Instant {
    Instant::now() + COCKPIT_GIT_TIMEOUT
}

const CURRENT: Current = Current {
    epoch: Some(0),
    reason: "projection_changed",
};

fn basis(projection: Projection) -> Basis {
    Basis {
        epoch: 0,
        current: CURRENT,
        projection: Arc::new(projection),
    }
}

fn registered(projects: Vec<Project>, tasks: Vec<Task>) -> Projection {
    Projection {
        projects,
        projects_complete: true,
        tasks,
    }
}

fn probe(repo: &Repo, projection: &Projection, cwd: &Path) -> Value {
    let cache = RootCache::default();
    let mut session = Session::new(
        GitPoll::new(&repo.home, COCKPIT_GIT_PROBES_PER_POLL, deadline()),
        &cache,
    );
    let probe = Probe::read(cwd, &mut session, projection);
    serde_json::to_value(matching::attribute(
        probe.as_ref(),
        PROBE_UNAVAILABLE,
        WorktreeTasks::Known(&[]),
        None,
        None,
    ))
    .unwrap()
}

fn view(observations: &Observations, token: TargetToken, current: &Current) -> Value {
    let lookup = observations
        .get(&token)
        .map_or(Lookup::Missing(PROBE_UNAVAILABLE), Lookup::Observed);
    detail(lookup, current).unwrap()
}

// T-ATTR mutations: accept a common-dir path alone, skip the common-dir
// comparison, pick the first matching Project, or treat an unchecked base as
// a negative match.
#[test]
fn t_attr_requires_both_repository_facts_and_keeps_matching_projects() {
    let repo = Repo::new();
    let other = Repo::new();
    let cwd = repo.worktree("task-branch");
    let mut projection = registered(vec![repo.project(), other.project()], vec![]);
    assert_eq!(
        probe(&repo, &projection, &cwd)["project"],
        json!({"is": "inferred", "value": repo.project, "rule_id": "git_common_dir_and_base_roots"}),
    );
    assert_eq!(
        probe(&repo, &projection, &other.root)["project"]["value"],
        json!(other.project)
    );
    other.git(&["checkout", "--detach", "main"]);
    let detached = probe(&repo, &projection, &other.root);
    assert_eq!(detached["project"]["value"], json!(other.project));
    assert_eq!(detached["branch"]["is"], "unknown");

    // Use identical recorded history on the other Project, whose common dir
    // still differs, and another valid hash for the Project at this path.
    projection.projects[1].repository.base_root_commits =
        projection.projects[0].repository.base_root_commits.clone();
    projection.projects[0].repository.base_root_commits = vec!["0".repeat(40)];
    assert_eq!(
        probe(&repo, &projection, &cwd)["project"]["is"],
        "unregistered"
    );

    projection.projects[0] = repo.project();
    let mut duplicate = repo.project();
    duplicate.id = ProjectId::new();
    // Two different base refs of one repo may have the same root set.
    repo.git(&["branch", "second-base", "main"]);
    duplicate.base = "second-base".into();
    let duplicate_id = duplicate.id;
    projection.projects.push(duplicate);
    assert_eq!(
        probe(&repo, &projection, &cwd)["project"],
        json!({"is": "ambiguous", "count": 2, "candidates": [repo.project, duplicate_id]}),
    );

    projection.projects[2].base = "missing-base".into();
    assert_eq!(probe(&repo, &projection, &cwd)["project"]["is"], "unknown");
}

fn task(project: ProjectId, path: PathBuf) -> Task {
    Task {
        project,
        goal: GoalId::new(),
        id: TaskId::new(),
        issue: Some(42),
        path,
        phase: Shown::Value {
            value: CockpitPhase::PipelineStep {
                kind: CockpitPipelineStep::Implement,
                state: CockpitPipelineStepState::Held,
            },
        },
        branch: Shown::Value {
            value: "projected-run-branch".into(),
        },
        location_source: CockpitLocationSource::PipelineRun,
    }
}

// T-ATTR mutations: take the first Task of several, compare path strings
// instead of directory identity, copy worktree runtime fields to the pane,
// repeat the candidate list on each terminal instead of the worktree row,
// or drop the candidate count from the summary.
#[test]
fn t_attr_uses_projected_worktree_candidates_without_linking_the_terminal() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let alias = worktree.with_file_name("alias");
    symlink(&worktree, &alias).unwrap();
    let cwd = worktree.join("nested");
    fs::create_dir(&cwd).unwrap();
    let pane = TargetToken([1; 32]);
    let sibling = TargetToken([2; 32]);
    let targets = vec![(pane, cwd.clone()), (sibling, repo.root.clone())];
    let pipeline_task = task(repo.project, alias.clone());
    let goal = pipeline_task.goal;
    let id = pipeline_task.id;
    let classifier = Classifier::new(repo.home.clone());
    let observations = classifier.shared.poll_now(
        TerminalKind::Tmux,
        &basis(registered(
            vec![repo.project()],
            vec![pipeline_task, task(repo.project, cwd)],
        )),
        targets.clone(),
        COCKPIT_GIT_PROBES_PER_POLL,
    );
    let shown = view(&observations, pane, &CURRENT);
    assert_eq!(shown["worktree"]["value"], json!(worktree));
    assert_eq!(shown["branch"]["value"], "task-branch");
    for name in ["goal", "issue", "task", "phase"] {
        assert_eq!(shown[name]["is"], "unknown");
    }
    let candidate = &shown["worktree_task"]["value"];
    assert_eq!(shown["worktree_task"]["is"], "runtime");
    assert_eq!(candidate["goal"], json!(goal));
    assert_eq!(candidate["id"], json!(id));
    assert_eq!(candidate["issue"], json!({"is": "runtime", "value": 42}));
    assert_eq!(
        candidate["phase"]["value"]["pipeline_step"]["state"],
        "held"
    );
    assert_eq!(candidate["branch"]["value"], "projected-run-branch");
    assert_eq!(candidate["location_source"], "pipeline_run");
    assert_eq!(
        view(&observations, sibling, &CURRENT)["worktree_task"]["is"],
        "unknown",
    );

    let first = task(repo.project, alias);
    let second = task(repo.project, worktree.clone());
    let ids = [first.id, second.id];
    let observations = classifier.shared.poll_now(
        TerminalKind::Tmux,
        &basis(registered(vec![repo.project()], vec![first, second])),
        targets,
        COCKPIT_GIT_PROBES_PER_POLL,
    );
    let shown = view(&observations, pane, &CURRENT);
    assert_eq!(
        shown["worktree_task"],
        json!({"is": "ambiguous", "count": 2, "reason": "listed_on_worktree_row"})
    );
    let lookups = [Lookup::Observed(&observations[&pane])];
    let mut budget = COCKPIT_OVERVIEW_PAGE_BYTES;
    let (_, rows) = details(&lookups, &CURRENT, &mut budget);
    let [row] = rows.as_slice() else {
        panic!("one worktree row: {rows:?}");
    };
    assert_eq!(row["kind"], "worktree");
    assert_eq!(row["worktree"], json!(worktree));
    assert_eq!(row["tasks"]["count"], 2);
    let candidates = row["tasks"]["candidates"].as_array().unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|task| task["id"].clone())
            .collect::<Vec<_>>(),
        json!(ids).as_array().unwrap().clone()
    );
    let limited = summary(lookups[0], &CURRENT);
    assert_eq!(limited["worktree_task"], shown["worktree_task"]);
    assert_eq!(
        limited["worktree"],
        json!({"is": "unavailable", "reason": "overview_byte_limit"})
    );
}

// T-ATTR mutations: reuse the first cwd for this token, miss a physical
// worktree move, or compare only paths after its base history changes.
#[test]
fn t_attr_rederives_moved_and_mismatched_keys() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let token = TargetToken([3; 32]);
    let classifier = Classifier::new(repo.home.clone());
    let basis = basis(registered(vec![repo.project()], vec![]));
    let observe = |cwd: &Path| {
        classifier
            .shared
            .poll_now(
                TerminalKind::Tmux,
                &basis,
                vec![(token, cwd.to_path_buf())],
                COCKPIT_GIT_PROBES_PER_POLL,
            )
            .remove(&token)
            .unwrap()
    };
    assert_eq!(observe(&repo.root).change, None);
    assert_eq!(observe(&worktree).change, Some(KeyChange::Moved));
    let moved = worktree.with_file_name("moved");
    repo.git(&[
        "worktree",
        "move",
        worktree.to_str().unwrap(),
        moved.to_str().unwrap(),
    ]);
    assert_eq!(observe(&moved).change, Some(KeyChange::Moved));
    assert_eq!(observe(&moved).change, None);

    let unrelated = repo.git(&["commit-tree", "HEAD^{tree}", "-m", "unrelated root"]);
    repo.git(&["update-ref", "refs/heads/main", &unrelated]);
    let changed = observe(&moved);
    assert_eq!(changed.change, Some(KeyChange::Mismatch));
    assert_eq!(
        detail(Lookup::Observed(&changed), &CURRENT).unwrap()["project"]["is"],
        "unregistered"
    );
}

// M1 mutations: list the refs once per terminal instead of once per common
// directory, read a base history again for another worktree of the same
// repository, or forget root commits between polls.
#[test]
fn t_attr_classifies_two_projects_and_three_worktrees_in_one_poll() {
    let first = Repo::new();
    let second = Repo::new();
    let linked = first.worktree("task-branch");
    let classifier = Classifier::new(first.home.clone());
    let basis = basis(registered(vec![first.project(), second.project()], vec![]));
    let targets = vec![
        (TargetToken([4; 32]), first.root.clone()),
        (TargetToken([5; 32]), linked.clone()),
        (TargetToken([6; 32]), second.root.clone()),
    ];
    let expect = [first.project, first.project, second.project];
    let classified = |observations: &Observations| {
        for ((token, _), project) in targets.iter().zip(expect) {
            let shown = view(observations, *token, &CURRENT);
            assert_eq!(shown["project"]["is"], "inferred", "{shown}");
            assert_eq!(shown["project"]["value"], json!(project));
            assert_eq!(shown["branch"]["is"], "inferred", "{shown}");
        }
    };
    // Three locations, one ref listing per repository and one history per
    // repository: 7 invocations, under COCKPIT_GIT_PROBES_PER_POLL.
    let needed = 7;
    assert!(needed < COCKPIT_GIT_PROBES_PER_POLL);
    classified(
        &classifier
            .shared
            .poll_now(TerminalKind::Tmux, &basis, targets.clone(), needed),
    );
    assert_eq!(classifier.shared.roots.len(), 2);
    // The next poll reads no history: three locations and two listings.
    classified(&classifier.shared.poll_now(
        TerminalKind::Tmux,
        &basis,
        targets.clone(),
        needed - 2,
    ));
}

// M2 mutations: ignore the projection epoch when attributing, keep the
// Project of an old epoch, or still list its worktree candidates.
#[test]
fn t_attr_drops_values_from_a_projection_that_is_no_longer_current() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let token = TargetToken([7; 32]);
    let classifier = Classifier::new(repo.home.clone());
    let tasks = vec![
        task(repo.project, worktree.clone()),
        task(repo.project, worktree.clone()),
    ];
    let observations = classifier.shared.poll_now(
        TerminalKind::Tmux,
        &basis(registered(vec![repo.project()], tasks)),
        vec![(token, worktree.clone())],
        COCKPIT_GIT_PROBES_PER_POLL,
    );
    let lookups = [Lookup::Observed(&observations[&token])];
    let mut budget = COCKPIT_OVERVIEW_PAGE_BYTES;
    let (_, rows) = details(&lookups, &CURRENT, &mut budget);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        view(&observations, token, &CURRENT)["project"]["is"],
        "inferred"
    );

    // The projection was invalidated after the association started.
    let invalidated = Current {
        epoch: Some(1),
        reason: "rrxd_unreachable",
    };
    let shown = view(&observations, token, &invalidated);
    let stale = json!({"is": "unknown", "reason": "rrxd_unreachable"});
    assert_eq!(shown["project"], stale);
    assert_eq!(shown["worktree_task"], stale);
    assert!(!shown.to_string().contains("\"runtime\""));
    // Git facts stay.
    assert_eq!(shown["worktree"]["value"], json!(worktree));
    assert_eq!(shown["branch"]["value"], "task-branch");
    let mut budget = COCKPIT_OVERVIEW_PAGE_BYTES;
    let (_, rows) = details(&lookups, &invalidated, &mut budget);
    assert!(rows.is_empty());
}

// M3 mutations: keep an unverified probe as the comparison base, or drop a
// terminal's kept key when a listing does not include it.
#[test]
fn t_attr_compares_with_the_last_verified_key_across_failures() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let token = TargetToken([8; 32]);
    let classifier = Classifier::new(repo.home.clone());
    let basis = basis(registered(vec![repo.project()], vec![]));
    let poll = |cwd: &Path, budget| {
        classifier.shared.poll_now(
            TerminalKind::Tmux,
            &basis,
            vec![(token, cwd.to_path_buf())],
            budget,
        )
    };
    let full = |cwd: &Path| {
        poll(cwd, COCKPIT_GIT_PROBES_PER_POLL)
            .remove(&token)
            .unwrap()
    };
    assert_eq!(full(&worktree).change, None);

    // Location only: shown as unknown, not used as the comparison base.
    let partial = poll(&worktree, 1);
    assert_eq!(partial[&token].change, None);
    assert_eq!(
        view(&partial, token, &CURRENT)["project"],
        json!({"is": "unknown", "reason": "git_history_unavailable"})
    );
    // A listing without the terminal.
    assert!(
        classifier
            .shared
            .poll_now(
                TerminalKind::Tmux,
                &basis,
                vec![],
                COCKPIT_GIT_PROBES_PER_POLL
            )
            .is_empty()
    );

    let unrelated = repo.git(&["commit-tree", "HEAD^{tree}", "-m", "unrelated root"]);
    repo.git(&["update-ref", "refs/heads/main", &unrelated]);
    assert_eq!(full(&worktree).change, Some(KeyChange::Mismatch));

    let moved = worktree.with_file_name("moved");
    repo.git(&[
        "worktree",
        "move",
        worktree.to_str().unwrap(),
        moved.to_str().unwrap(),
    ]);
    assert_eq!(poll(&moved, 1)[&token].change, None);
    assert_eq!(full(&moved).change, Some(KeyChange::Moved));
}

// M4 mutation: resolve HEAD in the location call, so an unborn branch hides
// the worktree and its Project.
#[test]
fn t_attr_unborn_branch_keeps_the_location_and_project() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    git(&repo.home, &worktree, &["checkout", "--orphan", "unborn"]);
    let shown = probe(&repo, &registered(vec![repo.project()], vec![]), &worktree);
    assert_eq!(shown["project"]["value"], json!(repo.project));
    assert_eq!(shown["worktree"]["value"], json!(worktree));
    assert_eq!(
        shown["branch"],
        json!({"is": "unknown", "reason": "worktree_head_unavailable"})
    );
}

// M6 mutations: hold one lock across a worker's Git or stat calls, wait for a
// path another worker is stat'ing, or wait for the worker without a deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t_assoc_slow_path_does_not_stop_later_associations() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let slow = PathBuf::from("/synthetic/slow/worktree");
    let (reached, mut stuck) = tokio::sync::mpsc::unbounded_channel();
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let blocked = slow.clone();
    let stat = move |path: &Path| {
        if path == blocked {
            let _ = reached.send(());
            let _ = gate.lock().unwrap().recv();
        }
        worktree::directory_id(path)
    };
    let classifier = Arc::new(Classifier::with_stat(repo.home.clone(), Box::new(stat)));
    let projection = Arc::new(registered(
        vec![repo.project()],
        vec![
            task(repo.project, slow),
            task(repo.project, worktree.clone()),
        ],
    ));
    let basis = move || {
        let projection = Arc::clone(&projection);
        async move {
            Some(Basis {
                epoch: 0,
                current: CURRENT,
                projection,
            })
        }
    };
    let targets = vec![(TargetToken([9; 32]), worktree.clone())];

    let first = tokio::spawn({
        let classifier = Arc::clone(&classifier);
        let (basis, targets) = (basis.clone(), targets.clone());
        async move { classifier.poll(TerminalKind::Tmux, basis(), targets).await }
    });
    stuck.recv().await.unwrap();
    for kind in [TerminalKind::Tmux, TerminalKind::Ghostty] {
        let observations = classifier
            .poll(kind, basis(), targets.clone())
            .await
            .unwrap();
        let shown = view(&observations, targets[0].0, &CURRENT);
        assert_eq!(shown["project"]["value"], json!(repo.project));
        assert_eq!(
            shown["worktree_task"],
            json!({"is": "unknown", "reason": "task_paths_incomplete"})
        );
    }
    let timed_out = tokio::time::timeout(COCKPIT_ASSOC_TIMEOUT * 2, first)
        .await
        .expect("the caller has a deadline")
        .unwrap();
    assert_eq!(timed_out.err(), Some(TIMEOUT));
    release.send(()).unwrap();
    // The stuck worker ends and frees its slot.
    let freed = Instant::now() + Duration::from_secs(5);
    while classifier.shared.workers.load(Ordering::SeqCst) > 0 {
        assert!(Instant::now() < freed);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// T-GIT-ENV mutation: remove env_clear, inherit GIT_DIR/GIT_WORK_TREE or
// relax the fixed PATH, home, optional-lock, config, prompt or fetch settings.
#[test]
fn t_git_env_is_only_the_fixed_environment() {
    const CHILD: &str = "RRX_TEST_ASSOC_GIT_ENV_CHILD";
    let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let repo = Repo::new();
        let output = rrx_spawn_hygiene::output_std({
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "cockpit::assoc::tests::t_git_env_is_only_the_fixed_environment",
                ])
                .env(CHILD, &repo.root)
                .env("GIT_DIR", repo.root.join("absent"))
                .env("GIT_WORK_TREE", repo.root.join("absent"))
                .env("GIT_CONFIG_COUNT", "not-a-number")
                .env("GIT_ALLOW_PROTOCOL", "file:https")
                .env("PATH", "/no-executables");
            child
        })
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    };
    let home = root.with_file_name("home");
    let command = git_command(&home, &root);
    assert_eq!(command.get_program(), "/usr/bin/git");
    let vars: BTreeMap<_, _> = command
        .get_envs()
        .map(|(key, value)| (key.to_str().unwrap(), value.unwrap().to_str().unwrap()))
        .collect();
    assert_eq!(
        vars,
        BTreeMap::from([
            ("PATH", "/usr/bin:/bin"),
            ("HOME", home.to_str().unwrap()),
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_NO_LAZY_FETCH", "1"),
            ("GIT_ALLOW_PROTOCOL", ""),
        ])
    );
    let mut poll = GitPoll::new(&home, COCKPIT_GIT_PROBES_PER_POLL, deadline());
    let location = poll.location(&root).unwrap();
    assert_eq!(location.common_dir, root.join(".git"));
    let refs = poll.refs(&location, &BTreeSet::from(["main"])).unwrap();
    assert_eq!(refs.branch(&location.root).as_deref(), Some("main"));
    assert!(refs.bases.contains_key("main"));
}

// Mutation: stop counting Git invocations or continue after the poll budget.
#[test]
fn git_poll_limits_child_invocations() {
    let repo = Repo::new();
    let mut poll = GitPoll::new(&repo.home, COCKPIT_GIT_PROBES_PER_POLL, deadline());
    for _ in 0..COCKPIT_GIT_PROBES_PER_POLL {
        assert!(poll.location(&repo.root).is_some());
    }
    assert!(poll.location(&repo.root).is_none());
}

// T-INFER mutations: widen the agent list, inspect output beyond the byte or
// line limit, or infer a still-visible prompt after it was answered.
#[test]
fn t_infer_only_accepts_current_visible_prompts_for_known_agents() {
    use state::infer;
    let prompt = "Do you want to proceed?";
    let footer = "Esc to cancel";
    assert_eq!(
        infer("claude", format!("{prompt}\n\n{footer}\n").as_bytes()),
        Some("claude_confirmation")
    );
    assert_eq!(infer("zsh", prompt.as_bytes()), None);
    assert_eq!(
        infer(
            "claude",
            format!("{prompt}\n{footer}\nanswer recorded").as_bytes()
        ),
        None
    );
    let outside_lines = format!(
        "{prompt}\n{}{footer}",
        "ordinary output\n".repeat(COCKPIT_TAIL_LINES - 1)
    );
    assert_eq!(infer("claude", outside_lines.as_bytes()), None);
    let oversized = format!("{}\n{prompt}", " ".repeat(COCKPIT_TAIL_BYTES));
    assert_eq!(infer("claude", oversized.as_bytes()), None);
}

// Mutation: infer activity from a future or old output or omit a state rule ID.
#[test]
fn terminal_states_require_current_evidence_and_show_the_rule() {
    let now = 1000;
    let pane = |dead_status: Option<u32>, last_output| state::PaneState {
        dead: dead_status.is_some(),
        dead_status,
        last_output,
        session_created: 3,
        wait: None,
        observed_at_ms: 50,
    };
    let state = |dead, output| serde_json::to_value(pane(dead, output).state(Some(now))).unwrap();
    assert_eq!(state(Some(0), None)["value"], "stopped");
    assert_eq!(state(Some(2), None)["value"], "failed");
    assert_eq!(state(Some(2), None)["rule_id"], "pane_dead_status");
    assert_eq!(
        state(None, Some(now)),
        json!({
            "is": "inferred", "value": "active", "rule_id": "pane_last_output_time", "observed_at_ms": 50
        })
    );
    assert_eq!(
        state(None, Some(now - COCKPIT_ACTIVE_WINDOW.as_secs()))["is"],
        "unknown"
    );
    assert_eq!(state(None, Some(now + 1))["is"], "unknown");
    assert_eq!(state(None, None)["is"], "unknown");
}
