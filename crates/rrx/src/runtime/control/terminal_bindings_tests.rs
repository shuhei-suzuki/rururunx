use super::*;
use crate::{
    config::{AgentConfig, Config},
    domain::Project,
    runtime::tests::{ControlFixture, plan},
};

fn fixture() -> ControlFixture {
    ControlFixture::configured(|_| {
        let mut config = Config::default();
        config.agents.insert(
            "worker".into(),
            AgentConfig {
                provider: Some("claude".into()),
                command: vec!["/bin/true".into()],
                ..Default::default()
            },
        );
        config
    })
}

fn binding_project(f: &ControlFixture, name: &str) -> (Project, WorktreeKey) {
    let root = f.project.root.with_file_name(name);
    let worktree = WorktreeKey {
        common_dir: root.join(".git"),
        git_dir: root.join(".git"),
        worktree_root: root.clone(),
        root_dev: 1,
        root_ino: 2,
        base_root_commits: vec!["a".repeat(40)],
    };
    let identity =
        serde_json::to_string(&(&worktree.common_dir, &worktree.base_root_commits)).unwrap();
    let mut project = Project::new(name.into(), root, identity, "main".into());
    f.store().lock().unwrap().put_project(&mut project).unwrap();
    (project, worktree)
}

fn target(pane_id: &str) -> TerminalBindingTarget {
    TerminalBindingTarget::Tmux {
        generation: TmuxServerGeneration {
            socket_path: "/tmp/example".into(),
            server_pid: "12".into(),
            start_time: "100".into(),
            version: "3.6".into(),
        },
        session_id: "$1".into(),
        window_id: "@2".into(),
        pane_id: pane_id.into(),
        pane_pid: "123".into(),
    }
}

async fn call(f: &ControlFixture, action: ControlAction) -> ControlResponse {
    f.runtime
        .handle_control(&f.socket, f.request(action))
        .await
        .unwrap()
}

async fn changed(
    f: &ControlFixture,
    action: ControlAction,
    expected_state: TerminalBindingState,
) -> (BindingId, u64) {
    let ControlResponse::TerminalBindingChanged { id, version, state } = call(f, action).await
    else {
        panic!("expected terminal binding change");
    };
    assert_eq!(state, expected_state);
    (id, version)
}

async fn refused(f: &ControlFixture, action: ControlAction, expected_reason: UnavailableReason) {
    let before = f.store().lock().unwrap().cockpit_test_fingerprint();
    let request = f.request(action);
    let request_id = request.request_id;
    let response = f.runtime.handle_control(&f.socket, request).await.unwrap();
    assert!(
        matches!(response, ControlResponse::Unavailable { request_id: id, reason }
            if id == request_id && reason == expected_reason),
        "{response:?}"
    );
    assert_eq!(f.store().lock().unwrap().cockpit_test_fingerprint(), before);
}

// T-BIND-CAS mutations: ignore the id at a recycled version, drop target or
// Project equality, skip any Project/Goal version or repository identity check,
// or treat an absent Goal as a wildcard.
#[tokio::test]
async fn t_bind_cas_checks_confirmed_preimages() {
    use TerminalBindingExpected::{Absent, Record};
    use TerminalBindingState::{Cleared, Live};
    use UnavailableReason::{
        TerminalBindingGoalChanged, TerminalBindingPreimageChanged, TerminalBindingProjectChanged,
        TerminalBindingRepositoryMismatch,
    };

    let mut f = fixture();
    let (mut project, worktree) = binding_project(&f, "binding-project");
    let (foreign, foreign_worktree) = binding_project(&f, "foreign-project");
    f.project = foreign.clone();
    let foreign_goal = f.create(plan()).await;
    f.project = project.clone();
    let goal_id = f.create(plan()).await;
    let other_goal_id = f.create(plan()).await;
    let goal = |id| TerminalBindingGoal {
        id,
        expected_version: f.store().lock().unwrap().goal(id).unwrap().unwrap().version,
    };
    let stale_goal = goal(goal_id);
    let pane = target("%3");
    let other_pane = target("%4");
    let set = |project: &Project,
               worktree: &WorktreeKey,
               target: &TerminalBindingTarget,
               goal,
               expected| {
        ControlAction::TerminalBindingSet {
            project: project.id,
            expected_project_version: project.version,
            goal,
            target: target.clone(),
            worktree: worktree.clone(),
            issue: Some(17),
            expected,
        }
    };
    let (id, version) = changed(
        &f,
        set(&project, &worktree, &pane, Some(stale_goal), Absent {}),
        Live,
    )
    .await;
    assert_eq!(version, 1);
    let record = Record { id, version };
    let (plain_id, plain_version) = changed(
        &f,
        set(&project, &worktree, &other_pane, None, Absent {}),
        Live,
    )
    .await;
    let stale_project = project.clone();
    project.name.push_str("-updated");
    f.store().lock().unwrap().put_project(&mut project).unwrap();
    assert!(project.version > stale_project.version);
    let response = call(
        &f,
        ControlAction::SetGoalLifecycle {
            project: project.id,
            goal: goal_id,
            expected_goal: stale_goal.expected_version,
            target: GoalControl::Pause,
            reason: "advance the Goal version".into(),
        },
    )
    .await;
    assert!(matches!(
        response,
        ControlResponse::GoalLifecycleChanged { .. }
    ));
    let goal_version = goal(goal_id);
    assert!(goal_version.expected_version > stale_goal.expected_version);
    let first = set(&project, &worktree, &pane, Some(goal_version), Absent {});
    let mismatched_common = WorktreeKey {
        common_dir: worktree.common_dir.with_file_name("other-common"),
        ..worktree.clone()
    };
    let mismatched_roots = WorktreeKey {
        base_root_commits: vec!["b".repeat(40)],
        ..worktree.clone()
    };

    for (action, reason) in [
        (first.clone(), TerminalBindingPreimageChanged),
        (
            set(&foreign, &foreign_worktree, &pane, None, Absent {}),
            TerminalBindingPreimageChanged,
        ),
        (
            set(&stale_project, &worktree, &pane, Some(goal_version), record),
            TerminalBindingProjectChanged,
        ),
        (
            set(&project, &worktree, &pane, Some(stale_goal), record),
            TerminalBindingGoalChanged,
        ),
        (
            set(&project, &worktree, &pane, Some(goal(foreign_goal)), record),
            TerminalBindingGoalChanged,
        ),
        (
            set(
                &project,
                &mismatched_common,
                &pane,
                Some(goal_version),
                record,
            ),
            TerminalBindingRepositoryMismatch,
        ),
        (
            set(
                &project,
                &mismatched_roots,
                &pane,
                Some(goal_version),
                record,
            ),
            TerminalBindingRepositoryMismatch,
        ),
        (
            set(&project, &worktree, &other_pane, Some(goal_version), record),
            TerminalBindingPreimageChanged,
        ),
        (
            set(&foreign, &foreign_worktree, &pane, None, record),
            TerminalBindingPreimageChanged,
        ),
    ] {
        refused(&f, action, reason).await;
    }

    let clear = |id, version, project: &Project, target_key: &str, goal| {
        ControlAction::TerminalBindingClear {
            id,
            expected_version: version,
            expected_target_key: target_key.into(),
            project: project.id,
            expected_project_version: project.version,
            goal,
        }
    };
    let key = pane.target_key().unwrap();
    let other_key = other_pane.target_key().unwrap();
    for (action, reason) in [
        (
            clear(id, version + 1, &project, &key, Some(goal_version)),
            TerminalBindingPreimageChanged,
        ),
        (
            clear(id, version, &project, &other_key, Some(goal_version)),
            TerminalBindingPreimageChanged,
        ),
        (
            clear(id, version, &foreign, &key, Some(goal_version)),
            TerminalBindingPreimageChanged,
        ),
        (
            clear(id, version, &stale_project, &key, Some(goal_version)),
            TerminalBindingProjectChanged,
        ),
        (
            clear(id, version, &project, &key, Some(stale_goal)),
            TerminalBindingGoalChanged,
        ),
        (
            clear(id, version, &project, &key, Some(goal(other_goal_id))),
            TerminalBindingGoalChanged,
        ),
        (
            clear(id, version, &project, &key, None),
            TerminalBindingGoalChanged,
        ),
        (
            clear(
                plain_id,
                plain_version,
                &project,
                &other_key,
                Some(goal_version),
            ),
            TerminalBindingGoalChanged,
        ),
    ] {
        refused(&f, action, reason).await;
    }

    let cleared = changed(
        &f,
        clear(id, version, &project, &key, Some(goal_version)),
        Cleared,
    )
    .await;
    assert_eq!(cleared, (id, version + 1));
    let (recreated, recreated_version) = changed(&f, first, Live).await;
    assert_ne!(recreated, id);
    assert_eq!(recreated_version, version);
    refused(
        &f,
        set(&project, &worktree, &pane, Some(goal_version), record),
        TerminalBindingPreimageChanged,
    )
    .await;

    let update = set(
        &project,
        &worktree,
        &other_pane,
        Some(goal_version),
        Record {
            id: plain_id,
            version: plain_version,
        },
    );
    assert_eq!(
        changed(&f, update, Live).await,
        (plain_id, plain_version + 1)
    );
    let mut blocked = project.clone();
    blocked.state = ProjectState::Blocked;
    f.store().lock().unwrap().put_project(&mut blocked).unwrap();
    refused(
        &f,
        set(
            &blocked,
            &worktree,
            &pane,
            Some(goal_version),
            Record {
                id: recreated,
                version: recreated_version,
            },
        ),
        TerminalBindingProjectChanged,
    )
    .await;
    assert_eq!(
        changed(
            &f,
            clear(
                recreated,
                recreated_version,
                &blocked,
                &key,
                Some(goal_version)
            ),
            Cleared,
        )
        .await,
        (recreated, recreated_version + 1)
    );
    let before = f.store().lock().unwrap().cockpit_test_fingerprint();
    let ControlResponse::TerminalBindingPage { rows, next, .. } = call(
        &f,
        ControlAction::TerminalBindingList {
            project: Some(project.id),
            after: None,
            maximum: COCKPIT_PAGE_MAXIMUM,
        },
    )
    .await
    else {
        panic!("expected a binding page from the read route");
    };
    assert!(next.is_none());
    assert_eq!(rows.len(), 3);
    let cleared = rows.into_iter().find(|row| row.id == id).unwrap();
    let Shown::Value { value: binding } = cleared.body else {
        panic!("retained binding readable");
    };
    assert_eq!(binding.version, version + 1);
    assert_eq!(binding.state, Cleared);
    assert_eq!(binding.target.target_key().unwrap(), key);
    assert_eq!(binding.goal, Some(goal_id));
    assert_eq!(binding.worktree, worktree);
    assert_eq!(f.store().lock().unwrap().cockpit_test_fingerprint(), before);
}

// T-BIND-CAS mutations: drop or weaken the Set size check (an above-bound
// Set or Record update is stored), or raise TERMINAL_BINDING_SET_BYTES to the
// List cap (the cleared row is withheld as TooLarge).
#[tokio::test]
async fn t_bind_cas_set_bound_keeps_bindings_listable_and_clearable() {
    use crate::cli::transport::{self, REQUEST_BYTES};
    use crate::state::TERMINAL_BINDING_SET_BYTES as BOUND;

    let f = fixture();
    let (project, worktree) = binding_project(&f, "binding-project");
    // The stored body for this target and Issue, with the 13-digit times Set writes.
    let body_bytes = |target: &TerminalBindingTarget, issue: Option<u64>| {
        let now = crate::domain::now_ms();
        assert_eq!(now.to_string().len(), 13);
        serde_json::to_string(&TerminalBinding {
            id: crate::domain::BindingId::new(),
            version: 1,
            project_id: project.id,
            goal: None,
            issue,
            target: target.clone(),
            worktree: worktree.clone(),
            confirmed_at: now,
            updated_at: now,
            state: TerminalBindingState::Live,
        })
        .unwrap()
        .len()
    };
    // Quotes are escaped once in the body and again in a Clear's key.
    let padding = BOUND - body_bytes(&target(""), None);
    let padded = |extra: usize| {
        target(&format!(
            "{}{}",
            "\"".repeat(padding / 2),
            "x".repeat(padding % 2 + extra)
        ))
    };
    let at_bound = padded(0);
    let above_bound = padded(1);
    assert_eq!(body_bytes(&at_bound, None), BOUND);
    assert_eq!(body_bytes(&above_bound, None), BOUND + 1);
    // `null` → `12345` adds one byte; version 2 has as many digits as 1.
    assert_eq!(body_bytes(&at_bound, Some(12_345)), BOUND + 1);
    let set = |target: &TerminalBindingTarget, issue, expected| ControlAction::TerminalBindingSet {
        project: project.id,
        expected_project_version: project.version,
        goal: None,
        issue,
        target: target.clone(),
        worktree: worktree.clone(),
        expected,
    };
    let absent = TerminalBindingExpected::Absent {};
    let list = || ControlAction::TerminalBindingList {
        project: Some(project.id),
        after: None,
        maximum: COCKPIT_PAGE_MAXIMUM,
    };

    refused(
        &f,
        set(&above_bound, None, absent),
        UnavailableReason::TerminalBindingTooLarge,
    )
    .await;
    let live = TerminalBindingState::Live;
    let (id, version) = changed(&f, set(&at_bound, None, absent), live).await;
    let ControlResponse::TerminalBindingPage { rows, next, .. } = call(&f, list()).await else {
        panic!("expected a binding page");
    };
    assert!(next.is_none());
    let [row] = rows.as_slice() else {
        panic!("one binding listed");
    };
    let Shown::Value { value: listed } = &row.body else {
        panic!("an at-bound binding is listed as a value: {:?}", row.body);
    };
    assert_eq!(serde_json::to_string(listed).unwrap().len(), BOUND);
    assert_eq!(listed.target, at_bound);
    let record = TerminalBindingExpected::Record { id, version };
    refused(
        &f,
        set(&at_bound, Some(12_345), record),
        UnavailableReason::TerminalBindingTooLarge,
    )
    .await;

    let clear = ControlAction::TerminalBindingClear {
        id,
        expected_version: version,
        expected_target_key: listed.target.target_key().unwrap(),
        project: project.id,
        expected_project_version: project.version,
        goal: None,
    };
    let mut frame: Vec<u8> = Vec::new();
    transport::send(&mut frame, &f.request(clear.clone()), REQUEST_BYTES)
        .await
        .expect("a Clear naming an at-bound key fits the request limit");
    assert_eq!(
        changed(&f, clear, TerminalBindingState::Cleared).await,
        (id, version + 1)
    );
    let ControlResponse::TerminalBindingPage { rows, .. } = call(&f, list()).await else {
        panic!("expected a binding page");
    };
    let [row] = rows.as_slice() else {
        panic!("one binding listed");
    };
    let Shown::Value { value: cleared } = &row.body else {
        panic!(
            "a cleared at-bound binding is listed as a value: {:?}",
            row.body
        );
    };
    assert_eq!(cleared.state, TerminalBindingState::Cleared);
    assert!(serde_json::to_string(cleared).unwrap().len() > BOUND);
}

// T-BIND-CAS mutation: route either write around HumanIngress::check.
#[tokio::test]
async fn t_bind_cas_writes_require_current_human_ingress() {
    let f = fixture();
    let (project, worktree) = binding_project(&f, "binding-project");
    let target = target("%3");
    let expected_target_key = target.target_key().unwrap();
    let set = ControlAction::TerminalBindingSet {
        project: project.id,
        expected_project_version: project.version,
        goal: None,
        issue: None,
        target,
        worktree,
        expected: TerminalBindingExpected::Absent {},
    };
    let invalid = |action: ControlAction| {
        let request = f.request(action);
        [
            ControlRequest {
                request_id: Uuid::nil(),
                ..request.clone()
            },
            ControlRequest {
                instance: Uuid::new_v4().to_string(),
                ..request.clone()
            },
            ControlRequest {
                epoch: request.epoch + 1,
                ..request
            },
        ]
    };
    let before = f.store().lock().unwrap().cockpit_test_fingerprint();
    for request in invalid(set.clone()) {
        assert!(f.runtime.handle_control(&f.socket, request).await.is_err());
    }
    assert_eq!(f.store().lock().unwrap().cockpit_test_fingerprint(), before);
    let (id, version) = changed(&f, set, TerminalBindingState::Live).await;
    let before = f.store().lock().unwrap().cockpit_test_fingerprint();
    let clear = ControlAction::TerminalBindingClear {
        id,
        expected_version: version,
        expected_target_key,
        project: project.id,
        expected_project_version: project.version,
        goal: None,
    };
    for request in invalid(clear.clone()) {
        assert!(f.runtime.handle_control(&f.socket, request).await.is_err());
    }
    assert_eq!(f.store().lock().unwrap().cockpit_test_fingerprint(), before);
    assert_eq!(
        changed(&f, clear, TerminalBindingState::Cleared).await,
        (id, version + 1)
    );
}
