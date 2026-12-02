use super::*;
use crate::{
    cockpit::binding::DisplayIndex,
    cockpit::limits::*,
    domain::{GoalId, ProjectId, TaskId},
    runtime::control::{
        CockpitLocationSource, CockpitPhase, CockpitPipelineStep, CockpitPipelineStepState,
        CockpitRepositoryIdentity, Shown, TerminalBinding, TerminalBindingState,
        TerminalBindingTarget, TmuxServerGeneration,
    },
};
use matching::{KeyCheck, Probe};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::Command,
    sync::{Mutex, mpsc},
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
            root: self.root.clone(),
            base: "main".into(),
            repository: CockpitRepositoryIdentity {
                common_dir: self.root.join(".git"),
                base_root_commits: roots,
            },
        }
    }

    /// A linked worktree under the Project root, as rrx creates them.
    fn worktree(&self, branch: &str) -> PathBuf {
        let path = self.root.join("worktree").join(branch);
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
    Instant::now() + TEST_TIMEOUT
}

const CURRENT: Current = Current {
    epoch: Some(0),
    reason: "projection_changed",
};

fn registered(projects: Vec<Project>, tasks: Vec<Task>) -> Projection {
    Projection {
        projects,
        projects_complete: true,
        tasks,
        tasks_complete: true,
    }
}

/// One poll of `targets` on the calling thread, from projection epoch 0.
fn poll(
    classifier: &Classifier,
    projection: &Projection,
    targets: Vec<(TargetToken, PathBuf)>,
    budget: usize,
) -> Observations {
    classifier.shared.work(projection, Ok(0), targets, budget)
}

fn probe_one(repo: &Repo, projection: &Projection, cwd: &Path, budget: usize) -> Found {
    let mut git = GitPoll::new(&repo.home, budget, deadline());
    matching::probe(
        &[cwd.to_path_buf()],
        projection,
        &mut git,
        &InFlight::default(),
    )
    .pop()
    .unwrap()
}

fn shown(found: &Found) -> Value {
    serde_json::to_value(matching::attribute(
        found.seen(),
        WorktreeTasks::Known(&[]),
        None,
        None,
    ))
    .unwrap()
}

fn probe(repo: &Repo, projection: &Projection, cwd: &Path) -> Value {
    shown(&probe_one(
        repo,
        projection,
        cwd,
        COCKPIT_GIT_PROBES_PER_POLL,
    ))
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

// M4 / rule 3 mutations: take the branch from a ref listing that names one
// worktree per ref (the second worktree loses it), read HEAD through Git in
// the location call (the unborn branch hides the location and Project), or
// accept a detached HEAD as a branch.
#[test]
fn t_attr_branch_comes_from_each_worktree_head_file() {
    let repo = Repo::new();
    let projection = registered(vec![repo.project()], vec![]);
    let first = repo.worktree("task-branch");
    let second = repo.root.join("worktree").join("second");
    repo.git(&[
        "worktree",
        "add",
        "--detach",
        second.to_str().unwrap(),
        "main",
    ]);
    let second = second.canonicalize().unwrap();
    let detached = probe(&repo, &projection, &second);
    assert_eq!(detached["project"]["value"], json!(repo.project));
    assert_eq!(
        detached["branch"],
        json!({"is": "unknown", "reason": "worktree_head_not_a_branch"})
    );

    // The same branch checked out in two worktrees.
    git(
        &repo.home,
        &second,
        &["switch", "--ignore-other-worktrees", "task-branch"],
    );
    for cwd in [&first, &second] {
        let shown = probe(&repo, &projection, cwd);
        assert_eq!(
            shown["branch"],
            json!({"is": "inferred", "value": "task-branch", "rule_id": "git_head_file"})
        );
        assert_eq!(shown["project"]["value"], json!(repo.project));
        assert_eq!(shown["worktree"]["value"], json!(cwd));
    }

    // An unborn branch keeps the location and the Project.
    git(&repo.home, &first, &["checkout", "--orphan", "unborn"]);
    let unborn = probe(&repo, &projection, &first);
    assert_eq!(unborn["project"]["value"], json!(repo.project));
    assert_eq!(unborn["worktree"]["value"], json!(first));
    assert_eq!(unborn["branch"]["value"], "unborn");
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

// T-ATTR mutations: confirm on a reused target slot or a moved key,
// ignore the Project or Goal when assigning Task/Phase, or expose the
// stored tmux identity in the browser binding metadata.
// B2 r1 M7 mutations: reduce a confirmed Goal, Issue or Project in the
// summary (`keep_confirmed` calling `summary` for every source); drop the
// Task ID fallback in `details` (no `task_ids`), or keep more IDs than fit
// or none when one fits. B2 r1 M8 mutation: send the Issue as a number.
#[test]
fn t_attr_live_binding_verifies_the_observed_target_and_worktree() {
    let repo = Repo::new();
    let worktree = repo.worktree("bound");
    let bound_task = task(repo.project, worktree.clone());
    let project = repo.project;
    let goal = bound_task.goal;
    let task_id = bound_task.id;
    let mut foreign_task = task(ProjectId::new(), worktree.clone());
    foreign_task.goal = goal;
    let classifier = Classifier::for_test(repo.home.clone());
    let mut projection = registered(
        vec![repo.project()],
        vec![
            bound_task.clone(),
            task(project, worktree.clone()),
            foreign_task,
        ],
    );
    let token = TargetToken([1; 32]);
    let observe = |cwd: &Path, projection: &Projection| {
        Ok(poll(
            &classifier,
            projection,
            vec![(token, cwd.to_path_buf())],
            COCKPIT_GIT_PROBES_PER_POLL,
        ))
    };
    let observed = observe(&worktree, &projection);
    let lookup = Lookup::of(&observed, &token);
    let target = TerminalBindingTarget::Tmux {
        generation: TmuxServerGeneration {
            socket_path: "/fixture/private/terminal-socket".into(),
            server_pid: "302201".into(),
            start_time: "302202".into(),
            version: "3.8".into(),
        },
        session_id: "$7".into(),
        window_id: "@8".into(),
        pane_id: "%9".into(),
        pane_pid: "302203".into(),
    };
    let binding = TerminalBinding {
        id: crate::domain::BindingId::new(),
        version: 1,
        project_id: project,
        goal: Some(goal),
        issue: Some(u64::MAX),
        target: target.clone(),
        worktree: lookup.worktree_key(project).unwrap(),
        state: TerminalBindingState::Live,
        confirmed_at: 0,
        updated_at: 0,
    };
    let mut index = DisplayIndex::default();
    index.insert(binding).unwrap();
    let (resolved, metadata) = index.associate(&target, true, lookup, &CURRENT);
    let metadata = metadata.unwrap().full;
    assert_eq!(metadata["state"], "operator_confirmed");
    assert_eq!(metadata["old"]["issue"], u64::MAX.to_string());
    let value = detail(resolved, &CURRENT).unwrap();
    assert_eq!(
        value["goal"],
        json!({ "is": "operator_confirmed", "value": goal })
    );
    assert_eq!(
        value["issue"],
        json!({ "is": "operator_confirmed", "value": u64::MAX.to_string() })
    );
    // The summary a terminal row reserves keeps the confirmed values.
    let reserved = summary(resolved, &CURRENT);
    assert_eq!(
        reserved["goal"],
        json!({ "is": "operator_confirmed", "value": goal })
    );
    assert_eq!(
        reserved["issue"],
        json!({ "is": "operator_confirmed", "value": u64::MAX.to_string() })
    );
    assert_eq!(
        reserved["project"],
        json!({ "is": "operator_confirmed", "value": project })
    );
    assert_eq!(value["task"], json!({ "is": "runtime", "value": task_id }));
    assert_eq!(value["phase"]["is"], "runtime");

    let mut second = bound_task;
    second.id = TaskId::new();
    let second_id = second.id;
    projection.tasks.push(second);
    let observed = observe(&worktree, &projection);
    let (resolved, _) = index.associate(&target, true, Lookup::of(&observed, &token), &CURRENT);
    let value = detail(resolved, &CURRENT).unwrap();
    assert_eq!(value["task"]["is"], "ambiguous");
    assert_eq!(value["task"]["candidates"], json!([task_id, second_id]));
    assert_eq!(value["phase"]["is"], "ambiguous");
    // When the full association does not fit, the candidate Task IDs that
    // fit are shown, the cut list and Phase name the byte limit, and the
    // confirmed values stay.
    let reserved = summary(resolved, &CURRENT).to_string().len();
    let one = bounded(&resolved.attribution(&CURRENT).with_task_ids(1), usize::MAX).unwrap();
    let mut budget = one.to_string().len() - reserved;
    let cut = task_ids(resolved, &CURRENT, reserved, &mut budget).unwrap();
    assert_eq!(budget, 0);
    assert_eq!(cut["task"]["is"], "ambiguous");
    assert_eq!(cut["task"]["count"], 2);
    assert_eq!(cut["task"]["candidates"], json!([task_id]));
    assert_eq!(cut["task"]["reason"], BYTE_LIMIT);
    assert_eq!(cut["phase"]["reason"], BYTE_LIMIT);
    assert_eq!(cut["goal"]["value"], json!(goal));
    assert_eq!(cut["issue"]["value"], u64::MAX.to_string());
    let mut none = 0;
    assert_eq!(task_ids(resolved, &CURRENT, reserved, &mut none), None);

    let moved = observe(&repo.root, &projection);
    let (lookup, metadata) = index.associate(&target, true, Lookup::of(&moved, &token), &CURRENT);
    let metadata = metadata.unwrap().full;
    assert_eq!(metadata["state"], "stale");
    assert_eq!(metadata["reason"], "moved");
    assert_eq!(metadata["old"]["worktree"], json!(worktree));
    assert_eq!(metadata["current"]["worktree"], json!(repo.root));
    assert_eq!(detail(lookup, &CURRENT).unwrap()["goal"]["is"], "unknown");

    let mut replacement = target.clone();
    let TerminalBindingTarget::Tmux { pane_pid, .. } = &mut replacement else {
        unreachable!()
    };
    *pane_pid = "302204".into();
    let (lookup, metadata) =
        index.associate(&replacement, true, Lookup::of(&observed, &token), &CURRENT);
    assert!(!lookup.confirmed());
    let metadata = metadata.unwrap().full;
    assert_eq!(metadata["reason"], "target_changed");
    assert_eq!(metadata["current"]["target"], "changed");
    let browser = metadata.to_string();
    for raw in [
        "terminal-socket",
        "302201",
        "302202",
        "302203",
        "302204",
        "$7",
        "@8",
        "%9",
    ] {
        assert!(!browser.contains(raw));
    }
}

// T-ATTR mutations: take the first Task of several, compare path strings
// instead of directory identity, copy worktree runtime fields to the pane,
// repeat the candidate list on each terminal instead of the worktree row,
// key the row by its path instead of the worktree identity, drop the
// candidate count or the identity from the summary, or ignore the Task
// completeness flag (Opus M3).
#[test]
fn t_attr_uses_projected_worktree_candidates_without_linking_the_terminal() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let alias = repo.root.join("worktree").join("alias");
    symlink(&worktree, &alias).unwrap();
    let cwd = worktree.join("nested");
    fs::create_dir(&cwd).unwrap();
    let pane = TargetToken([1; 32]);
    let sibling = TargetToken([2; 32]);
    let targets = vec![(pane, cwd.clone()), (sibling, repo.root.clone())];
    let pipeline_task = task(repo.project, alias.clone());
    let goal = pipeline_task.goal;
    let id = pipeline_task.id;
    let classifier = Classifier::for_test(repo.home.clone());
    let one = registered(
        vec![repo.project()],
        vec![pipeline_task, task(repo.project, cwd)],
    );
    let observations = poll(
        &classifier,
        &one,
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
    let sibling_view = view(&observations, sibling, &CURRENT);
    assert_eq!(sibling_view["worktree_task"]["is"], "unknown");
    assert_ne!(sibling_view["worktree_id"], shown["worktree_id"]);

    // A Task row was skipped: the single remaining Task is not runtime.
    let incomplete = Projection {
        tasks_complete: false,
        ..registered(one.projects.clone(), one.tasks.clone())
    };
    let observations = poll(
        &classifier,
        &incomplete,
        targets.clone(),
        COCKPIT_GIT_PROBES_PER_POLL,
    );
    assert_eq!(
        view(&observations, pane, &CURRENT)["worktree_task"],
        json!({"is": "unknown", "reason": "tasks_incomplete"})
    );

    let first = task(repo.project, alias);
    let second = task(repo.project, worktree.clone());
    let ids = [first.id, second.id];
    let observations = poll(
        &classifier,
        &registered(vec![repo.project()], vec![first, second]),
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
    assert_eq!(row["worktree_id"], shown["worktree_id"]);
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
    assert_eq!(limited["worktree_id"], shown["worktree_id"]);
    assert_eq!(
        limited["worktree"],
        json!({"is": "unavailable", "reason": "overview_byte_limit"})
    );
}

// Sol r3 M1 mutation: give `rev-list` (or `rev-parse --verify`) the revision
// `refs/heads/<base>` instead of the object ID read for that exact ref. Git then completes the missing branch to
// `refs/tags/refs/heads/<base>`, whose root set is the registered one, and
// the Project stays `inferred`.
#[test]
fn t_attr_reads_the_base_only_as_the_exact_branch() {
    let repo = Repo::new();
    let mut project = repo.project();
    project.base = "gone".into();
    let main = repo.git(&["rev-parse", "refs/heads/main"]);
    repo.git(&["branch", "gone", &main]);
    let projection = registered(vec![project], vec![]);
    assert_eq!(
        probe(&repo, &projection, &repo.root)["project"]["value"],
        json!(repo.project)
    );
    // The branch is deleted; a tag whose full name ends in the branch ref
    // points to the same history.
    repo.git(&["branch", "-D", "gone"]);
    repo.git(&["update-ref", "refs/tags/refs/heads/gone", &main]);
    assert_eq!(
        probe(&repo, &projection, &repo.root)["project"],
        json!({"is": "unknown", "reason": "git_history_unavailable"})
    );
}

// Sol r4 M1 mutation: read the base by name again (`show-ref --verify
// --hash refs/heads/<base>` or `rev-parse --verify`). On this Mac's
// case-insensitive filesystem Git then opens the loose ref
// `refs/heads/GONE` for the requested `refs/heads/gone`, and the Project
// stays `inferred`. (On a case-sensitive filesystem the mutation passes.)
#[test]
fn t_attr_does_not_read_a_branch_that_differs_only_in_case() {
    let repo = Repo::new();
    let mut project = repo.project();
    project.base = "gone".into();
    let main = repo.git(&["rev-parse", "refs/heads/main"]);
    let projection = registered(vec![project], vec![]);
    // Only another case of the branch, and the tag that revision lookup
    // would complete `refs/heads/gone` to, carry the registered history.
    repo.git(&["update-ref", "refs/heads/GONE", &main]);
    repo.git(&["update-ref", "refs/tags/refs/heads/gone", &main]);
    assert_eq!(
        probe(&repo, &projection, &repo.root)["project"],
        json!({"is": "unknown", "reason": "git_history_unavailable"})
    );
    // Control: the exact branch name is read.
    repo.git(&["update-ref", "-d", "refs/heads/GONE"]);
    repo.git(&["update-ref", "refs/heads/gone", &main]);
    assert_eq!(
        probe(&repo, &projection, &repo.root)["project"]["value"],
        json!(repo.project)
    );
}

/// Every terminal whose association names `listed_on_worktree_row` finds a
/// worktree row with its `worktree_id`.
fn assert_rows_found(lookups: &[Lookup<'_>], upgrades: &[Option<Value>], rows: &[Value]) -> usize {
    let mut pointing = 0;
    for (lookup, upgrade) in lookups.iter().zip(upgrades) {
        let shown = upgrade
            .clone()
            .unwrap_or_else(|| summary(*lookup, &CURRENT));
        if shown["worktree_task"]["reason"] == matching::ON_WORKTREE_ROW {
            pointing += 1;
            assert!(
                rows.iter()
                    .any(|row| row["worktree_id"] == shown["worktree_id"]),
                "{shown}"
            );
        }
    }
    pointing
}

// Sol r3 M3 mutations: take terminal details (or another row's candidate
// fields) from the budget before every row's Task ID list, so a crowded
// reply leaves some two-candidate row at its count; or keep
// `listed_on_worktree_row` on a terminal whose worktree row did not fit.
#[test]
fn t_attr_reserves_every_worktree_task_id_list_before_terminal_details() {
    let repo = Repo::new();
    let ours = repo.worktree("task-branch");
    let alias = repo.root.join("worktree").join("alias");
    symlink(&ours, &alias).unwrap();
    let crowd_a = repo.worktree("crowd-a");
    let crowd_b = repo.worktree("crowd-b");
    let first = task(repo.project, alias.clone());
    let second = task(repo.project, ours.clone());
    let ids = json!([first.id, second.id]);
    let tasks = vec![
        first,
        second,
        task(repo.project, crowd_a.clone()),
        task(repo.project, crowd_a.clone()),
        task(repo.project, crowd_b.clone()),
        task(repo.project, crowd_b.clone()),
    ];
    let ours_token = TargetToken([20; 32]);
    let targets = vec![
        (ours_token, alias),
        (TargetToken([21; 32]), ours.clone()),
        (TargetToken([22; 32]), crowd_a),
        (TargetToken([23; 32]), crowd_b),
        (TargetToken([24; 32]), repo.root.clone()),
    ];
    let classifier = Classifier::for_test(repo.home.clone());
    let observations = poll(
        &classifier,
        &registered(vec![repo.project()], tasks),
        targets.clone(),
        COCKPIT_GIT_PROBES_PER_POLL,
    );
    let lookups: Vec<_> = targets
        .iter()
        .map(|(token, _)| Lookup::Observed(&observations[token]))
        .collect();
    let ours_view = view(&observations, ours_token, &CURRENT);
    assert_eq!(
        ours_view["worktree_task"],
        json!({"is": "ambiguous", "count": 2, "reason": "listed_on_worktree_row"})
    );

    // Exactly the bytes of every worktree row with its Task IDs: nothing is
    // left for any terminal detail or candidate fields.
    let mut worktrees = BTreeMap::new();
    for (id, root, tasks) in lookups.iter().filter_map(|l| l.candidates(&CURRENT)) {
        worktrees.entry(id).or_insert((root, tasks));
    }
    assert_eq!(worktrees.len(), 3);
    let exact: usize = worktrees
        .iter()
        .map(|(id, (root, tasks))| {
            serde_json::to_value(WorktreeRow::new(*id, root, tasks, RowDetail::TaskIds))
                .unwrap()
                .to_string()
                .len()
                + 1
        })
        .sum();
    let mut budget = exact;
    let (upgrades, rows) = details(&lookups, &CURRENT, &mut budget);
    assert_eq!(budget, 0);
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert_eq!(row["tasks"]["reason"], "listed_by_task_id", "{row}");
    }
    let row = rows
        .iter()
        .find(|row| row["worktree_id"] == ours_view["worktree_id"])
        .expect("our worktree row");
    assert_eq!(
        row["tasks"],
        json!({"is": "ambiguous", "count": 2, "reason": "listed_by_task_id"})
    );
    assert_eq!(row["worktree"], json!(ours));
    assert_eq!(row["task_ids"], ids);
    assert!(upgrades.iter().all(Option::is_none));
    // The two terminals in our worktree and one in each crowd worktree.
    assert_eq!(assert_rows_found(&lookups, &upgrades, &rows), 4);

    // No row fits: no terminal points to one.
    let mut budget = 0;
    let (upgrades, rows) = details(&lookups, &CURRENT, &mut budget);
    assert!(rows.is_empty());
    assert_eq!(assert_rows_found(&lookups, &upgrades, &rows), 0);
    let ours_shown = upgrades[0].as_ref().expect("replaced summary");
    assert_eq!(
        ours_shown["worktree_task"],
        json!({"is": "ambiguous", "count": 2, "reason": "overview_byte_limit"})
    );
    assert_eq!(ours_shown["worktree_id"], ours_view["worktree_id"]);
}

/// The bytes of a worktree row at `detail`, without its separator.
fn row_bytes((id, root, tasks): (FileId, &Path, &[Task]), detail: RowDetail) -> usize {
    serde_json::to_value(WorktreeRow::new(id, root, tasks, detail))
        .unwrap()
        .to_string()
        .len()
}

// Sol r4 M3 mutations: reserve every worktree's count row before any Task ID
// list (the round 3 order); with room for one list and the other counts but
// one byte short, our list is then pushed out by count rows alone. Also
// caught when a crowd worktree's `worktree_id` sorts before ours (the crowds
// are created first for that): take the rows in `worktree_id` order instead
// of ascending list size, so a larger list takes the room of ours.
#[test]
fn t_attr_reserves_each_worktree_row_whole_in_one_pass() {
    let repo = Repo::new();
    let crowd_a = repo.worktree("crowd-a");
    let crowd_b = repo.worktree("crowd-b");
    let ours = repo.worktree("t");
    let alias = repo.root.join("worktree").join("alias");
    symlink(&ours, &alias).unwrap();
    let first = task(repo.project, alias.clone());
    let second = task(repo.project, ours.clone());
    let ids = json!([first.id, second.id]);
    let tasks = vec![
        first,
        second,
        task(repo.project, crowd_a.clone()),
        task(repo.project, crowd_a.clone()),
        task(repo.project, crowd_b.clone()),
        task(repo.project, crowd_b.clone()),
    ];
    let ours_token = TargetToken([30; 32]);
    let targets = vec![
        (ours_token, alias),
        (TargetToken([31; 32]), ours.clone()),
        (TargetToken([32; 32]), crowd_a),
        (TargetToken([33; 32]), crowd_b),
    ];
    let classifier = Classifier::for_test(repo.home.clone());
    let observations = poll(
        &classifier,
        &registered(vec![repo.project()], tasks),
        targets.clone(),
        COCKPIT_GIT_PROBES_PER_POLL,
    );
    let lookups: Vec<_> = targets
        .iter()
        .map(|(token, _)| Lookup::Observed(&observations[token]))
        .collect();
    let ours_view = view(&observations, ours_token, &CURRENT);
    let mut worktrees = BTreeMap::new();
    for (id, root, tasks) in lookups.iter().filter_map(|l| l.candidates(&CURRENT)) {
        worktrees.entry(id).or_insert((root, tasks));
    }
    assert_eq!(worktrees.len(), 3);
    let (ours_id, others): (Vec<_>, Vec<_>) = worktrees
        .iter()
        .map(|(id, (root, tasks))| (*id, *root, *tasks))
        .partition(|(id, _, _)| id.label() == ours_view["worktree_id"]);
    let [ours_row] = ours_id.as_slice() else {
        panic!("our worktree: {ours_view}");
    };
    let [crowd, other] = others.as_slice() else {
        panic!("two crowd worktrees");
    };
    let listed = row_bytes(*ours_row, RowDetail::TaskIds);
    let (crowd_count, other_count) = (
        row_bytes(*crowd, RowDetail::Count),
        row_bytes(*other, RowDetail::Count),
    );
    // Preconditions of the scenario: our list is the smallest, and no crowd
    // list fits in what is left after ours.
    for row in [crowd, other] {
        assert!(row_bytes(*row, RowDetail::TaskIds) > listed);
        assert!(row_bytes(*row, RowDetail::TaskIds) + 1 > crowd_count + 1 + other_count);
    }

    // Room for our list and one count row, one byte short of the second.
    let mut budget = listed + 1 + crowd_count + 1 + other_count;
    let (upgrades, rows) = details(&lookups, &CURRENT, &mut budget);
    assert_eq!(rows.len(), 2, "{rows:?}");
    let row = rows
        .iter()
        .find(|row| row["worktree_id"] == ours_view["worktree_id"])
        .expect("our worktree row");
    assert_eq!(
        row["tasks"],
        json!({"is": "ambiguous", "count": 2, "reason": "listed_by_task_id"})
    );
    assert_eq!(row["worktree"], json!(ours));
    assert_eq!(row["task_ids"], ids);
    let counted = rows
        .iter()
        .find(|row| row["worktree_id"] != ours_view["worktree_id"])
        .unwrap();
    assert_eq!(
        counted["tasks"],
        json!({"is": "ambiguous", "count": 2, "reason": "overview_byte_limit"})
    );
    assert!(counted.get("task_ids").is_none());
    // Both terminals of ours and the one of the counted worktree point to a
    // row; the terminal of the worktree without a row names the limit.
    assert_eq!(assert_rows_found(&lookups, &upgrades, &rows), 3);
    let limited: Vec<_> = lookups
        .iter()
        .zip(&upgrades)
        .filter_map(|(lookup, upgrade)| {
            let shown = upgrade
                .clone()
                .unwrap_or_else(|| summary(*lookup, &CURRENT));
            (shown["worktree_task"]["reason"] == matching::BYTE_LIMIT)
                .then(|| shown["worktree_task"].clone())
        })
        .collect();
    assert_eq!(
        limited,
        [json!({"is": "ambiguous", "count": 2, "reason": "overview_byte_limit"})]
    );
}

// Rule 1 / Sol r2 M1 mutation: remember root-commit sets by
// `(common_dir, base OID)` between polls (the shallow boundary then hides
// the changed history).
#[test]
fn t_attr_reads_the_base_history_in_every_poll() {
    let repo = Repo::new();
    let project = repo.project();
    repo.git(&["commit", "--allow-empty", "-m", "second"]);
    let head = repo.git(&["rev-parse", "main"]);
    let projection = registered(vec![project], vec![]);
    let token = TargetToken([3; 32]);
    let classifier = Classifier::for_test(repo.home.clone());
    let observe = || {
        view(
            &poll(
                &classifier,
                &projection,
                vec![(token, repo.root.clone())],
                COCKPIT_GIT_PROBES_PER_POLL,
            ),
            token,
            &CURRENT,
        )
    };
    assert_eq!(observe()["project"]["value"], json!(repo.project));
    // Same base OID, different root set: the history is now shallow at HEAD.
    let shallow = repo.root.join(".git").join("shallow");
    fs::write(&shallow, format!("{head}\n")).unwrap();
    assert_eq!(observe()["project"]["is"], "unregistered");
    fs::remove_file(&shallow).unwrap();
    assert_eq!(observe()["project"]["value"], json!(repo.project));
}

// Rule 1 mutations: compare only paths (no `Mismatch` after the base history
// changes), miss a physical move, or treat an unread history as unchanged.
#[test]
fn t_attr_checks_a_probe_against_a_stored_key() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let projection = registered(vec![repo.project()], vec![]);
    let read = |cwd: &Path, budget| match probe_one(&repo, &projection, cwd, budget) {
        Found::Probe(probe) => probe,
        _ => panic!("probe of {cwd:?}"),
    };
    let stored = read(&worktree, COCKPIT_GIT_PROBES_PER_POLL)
        .key(repo.project)
        .unwrap();
    let check = |probe: Arc<Probe>| probe.check(&stored, repo.project);
    assert_eq!(
        check(read(&worktree, COCKPIT_GIT_PROBES_PER_POLL)),
        KeyCheck::Same
    );
    assert_eq!(
        check(read(&repo.root, COCKPIT_GIT_PROBES_PER_POLL)),
        KeyCheck::Moved
    );
    let moved = repo.root.join("worktree").join("moved");
    repo.git(&[
        "worktree",
        "move",
        worktree.to_str().unwrap(),
        moved.to_str().unwrap(),
    ]);
    let moved = moved.canonicalize().unwrap();
    assert_eq!(
        check(read(&moved, COCKPIT_GIT_PROBES_PER_POLL)),
        KeyCheck::Moved
    );
    // Location only: the base history was not read.
    assert_eq!(check(read(&moved, 1)), KeyCheck::Unverified);

    let unrelated = repo.git(&["commit-tree", "HEAD^{tree}", "-m", "unrelated root"]);
    repo.git(&["update-ref", "refs/heads/main", &unrelated]);
    assert_eq!(
        check(read(&moved, COCKPIT_GIT_PROBES_PER_POLL)),
        KeyCheck::Mismatch
    );
}

// Sol r1 M1 mutations: read a base history again for another worktree of the
// same repository, or probe one working directory twice.
#[test]
fn t_attr_classifies_two_projects_and_three_worktrees_in_one_poll() {
    let first = Repo::new();
    let second = Repo::new();
    let linked = first.worktree("task-branch");
    let classifier = Classifier::for_test(first.home.clone());
    let projection = registered(vec![first.project(), second.project()], vec![]);
    let targets = vec![
        (TargetToken([4; 32]), first.root.clone()),
        (TargetToken([5; 32]), linked.clone()),
        (TargetToken([10; 32]), linked),
        (TargetToken([6; 32]), second.root.clone()),
    ];
    let expect = [first.project, first.project, first.project, second.project];
    // Three locations and, per `(common_dir, base)`, one exact branch read
    // and one history read: 3 + 2 × 2 = 7 invocations, within
    // COCKPIT_GIT_PROBES_PER_POLL, in every poll.
    let needed = 7;
    assert!(needed <= COCKPIT_GIT_PROBES_PER_POLL);
    for _ in 0..2 {
        let observations = poll(&classifier, &projection, targets.clone(), needed);
        for ((token, _), project) in targets.iter().zip(expect) {
            let shown = view(&observations, *token, &CURRENT);
            assert_eq!(shown["project"]["is"], "inferred", "{shown}");
            assert_eq!(shown["project"]["value"], json!(project));
            assert_eq!(shown["branch"]["is"], "inferred", "{shown}");
        }
    }
}

// Opus M1 mutations: drop the Project-root check, check it after the Git
// location call, accept a `..` component, or compare the root as a string
// prefix of another name (`/repo2` inside `/repo`).
#[test]
fn t_assoc_runs_no_git_outside_project_roots() {
    let repo = Repo::new();
    let mut projection = registered(vec![repo.project()], vec![]);
    let mut neighbour = repo.root.clone().into_os_string();
    neighbour.push("2");
    for outside in [
        PathBuf::from("/net/cockpit-test.invalid/export"),
        repo.root.parent().unwrap().join("home"),
        repo.root.join("..").join("home"),
        PathBuf::from(neighbour),
        PathBuf::from("relative/path"),
    ] {
        let mut git = GitPoll::new(&repo.home, COCKPIT_GIT_PROBES_PER_POLL, deadline());
        let found = matching::probe(
            std::slice::from_ref(&outside),
            &projection,
            &mut git,
            &InFlight::default(),
        );
        assert_eq!(git.started(), 0, "{outside:?}");
        assert_eq!(
            shown(&found[0])["project"],
            json!({"is": "unregistered"}),
            "{outside:?}"
        );
        assert_eq!(
            shown(&found[0])["worktree"],
            json!({"is": "unknown", "reason": "outside_project_roots"})
        );
    }
    // Inside the root, the probe starts Git: the location, the exact base
    // branch and its history.
    let mut git = GitPoll::new(&repo.home, COCKPIT_GIT_PROBES_PER_POLL, deadline());
    matching::probe(
        std::slice::from_ref(&repo.root),
        &projection,
        &mut git,
        &InFlight::default(),
    );
    assert_eq!(git.started(), 3);
    // With an incomplete Project list, outside is unknown, still without Git.
    projection.projects_complete = false;
    let mut git = GitPoll::new(&repo.home, COCKPIT_GIT_PROBES_PER_POLL, deadline());
    let found = matching::probe(
        &[PathBuf::from("/net/cockpit-test.invalid/export")],
        &projection,
        &mut git,
        &InFlight::default(),
    );
    assert_eq!(git.started(), 0);
    assert_eq!(
        shown(&found[0])["project"],
        json!({"is": "unknown", "reason": "projects_incomplete"})
    );
}

// Opus r2 L-1 mutation: remove the root check after the Git location probe.
#[test]
fn t_assoc_rejects_a_symlink_to_a_worktree_outside_project_roots() {
    let repo = Repo::new();
    // Keep Git metadata within the registered root to exercise the root check.
    let outside = repo.root.with_file_name("outside-worktree");
    repo.git(&[
        "worktree",
        "add",
        "-b",
        "outside-branch",
        outside.to_str().unwrap(),
        "main",
    ]);
    let link = repo.root.join("outside");
    symlink(&outside, &link).unwrap();
    let projection = registered(vec![repo.project()], vec![]);

    let head_reads_before = worktree::HEAD_READS.get();
    let shown = probe(&repo, &projection, &link);
    assert_eq!(worktree::HEAD_READS.get(), head_reads_before);
    assert_eq!(shown["project"], json!({"is": "unregistered"}));
    let outside_roots = json!({"is": "unknown", "reason": "outside_project_roots"});
    assert_eq!(shown["worktree"], outside_roots);
    assert_eq!(shown["branch"], outside_roots);
    assert!(shown.get("worktree_id").is_none());
}

// Opus L-A mutation: drop the git_dir check. The second probe must fail
// under that mutation because its common_dir already passes the root check.
#[test]
fn t_assoc_rejects_a_gitfile_pointing_outside_project_roots() {
    let repo = Repo::new();
    let outside = Repo::new();
    let git_dir = outside.root.join(".git");
    let cwd = repo.root.join("gitfile-worktree");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join(".git"), format!("gitdir: {}\n", git_dir.display())).unwrap();
    let projection = registered(vec![repo.project()], vec![]);

    let assert_outside = || {
        let head_reads_before = worktree::HEAD_READS.get();
        let shown = probe(&repo, &projection, &cwd);
        assert_eq!(worktree::HEAD_READS.get(), head_reads_before);
        let outside_roots = json!({"is": "unknown", "reason": "outside_project_roots"});
        assert_eq!(shown["worktree"], outside_roots);
        assert_eq!(shown["branch"], outside_roots);
        assert!(shown.get("worktree_id").is_none());
    };
    assert_outside();

    // Use an in-root common directory distinct from the registered one.
    let nested = repo.root.join("nested");
    fs::create_dir(&nested).unwrap();
    git(&repo.home, &nested, &["init", "--initial-branch=main"]);
    fs::write(
        git_dir.join("commondir"),
        format!("{}\n", nested.join(".git").display()),
    )
    .unwrap();
    assert_outside();
}

// Opus L-A mutation: drop the registered common_dir equality allowance.
#[test]
fn t_assoc_accepts_a_registered_separate_git_dir() {
    let repo = Repo::new();
    let mut project = repo.project();
    let git_dir = repo.root.with_file_name("separate-git-dir");
    repo.git(&["init", "--separate-git-dir", git_dir.to_str().unwrap()]);
    project.repository.common_dir = git_dir.canonicalize().unwrap();
    let projection = registered(vec![project], vec![]);

    let shown = probe(&repo, &projection, &repo.root);
    assert_eq!(
        shown["project"],
        json!({"is": "inferred", "value": repo.project, "rule_id": "git_common_dir_and_base_roots"}),
    );
    assert_eq!(
        shown["branch"],
        json!({"is": "inferred", "value": "main", "rule_id": "git_head_file"}),
    );
}

// Sol r1 M2 / r2 M2 mutations: ignore the projection epoch when attributing,
// keep the Project of an old epoch, or still list its worktree candidates.
#[test]
fn t_attr_drops_values_from_a_projection_that_is_no_longer_current() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let token = TargetToken([7; 32]);
    let classifier = Classifier::for_test(repo.home.clone());
    let tasks = vec![
        task(repo.project, worktree.clone()),
        task(repo.project, worktree.clone()),
    ];
    let observations = poll(
        &classifier,
        &registered(vec![repo.project()], tasks),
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

// Rule 5 / Sol r2 M6 mutation: deduplicate in-flight work by Task path only
// (a stuck working directory is then probed again by every poll).
#[test]
fn t_assoc_skips_a_working_directory_still_probed_by_another_worker() {
    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let classifier = Classifier::for_test(repo.home.clone());
    let projection = registered(vec![repo.project()], vec![]);
    let stuck = TargetToken([11; 32]);
    let free = TargetToken([12; 32]);
    // Another worker is still in this directory's Git or filesystem call.
    let held = classifier.shared.in_flight.claim(&repo.root).unwrap();
    let observations = poll(
        &classifier,
        &projection,
        vec![(stuck, repo.root.clone()), (free, worktree)],
        COCKPIT_GIT_PROBES_PER_POLL,
    );
    let busy = view(&observations, stuck, &CURRENT);
    assert_eq!(
        busy["project"],
        json!({"is": "unknown", "reason": "association_busy"})
    );
    assert!(busy["worktree"].get("value").is_none());
    assert_eq!(
        view(&observations, free, &CURRENT)["project"]["value"],
        json!(repo.project)
    );
    drop(held);
    let observations = poll(
        &classifier,
        &projection,
        vec![(stuck, repo.root.clone())],
        COCKPIT_GIT_PROBES_PER_POLL,
    );
    assert_eq!(
        view(&observations, stuck, &CURRENT)["project"]["value"],
        json!(repo.project)
    );
}

// Mutations: remove the timeout on the caller's wait for the worker, hold a
// shared lock across Git or stat, or wait for a path another worker is stat'ing.
#[tokio::test(start_paused = true)]
async fn t_assoc_slow_path_does_not_stop_later_associations() {
    const STALLED_WAIT: Duration = Duration::from_millis(100);

    let repo = Repo::new();
    let worktree = repo.worktree("task-branch");
    let slow = PathBuf::from("/synthetic/slow/worktree");
    let (reached, stuck) = mpsc::channel();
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
    let mut classifier = Classifier::with_stat(
        repo.home.clone(),
        Box::new(stat),
        TEST_TIMEOUT,
        STALLED_WAIT,
    );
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

    {
        let mut first = std::pin::pin!(classifier.poll(basis(), targets.clone()));
        // Start the worker and wait for its stall without yielding to Tokio's
        // paused clock. The worker runs on a separate OS thread.
        let pending = std::future::poll_fn(|cx| std::task::Poll::Ready(first.as_mut().poll(cx)));
        assert!(pending.await.is_pending());
        stuck
            .recv_timeout(TEST_TIMEOUT)
            .expect("worker reached stat");
        let timed_out = tokio::time::timeout(STALLED_WAIT * 2, first)
            .await
            .expect("the caller has a deadline");
        assert_eq!(timed_out.err(), Some(TIMEOUT));
    }

    // Keep the first worker blocked while later polls use real time.
    tokio::time::resume();
    classifier.assoc_timeout = TEST_TIMEOUT;
    for _ in 0..2 {
        let observations = classifier.poll(basis(), targets.clone()).await.unwrap();
        let shown = view(&observations, targets[0].0, &CURRENT);
        assert_eq!(shown["project"]["value"], json!(repo.project));
        assert_eq!(
            shown["worktree_task"],
            json!({"is": "unknown", "reason": "task_paths_incomplete"})
        );
    }
    release.send(()).unwrap();
    // The stuck worker ends and frees its slot.
    let freed = deadline();
    while classifier.shared.workers.load(Ordering::SeqCst) > 0 {
        assert!(Instant::now() < freed);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// T-GIT-ENV mutation: remove env_clear, inherit GIT_DIR/GIT_WORK_TREE or
// relax the fixed PATH, home, global config, optional-lock, system config,
// prompt or fetch settings.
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
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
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
    assert_eq!(
        worktree::head_branch(&location.git_dir).as_deref(),
        Ok("main")
    );
    assert_eq!(
        poll.roots(&location, "main").map(|roots| roots.len()),
        Some(1)
    );
}

// Opus L1 mutations: drop `GIT_ALLOW_PROTOCOL=` and `GIT_NO_LAZY_FETCH=1`
// (the lazy fetch of the missing commit runs the `ext::` command), or probe
// with a command that reads the index or runs hooks (`status`, `checkout`).
#[test]
fn t_git_probe_runs_no_repository_program_and_fetches_nothing() {
    let repo = Repo::new();
    repo.git(&["commit", "--allow-empty", "-m", "second"]);
    let projection = registered(vec![repo.project()], vec![]);
    let marker = repo.root.parent().unwrap().join("marker");
    let marker_text = marker.to_str().unwrap();
    let script = repo.root.parent().unwrap().join("program");
    fs::write(&script, format!("#!/bin/sh\ntouch '{marker_text}'\n")).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let hooks = repo.root.parent().unwrap().join("hooks");
    fs::create_dir(&hooks).unwrap();
    for hook in [
        "post-checkout",
        "post-index-change",
        "reference-transaction",
        "pre-auto-gc",
        "fsmonitor-watchman",
    ] {
        symlink(&script, hooks.join(hook)).unwrap();
    }
    let script_text = script.to_str().unwrap();
    let hooks_text = hooks.to_str().unwrap();
    let fetch = format!("ext::sh -c touch% {marker_text}");
    for (key, value) in [
        ("core.fsmonitor", script_text),
        ("core.hooksPath", hooks_text),
        ("core.repositoryformatversion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.url", fetch.as_str()),
        ("remote.origin.promisor", "true"),
        ("protocol.ext.allow", "always"),
    ] {
        repo.git(&["config", key, value]);
    }
    // The base history now needs a commit that is missing locally.
    let initial = repo.git(&["rev-list", "--max-parents=0", "main"]);
    let (directory, file) = initial.split_at(2);
    fs::remove_file(repo.root.join(".git/objects").join(directory).join(file)).unwrap();

    let found = probe(&repo, &projection, &repo.root);
    assert_eq!(found["worktree"]["value"], json!(repo.root));
    assert_eq!(
        found["project"],
        json!({"is": "unknown", "reason": "git_history_unavailable"})
    );
    assert!(!marker.exists(), "a repository program or fetch ran");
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

// Mutation: pass a base name that Git would read as an option, a range or a
// reflog expression.
#[test]
fn branch_names_reach_git_only_when_valid() {
    for valid in ["main", "feature/issue-122", "release-1.2"] {
        assert!(worktree::branch_name(valid), "{valid}");
    }
    for invalid in [
        "", "-main", "a..b", "a@{1}", "@{-1}", "a b", "a~1", "a^", "a:b", "/a", "a/", "a//b", ".a",
        "a/.b", "a.lock", "a.", "a\\b", "a*", "a?", "a[",
    ] {
        assert!(!worktree::branch_name(invalid), "{invalid:?}");
    }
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
