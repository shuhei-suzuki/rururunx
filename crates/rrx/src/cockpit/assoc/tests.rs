use super::*;
use crate::{
    cockpit::limits::*,
    domain::{GoalId, ProjectId, TaskId},
    runtime::control::{
        CockpitLocationSource, CockpitPhase, CockpitPipelineStep, CockpitPipelineStepState,
        CockpitRepositoryIdentity, Shown,
    },
};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};
use worktree::git_command;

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

fn probe(repo: &Repo, projection: &Projection, cwd: &Path) -> Value {
    let probe = Probe::read(cwd, &mut GitPoll::new(&repo.home), projection);
    serde_json::to_value(matching::attribute(probe.as_ref(), &[], None, true)).unwrap()
}

// T-ATTR mutations: accept a common-dir path alone, skip the common-dir
// comparison, pick the first matching Project, or treat an unchecked base as
// a negative match.
#[test]
fn t_attr_requires_both_repository_facts_and_keeps_matching_projects() {
    let repo = Repo::new();
    let other = Repo::new();
    let cwd = repo.worktree("task-branch");
    let mut projection = Projection {
        projects: vec![repo.project(), other.project()],
        projects_complete: true,
        tasks: vec![],
    };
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
        json!({"is": "ambiguous", "candidates": [repo.project, duplicate_id]}),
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
// or emit candidate details when they exceed the reply budget.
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
    let mut tracker = Previous::default();
    let observations = tracker.poll(
        repo.home.clone(),
        Projection {
            projects: vec![repo.project()],
            projects_complete: true,
            tasks: vec![pipeline_task, task(repo.project, cwd)],
        },
        targets.clone(),
    );
    let view = browser_attribution(observations.get(&pane), COCKPIT_OVERVIEW_PAGE_BYTES);
    assert_eq!(view["worktree"]["value"], json!(worktree));
    assert_eq!(view["branch"]["value"], "task-branch");
    for name in ["goal", "issue", "task", "phase"] {
        assert_eq!(view[name]["is"], "unknown");
    }
    let candidate = &view["worktree_task"]["value"];
    assert_eq!(view["worktree_task"]["is"], "runtime");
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
        browser_attribution(observations.get(&sibling), COCKPIT_OVERVIEW_PAGE_BYTES)["worktree_task"]
            ["is"],
        "unknown",
    );

    let first = task(repo.project, alias);
    let second = task(repo.project, worktree);
    let ids = [first.id, second.id];
    let observations = tracker.poll(
        repo.home.clone(),
        Projection {
            projects: vec![repo.project()],
            projects_complete: true,
            tasks: vec![first, second],
        },
        targets,
    );
    let view = browser_attribution(observations.get(&pane), COCKPIT_OVERVIEW_PAGE_BYTES);
    assert_eq!(view["worktree_task"]["is"], "ambiguous");
    let candidates = view["worktree_task"]["candidates"].as_array().unwrap();
    assert_eq!(
        candidates
            .iter()
            .map(|task| task["id"].clone())
            .collect::<Vec<_>>(),
        json!(ids).as_array().unwrap().clone()
    );
    let limited = browser_attribution(observations.get(&pane), 1);
    assert_eq!(
        limited["worktree_task"],
        json!({"is": "unavailable", "reason": "overview_byte_limit"})
    );
    assert_eq!(limited["worktree"], view["worktree"]);
}

// T-ATTR mutations: reuse the first cwd for this token, miss a physical
// worktree move, or compare only paths after its base history changes.
#[test]
fn t_attr_rederives_moved_and_mismatched_keys() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let token = TargetToken([3; 32]);
    let mut tracker = Previous::default();
    let registered = repo.project();
    let mut observe = |cwd: &Path| {
        tracker
            .poll(
                repo.home.clone(),
                Projection {
                    projects: vec![Project {
                        id: registered.id,
                        base: registered.base.clone(),
                        repository: registered.repository.clone(),
                    }],
                    projects_complete: true,
                    tasks: vec![],
                },
                vec![(token, cwd.to_path_buf())],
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
        browser_attribution(Some(&changed), COCKPIT_OVERVIEW_PAGE_BYTES)["project"]["is"],
        "unregistered"
    );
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
    let (location, branch) = GitPoll::new(&home).location(&root).unwrap();
    assert_eq!(location.common_dir, root.join(".git"));
    assert_eq!(branch.as_deref(), Some("main"));
}

// Mutation: stop counting Git invocations or continue after the poll budget.
#[test]
fn git_poll_limits_child_invocations() {
    let repo = Repo::new();
    let mut poll = GitPoll::new(&repo.home);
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
