use super::*;
use crate::execution::pipeline::{CliQualifier, LaunchResult};
use crate::runtime::control::PipelineServiceState;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Dispatch is observed from the live daemon and completion from the scoped journal.
#[tokio::test]
async fn b9_status_reports_dispatch_and_completion() {
    use crate::runtime::control::{EventKindView, GoalReadView, UnavailableReason};

    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let runtime = Arc::new(Runtime::new(f.owner.clone(), f.config.clone()).unwrap());
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    let request = ControlRequest {
        request_id: Uuid::new_v4(),
        action: ControlAction::GoalStatus {
            project: f.project,
            goal: f.goal,
            view: Some(GoalReadView::RecordedV1),
        },
        ..f.accepted.clone()
    };
    let status = runtime
        .handle_control(&stream, request.clone())
        .await
        .unwrap();
    assert!(matches!(
        status,
        ControlResponse::GoalFacts {
            attention: UnavailableReason::PipelineContinuationUnavailable,
            dispatch_available: false,
            ..
        }
    ));
    runtime.start_qualified_service().await.unwrap();
    let lock = runtime.hold_pipeline_test_boundary().await;
    let status = runtime
        .handle_control(&stream, request.clone())
        .await
        .unwrap();
    assert!(matches!(
        status,
        ControlResponse::GoalFacts {
            attention: UnavailableReason::PipelineActive,
            dispatch_available: true,
            ..
        }
    ));
    complete_goal(&f);
    let status = runtime.handle_control(&stream, request).await.unwrap();
    let ControlResponse::GoalFacts {
        state: GoalState::Completed,
        dispatch_available: false,
        pipeline: Some(ref pipeline),
        ..
    } = status
    else {
        panic!("expected completed Goal status")
    };
    let receipt = pipeline.completion.as_ref().unwrap();
    assert_eq!(pipeline.goal_ref, format!("refs/heads/rrx/goal/{}", f.goal));
    assert_eq!(
        pipeline.journal_head.as_deref(),
        Some(receipt.head.as_str())
    );
    assert_eq!(receipt.epoch, f.owner.epoch());
    let rendered = crate::cli::goal_facts::render(&status, false).unwrap();
    assert!(rendered.contains("Pipeline completion"));

    let events = ControlRequest {
        request_id: Uuid::new_v4(),
        action: ControlAction::Events {
            scope: Scope {
                project_id: f.project,
                goal_id: Some(f.goal),
                task_id: None,
            },
            after: None,
            maximum: 16,
        },
        ..f.accepted.clone()
    };
    let ControlResponse::EventPage { events, .. } =
        runtime.handle_control(&stream, events).await.unwrap()
    else {
        panic!("expected scoped pipeline events")
    };
    assert!(
        events
            .iter()
            .any(|event| event.kind == EventKindView::PipelineGoalCompleted)
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains(&receipt.runs_sha256)
    );
    drop(lock);
    runtime.shutdown().await.unwrap();
}

/// Authenticated Goal status exposes held pipeline work without changing its cursor or granting dispatch.
#[tokio::test]
async fn b9_goal_status_reports_pipeline_hold() {
    use crate::runtime::control::{
        AttentionFact, AttentionLane, AttentionOperationKind, GoalControl, GoalReadView,
        OperationAvailability, UnavailableReason,
    };
    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let stored_task = f.store().task(f.task).unwrap().unwrap();
    let ControlResponse::GoalTaskPage { ref tasks, .. } = f
        .store()
        .runtime_goal_task_page(&f.ingress, f.project, f.goal, None, 1, None)
        .unwrap()
    else {
        panic!("expected Task page before pipeline claim");
    };
    assert_eq!(tasks[0].state, stored_task.state);
    let id = f.claim();
    f.unknown(&id);
    {
        let mut store = f.store();
        let tx = store.connection.transaction().unwrap();
        write_wait(&tx, &f.owner, &initial_wait(&f.owner)).unwrap();
        tx.commit().unwrap();
    }
    let before = f.store().pipeline_goal_view(f.goal).unwrap();
    let status = f
        .store()
        .runtime_goal_facts(
            &f.ingress,
            f.project,
            f.goal,
            Some(GoalReadView::RecordedV1),
            PipelineServiceState::Inactive,
        )
        .unwrap();
    let ControlResponse::GoalFacts {
        ref pipeline,
        attention,
        dispatch_available,
        version,
        ref states,
        ..
    } = status
    else {
        panic!("expected accepted Goal facts");
    };
    assert_eq!(attention, UnavailableReason::PipelineHeld);
    assert!(!dispatch_available);
    let pipeline = pipeline.as_ref().unwrap();
    assert_eq!(pipeline.runs.get("held"), Some(&1));
    assert_eq!(states, &BTreeMap::from([("WAITING_HUMAN".into(), 1)]));
    let rendered = crate::cli::goal_facts::render(&status, false).unwrap();
    assert!(rendered.contains("Pipeline attention: \"pipeline_held\""));
    assert!(rendered.contains("Pipeline Tasks \"WAITING_HUMAN\": 1"));
    let page = f
        .store()
        .runtime_goal_task_page(
            &f.ingress,
            f.project,
            f.goal,
            None,
            1,
            Some(GoalReadView::RecordedV1),
        )
        .unwrap();
    let ControlResponse::GoalTaskPage {
        tasks, recorded, ..
    } = &page
    else {
        panic!("expected Task page with pipeline hold");
    };
    assert_eq!(tasks[0].state, TaskState::WaitingHuman);
    assert_eq!(tasks[0].scope, stored_task.scope());
    assert_eq!(tasks[0].version, stored_task.version);
    assert_eq!(
        recorded.as_ref().unwrap().nodes[0].stored_state,
        stored_task.state
    );
    let run = tasks[0].pipeline.as_ref().unwrap();
    assert!(run.recovery_target);
    assert_eq!(run.cursor, f.cursor(&id));
    assert_eq!(run.cursor.wait_version, Some(1));
    let rendered = crate::cli::goal_facts::render(&page, false).unwrap();
    assert!(rendered.contains(&format!("Recovery cursor: \"{id}\"")));
    assert!(rendered.contains("--expected-wait-version 1"));
    assert_eq!(
        f.store().task(f.task).unwrap().unwrap().state,
        stored_task.state
    );
    assert_eq!(f.store().pipeline_goal_view(f.goal).unwrap(), before);
    let other_root = f._dir.path().join("other-project");
    std::fs::create_dir(&other_root).unwrap();
    let mut other = Project::new(
        "other".into(),
        other_root,
        "local-other".into(),
        "main".into(),
    );
    f.store().put_project(&mut other).unwrap();
    assert!(
        f.store()
            .runtime_goal_facts(
                &f.ingress,
                other.id,
                f.goal,
                None,
                PipelineServiceState::Inactive
            )
            .is_err()
    );
    assert!(
        f.store()
            .runtime_goal_task_page(&f.ingress, other.id, f.goal, None, 1, None)
            .is_err()
    );
    let pause = ControlRequest {
        request_id: Uuid::new_v4(),
        action: ControlAction::SetGoalLifecycle {
            project: f.project,
            goal: f.goal,
            expected_goal: version,
            target: GoalControl::Pause,
            reason: "read pipeline attention while paused".into(),
        },
        ..f.accepted.clone()
    };
    let runtime_policy =
        crate::execution::verification::hash(&serde_json::to_vec(&f.config).unwrap());
    let resume = crate::state::ResumeInputs {
        policy_sha256: &runtime_policy,
        stopping: false,
        mode: f.config.execution.mode,
        pipeline_clis_sha256: None,
    };
    f.store()
        .set_runtime_goal_lifecycle(&f.ingress, &pause, &resume)
        .unwrap();
    let ControlResponse::AttentionPage { items, .. } = f
        .store()
        .runtime_attention_queue(
            &f.ingress,
            Some(f.project),
            None,
            8,
            &resume,
            PipelineServiceState::Inactive,
        )
        .unwrap()
        .unwrap()
    else {
        panic!("expected attention page")
    };
    let item = items
        .iter()
        .find(|item| item.goal == f.goal && item.lane == AttentionLane::Goal)
        .unwrap();
    assert!(item.facts.contains(&AttentionFact::Unavailable {
        reason: UnavailableReason::PipelineHeld
    }));
    let resume = item
        .operations
        .iter()
        .find(|operation| operation.kind == AttentionOperationKind::GoalResume)
        .unwrap();
    assert_eq!(
        resume.availability,
        OperationAvailability::Unavailable {
            reason: UnavailableReason::GoalResumeHeld
        }
    );
    let resume = ControlRequest {
        request_id: Uuid::new_v4(),
        action: ControlAction::SetGoalLifecycle {
            project: f.project,
            goal: f.goal,
            expected_goal: resume.expected_version,
            target: GoalControl::Resume,
            reason: "check advertised resume refusal".into(),
        },
        ..f.accepted.clone()
    };
    let runtime = Runtime::new(f.owner.clone(), f.config.clone()).unwrap();
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    let request_id = resume.request_id;
    let paused = f.store().goal(f.goal).unwrap().unwrap();
    assert_eq!(paused.state, GoalState::Paused);
    let before_resume = counts(&f);
    assert!(matches!(
        runtime.handle_control(&stream, resume).await.unwrap(),
        ControlResponse::Unavailable {
            request_id: actual,
            reason: UnavailableReason::GoalResumeHeld,
        } if actual == request_id
    ));
    let after = f.store().goal(f.goal).unwrap().unwrap();
    assert_eq!((after.state, after.version), (paused.state, paused.version));
    assert_eq!(counts(&f), before_resume);
    runtime.shutdown().await.unwrap();

    let mut store = f.store();
    let mut project = store.project(f.project).unwrap().unwrap();
    project.max_tasks = crate::config::MVP_PROJECT_TASKS + 1;
    store.put_project(&mut project).unwrap();
    assert!(matches!(
        store
            .runtime_goal_facts(
                &f.ingress,
                f.project,
                f.goal,
                None,
                PipelineServiceState::Inactive
            )
            .unwrap(),
        ControlResponse::GoalFacts {
            attention: UnavailableReason::ProjectLimitUnsupported,
            ..
        }
    ));
}

pub(super) struct ScopeFailure;
impl ScopeFailure {
    pub(super) fn after(reads: usize) -> Self {
        super::super::bindings::SCOPE_FAIL_AFTER.with(|v| v.set(Some(reads)));
        Self
    }
    pub(super) fn new() -> Self {
        Self::after(0)
    }
}
impl Drop for ScopeFailure {
    fn drop(&mut self) {
        super::super::bindings::SCOPE_FAIL_AFTER.with(|v| v.set(None));
    }
}

fn counts(f: &Fixture) -> Vec<u64> {
    let store = f.store();
    [
        "goals",
        "tasks",
        "goal_execution_profiles",
        "pipeline_task_bindings",
        "runtime_control_acks",
        "pipeline_recoveries",
    ]
    .iter()
    .map(|table| {
        store
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    })
    .collect()
}
fn assert_hold(f: &Fixture, id: &str, reason: &str) -> PipelineStep {
    let view = f.store().pipeline_goal_view(f.goal).unwrap();
    let run = view.runs.iter().find(|r| r.id == id).unwrap();
    let step = view.steps.last().unwrap();
    assert_eq!(run.state, "held");
    assert_eq!(step.state, "held");
    assert_eq!(run.body["held"]["reason"], reason);
    assert_eq!(step.body["reason"], reason);
    step.clone()
}
fn plan(f: &Fixture) -> GoalPlan {
    f.validated.plan().clone()
}
fn request(f: &Fixture, plan: GoalPlan) -> ControlRequest {
    ControlRequest {
        request_id: Uuid::new_v4(),
        instance: f.owner.instance.clone(),
        epoch: f.owner.epoch,
        action: ControlAction::CreateGoal {
            project: f.project,
            expected_project: 1,
            plan,
        },
    }
}
fn profile(f: &Fixture, plan: &GoalPlan) -> PipelineProfile {
    let mut profile = f.profile.clone();
    if let Some(body) = &plan.execution {
        profile.body = body.clone();
    }
    profile.policy_sha256 = profile.policy_digest().unwrap_or_else(|_| "0".repeat(64));
    profile
}

/// Real database fetching preserves exact special keys and isolates Tasks, Goals and Projects.
#[tokio::test]
async fn f_k1_f_k2_real_db_fetch() {
    let f = fixture().await;
    let other = fixture_with_owner(true, Some(f.owner.clone())).await;
    let runtime = Runtime::new(f.owner.clone(), f.config.clone()).unwrap();
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    for keys in [["z", "a"], ["quote\"\\é\n", " spaced "]] {
        let mut plan = plan(&f);
        let mut second = plan.tasks[0].clone();
        plan.tasks[0].key = keys[0].into();
        plan.tasks[0].title = "first".into();
        second.key = keys[1].into();
        second.title = "second".into();
        second.acceptance_criteria = vec!["different result".into()];
        second.risk = RiskClass::R3;
        plan.tasks.push(second);
        plan.dependencies = vec![PlanDependency {
            prerequisite: keys[0].into(),
            dependent: keys[1].into(),
            hard: true,
        }];
        plan.execution.as_mut().unwrap()["task_scopes"] =
            json!({keys[0]:["src/first/**"],keys[1]:["src/second/**"]});
        let req = request(&f, plan);
        let first = runtime.handle_control(&stream, req.clone()).await.unwrap();
        let replay = runtime.handle_control(&stream, req).await.unwrap();
        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            serde_json::to_value(replay).unwrap()
        );
        let ControlResponse::GoalAccepted { goal, .. } = first else {
            panic!("not accepted")
        };
        let mut store = f.store();
        let tasks = store.tasks(f.project, Some(goal)).unwrap();
        for task in tasks.iter().rev() {
            let mut run = read_run_fixture(&f);
            run.goal_id = goal;
            run.task_id = Some(task.id);
            let tx = store.connection.transaction().unwrap();
            let scopes = executor_scopes(&tx, &run).unwrap();
            assert_eq!(
                scopes,
                vec![if task.title == "first" {
                    "src/first/**"
                } else {
                    "src/second/**"
                }]
            );
        }
        let mut run = read_run_fixture(&other);
        let tx = store.connection.transaction().unwrap();
        assert_eq!(executor_scopes(&tx, &run).unwrap(), vec!["src/**"]);
        run.task_id = Some(tasks[0].id);
        assert_eq!(
            executor_scopes(&tx, &run).unwrap_err().to_string(),
            "task_scope_unresolved"
        );
    }
    runtime.shutdown().await.unwrap();
}

fn read_run_fixture(f: &Fixture) -> PipelineRun {
    PipelineRun {
        id: Uuid::new_v4().to_string(),
        kind: "task".into(),
        task_id: Some(f.task),
        goal_id: f.goal,
        project_id: f.project,
        owner_epoch: f.owner.epoch,
        version: 1,
        state: "running".into(),
        round: 0,
        base_commit: "a".repeat(40),
        head_commit: "a".repeat(40),
        worktree: Some("/pipeline/fixture".into()),
        branch: Some("rrx/fixture".into()),
        body: json!({}),
    }
}

/// Claim selection reserves a Project through release and then schedules its Goal check.
#[tokio::test]
async fn b9_claim_selects_goal_check_after_release() {
    use schedule::PipelineClaimTarget;

    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let first = f.store().pipeline_next_claim(&f.owner, None).unwrap();
    assert_eq!(first.next_after, Some(f.goal));
    assert_eq!(
        first.candidate.unwrap().target,
        PipelineClaimTarget::Task {
            task: f.task,
            goal_head: None
        }
    );
    let tail = f
        .store()
        .pipeline_next_claim(&f.owner, first.next_after)
        .unwrap();
    assert!(tail.candidate.is_none() && tail.next_after.is_none());

    let id = f.claim();
    assert!(
        f.store()
            .pipeline_next_claim(&f.owner, None)
            .unwrap()
            .candidate
            .is_none()
    );
    f.advance_prepare(&id);
    f.seed_next(&id, &planned(&id, 2, 1, "release"));
    let journal = release_journal(&f, &id);
    f.seed_release_begin(&f.cursor(&id), &journal).unwrap();
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_release_settle(&f.owner, &cursor, &journal.id, 1, &journal.new_commit)
        .unwrap();

    let next = f
        .store()
        .pipeline_next_claim(&f.owner, None)
        .unwrap()
        .candidate
        .unwrap();
    assert_eq!((next.goal, next.project), (f.goal, f.project));
    assert_eq!(
        next.target,
        PipelineClaimTarget::GoalCheck {
            goal_head: journal.new_commit,
            first_command: "test".into(),
        }
    );
}

/// A claimed Task uses the same creation base the prepare journal will authorize.
#[tokio::test]
async fn b9_claim_rejects_unbound_task_base() {
    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let mut run = read_run_fixture(&f);
    run.version = 0;
    run.base_commit = "b".repeat(40);
    run.head_commit.clone_from(&run.base_commit);
    let first = planned(&run.id, 1, 1, "prepare");
    let error = f
        .store()
        .pipeline_claim_run(&f.owner, &run, 1, &first, Some(&create_journal(&f)))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "pipeline Task base differs from Goal head"
    );
    let view = f.store().pipeline_goal_view(f.goal).unwrap();
    assert!(view.runs.is_empty() && view.steps.is_empty() && view.journals.is_empty());
}

/// Claimed or incomplete prerequisites cannot authorize a dependent Task.
#[tokio::test]
async fn b9_claim_advances_hard_dependencies() {
    use schedule::PipelineClaimTarget;

    let (_owner_dir, mut f) = fixture_with_modeled_qualification(None).await;
    super::fix1::cancel(&f);
    let mut plan = plan(&f);
    let mut first = plan.tasks[0].clone();
    first.key = "first".into();
    first.title = "Prerequisite".into();
    let dependent_key = plan.tasks[0].key.clone();
    plan.tasks.push(first);
    plan.dependencies = vec![PlanDependency {
        prerequisite: "first".into(),
        dependent: dependent_key.clone(),
        hard: true,
    }];
    plan.execution.as_mut().unwrap()["task_scopes"] =
        json!({"first":["src/first/**"],(dependent_key):["src/second/**"]});
    let validated = plan.clone().validate(&f.config).unwrap();
    let profile = profile(&f, &plan);
    let request = request(&f, plan);
    let ControlResponse::GoalAccepted { goal, .. } = f
        .store()
        .pipeline_accept_goal(&f.ingress, &request, &validated, &profile)
        .unwrap()
    else {
        panic!("expected accepted Goal");
    };
    let tasks = f.store().tasks(f.project, Some(goal)).unwrap();
    let prerequisite = tasks
        .iter()
        .find(|task| task.title == "Prerequisite")
        .unwrap()
        .id;
    let dependent = tasks
        .iter()
        .find(|task| task.id != prerequisite)
        .unwrap()
        .id;
    f.goal = goal;
    f.task = prerequisite;

    let first = f
        .store()
        .pipeline_next_claim(&f.owner, None)
        .unwrap()
        .candidate
        .unwrap();
    assert_eq!(
        first.target,
        PipelineClaimTarget::Task {
            task: prerequisite,
            goal_head: None
        }
    );
    let mut run = read_run_fixture(&f);
    run.version = 0;
    run.task_id = Some(dependent);
    let step = planned(&run.id, 1, 1, "prepare");
    let error = f
        .store()
        .pipeline_claim_run(
            &f.owner,
            &run,
            first.goal_version,
            &step,
            Some(&create_journal(&f)),
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "pipeline hard prerequisite incomplete");

    complete_task(&f);
    let second = f
        .store()
        .pipeline_next_claim(&f.owner, None)
        .unwrap()
        .candidate
        .unwrap();
    assert_eq!(
        second.target,
        PipelineClaimTarget::Task {
            task: dependent,
            goal_head: Some("a".repeat(40))
        }
    );
}

/// Executor preflight holds unresolved scope before creating an attempt or spawning a CLI.
#[tokio::test]
async fn f_k2a_preflight() {
    let (f, runtime, id) = super::b5::prepare_fixture().await;
    assert!(runtime.prepare_pipeline_task(f.cursor(&id)).await.unwrap());
    let view = f.store().pipeline_goal_view(f.goal).unwrap();
    let mut step = planned(&id, 2, 1, "implement");
    step.step_base = view.runs[0].head_commit.clone();
    step.input_sha256 = crate::execution::verification::hash(b"implement\n");
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_plan_next(&f.owner, &cursor, &step, true)
        .unwrap();
    let failure = ScopeFailure::new();
    assert!(matches!(
        runtime
            .launch_pipeline_executor(f.cursor(&id), b"implement\n".to_vec())
            .await
            .unwrap(),
        LaunchResult::Held
    ));
    assert_eq!(
        assert_hold(&f, &id, "task_scope_unresolved").body["death_confirmed"],
        true
    );
    assert!(
        !f.config
            .pipeline
            .as_ref()
            .unwrap()
            .work_root
            .join("runs")
            .join(&id)
            .join("2-1")
            .exists()
    );
    drop(failure);
    runtime.shutdown().await.unwrap();
}

/// The generic launcher holds an unsafe workspace, scope or prompt before intent.
#[tokio::test]
async fn f_k2a_generic_launch_refuses_unresolved_scope() {
    const CANARY: &str = "EXAMPLE_TOKEN=fixture-secret-canary\n";
    for reason in ["task_scope_unresolved", "worktree_drift", "secret_detected"] {
        let (f, runtime, id) = super::b5::prepare_fixture().await;
        runtime.wait_pipeline_test_boundary().await;
        assert!(runtime.prepare_pipeline_task(f.cursor(&id)).await.unwrap());
        let view = f.store().pipeline_goal_view(f.goal).unwrap();
        let mut step = planned(&id, 2, 1, "implement");
        step.step_base = view.runs[0].head_commit.clone();
        let prompt = if reason == "secret_detected" {
            CANARY.as_bytes()
        } else {
            b"implement\n"
        };
        step.input_sha256 = crate::execution::verification::hash(prompt);
        let cursor = f.cursor(&id);
        f.store()
            .pipeline_plan_next(&f.owner, &cursor, &step, true)
            .unwrap();
        let input = crate::execution::pipeline::StepInput {
            work: view.runs[0].worktree.as_ref().unwrap().into(),
            prompt: prompt.to_vec(),
            schema: String::new(),
        };
        if reason == "worktree_drift" {
            std::fs::write(input.work.join("untracked.txt"), "fixture\n").unwrap();
        }
        runtime.wait_pipeline_test_boundary().await;
        let failure = (reason == "task_scope_unresolved").then(|| ScopeFailure::after(1));
        assert!(matches!(
            runtime
                .launch_pipeline_step(f.cursor(&id), input)
                .await
                .unwrap(),
            LaunchResult::Held
        ));
        let held = assert_hold(&f, &id, reason);
        assert!(held.cookie.is_none() && held.body.get("intent").is_none());
        assert_eq!(held.body["death_confirmed"], true);
        if reason == "secret_detected" {
            assert_eq!(held.body["secret"]["pattern"], "secret_assignment");
            assert_eq!(held.body["secret"]["file"], "prompt.md");
            assert!(!held.body.to_string().contains("fixture-secret-canary"));
        }
        assert!(
            !f.config
                .pipeline
                .as_ref()
                .unwrap()
                .clis
                .codex
                .executable
                .parent()
                .unwrap()
                .join("exec-entered")
                .exists()
        );
        drop(failure);
        runtime.shutdown().await.unwrap();
    }
}

/// Exited and committed Executor adoption retain death evidence and refuse scope resolution failures.
#[tokio::test]
async fn f_k2b_adoption() {
    for committed in [false, true] {
        let (f, runtime, id) = super::b5::executor_exited_fixture().await;
        let before = f.store().pipeline_goal_view(f.goal).unwrap();
        if committed {
            let step = before.steps.last().unwrap();
            let cursor = f.cursor(&id);
            f.store()
                .pipeline_record_commit(
                    &f.owner,
                    &cursor,
                    &"b".repeat(40),
                    &"c".repeat(40),
                    &json!({}),
                )
                .unwrap();
            assert_eq!(step.state, "exited");
        }
        let failure = ScopeFailure::new();
        assert!(
            !runtime
                .adopt_pipeline_executor(f.cursor(&id))
                .await
                .unwrap()
        );
        let step = assert_hold(&f, &id, "task_scope_unresolved");
        assert_eq!(
            step.body["death_evidence"],
            before.steps.last().unwrap().body["death_evidence"]
        );
        assert_eq!(
            f.store().pipeline_goal_view(f.goal).unwrap().runs[0].head_commit,
            before.runs[0].head_commit
        );
        drop(failure);
        runtime.shutdown().await.unwrap();
    }
}

async fn terminal() -> (Fixture, Arc<Runtime>, String) {
    let (f, runtime, id) = super::b5::executor_exited_fixture().await;
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_record_interrupted(&f.owner, &cursor, &death())
        .unwrap();
    (f, runtime, id)
}

/// Initialisation holds the latest attempt before workspace I/O and recovery can initialise from prepare controls.
#[tokio::test]
async fn f_k2c_initialisation() {
    for already_planned in [false, true] {
        for action in ["retry", "abandon_run"] {
            let (f, runtime, id) = terminal().await;
            let original = f
                .store()
                .pipeline_goal_view(f.goal)
                .unwrap()
                .steps
                .last()
                .unwrap()
                .clone();
            let source_cursor = f.cursor(&id);
            if already_planned {
                let mut next = planned(&id, original.seq, original.attempt + 1, "implement");
                next.step_base = original.step_base.clone();
                next.input_sha256 = original.input_sha256.clone();
                let cursor = f.cursor(&id);
                f.store()
                    .pipeline_plan_next(&f.owner, &cursor, &next, true)
                    .unwrap();
            }
            let failure = ScopeFailure::new();
            assert!(
                !runtime
                    .initialize_pipeline_executor(&source_cursor)
                    .await
                    .unwrap()
            );
            let held = assert_hold(&f, &id, "task_scope_unresolved");
            assert_eq!(held.attempt, original.attempt + 1);
            assert_eq!(held.body["death_confirmed"], true);
            let view = f.store().pipeline_goal_view(f.goal).unwrap();
            assert_eq!(
                view.steps
                    .iter()
                    .find(|s| s.seq == original.seq && s.attempt == original.attempt)
                    .unwrap(),
                &original
            );
            drop(failure);
            let request = recovery(&f, &id, action);
            let response = f
                .store()
                .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
                .unwrap();
            if action == "retry" {
                let mut abandoned_cursor = request.cursor.clone();
                abandoned_cursor.run_version = response.run_version;
                abandoned_cursor.step_version = response.step_version;
                assert!(
                    runtime
                        .initialize_pipeline_executor(&abandoned_cursor)
                        .await
                        .unwrap()
                );
                let cursor = f.cursor(&id);
                let (_, _, controls) = f
                    .store()
                    .pipeline_executor_context(&f.owner, &cursor)
                    .unwrap();
                let controls = controls.unwrap();
                let view = f.store().pipeline_goal_view(f.goal).unwrap();
                let run = &view.runs[0];
                let config = f.config.pipeline.as_ref().unwrap();
                let fake = crate::execution::pipeline::test_support::FakeCli {
                    directory: config.clis.codex.executable.parent().unwrap().into(),
                    cli: config.clis.codex.clone(),
                };
                let work = Path::new(run.worktree.as_ref().unwrap());
                let attempt = config
                    .work_root
                    .join("runs")
                    .join(&id)
                    .join(format!("{}-{}", cursor.seq, cursor.attempt));
                let args = crate::execution::pipeline::step_arguments(
                    crate::execution::pipeline::PipelineRole::Implement,
                    &fake.cli,
                    work,
                    &attempt,
                    "",
                )
                .unwrap();
                fake.expect_arguments(&args.iter().map(String::as_str).collect::<Vec<_>>());
                runtime.wait_pipeline_test_boundary().await;
                let LaunchResult::Started(custody) = runtime
                    .launch_pipeline_executor(cursor, b"Implement the accepted Task.\n".to_vec())
                    .await
                    .unwrap()
                else {
                    panic!("retry preflight did not launch")
                };
                custody.wait().await.unwrap();
                let step = f
                    .store()
                    .pipeline_goal_view(f.goal)
                    .unwrap()
                    .steps
                    .last()
                    .unwrap()
                    .clone();
                assert_eq!(step.body["executor_controls"], controls);
            }
            runtime.shutdown().await.unwrap();
        }
    }
}

/// Store retry rejects unresolved bindings before ack, recovery history or attempt writes.
#[tokio::test]
async fn f_k2d_store_retry() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let request = recovery(&f, &id, "retry");
    let before = f.store().pipeline_goal_view(f.goal).unwrap();
    let before_counts = counts(&f);
    let failure = ScopeFailure::new();
    assert_eq!(
        f.store()
            .pipeline_recovery_preflight(&f.owner, &f.ingress, &request)
            .unwrap_err()
            .to_string(),
        "task_scope_unresolved"
    );
    let error = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
        .unwrap_err();
    assert_eq!(error.to_string(), "task_scope_unresolved");
    assert_eq!(counts(&f), before_counts);
    assert_eq!(f.store().pipeline_goal_view(f.goal).unwrap(), before);
    drop(failure);
    let response = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
        .unwrap();
    let failure = ScopeFailure::new();
    assert_eq!(
        f.store()
            .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
            .unwrap(),
        response
    );
    drop(failure);
}

/// The control endpoint refuses unresolved scopes before filesystem work and replays a committed response.
#[tokio::test]
async fn b10_recovery_control_scope_and_replay() {
    use crate::runtime::control::{PipelineRecoveryAction, PipelineRecoveryRefusal};
    use std::time::Duration;

    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.process_step(&id, "implement");
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_hold(&f.owner, &cursor, "workspace stopped", None)
        .unwrap();
    let runtime = Arc::new(Runtime::new(f.owner.clone(), f.config.clone()).unwrap());
    runtime.start_pipeline_fixture().await.unwrap();
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    let request = |cursor, then| ControlRequest {
        request_id: Uuid::new_v4(),
        action: ControlAction::PipelineRecover {
            cursor,
            then,
            reason: "recover fixture".into(),
        },
        ..f.accepted.clone()
    };
    let baseline = f.store().pipeline_goal_view(f.goal).unwrap();
    let initial_counts = counts(&f);
    let mut stale = f.cursor(&id);
    stale.wait_version = Some(1);
    let refused = runtime
        .handle_control(&stream, request(stale, PipelineRecoveryAction::Retry))
        .await
        .unwrap();
    assert!(matches!(
        refused,
        ControlResponse::PipelineRecoveryRefused {
            reason: PipelineRecoveryRefusal::SnapshotChanged,
            ..
        }
    ));

    let failure = ScopeFailure::new();
    let refused = runtime
        .handle_control(
            &stream,
            request(f.cursor(&id), PipelineRecoveryAction::Retry),
        )
        .await
        .unwrap();
    assert!(matches!(
        refused,
        ControlResponse::PipelineRecoveryRefused {
            reason: PipelineRecoveryRefusal::TaskScopeUnresolved,
            ..
        }
    ));
    assert_eq!(f.store().pipeline_goal_view(f.goal).unwrap(), baseline);
    assert_eq!(counts(&f), initial_counts);
    drop(failure);

    let abandon = request(f.cursor(&id), PipelineRecoveryAction::AbandonRun);
    let ControlResponse::PipelineRecovered { receipt } = runtime
        .handle_control(&stream, abandon.clone())
        .await
        .unwrap()
    else {
        panic!("unlaunched process can be abandoned")
    };
    assert_eq!(receipt.state, "abandoned");
    assert_eq!(receipt.request_id, abandon.request_id);
    let committed = counts(&f);
    let lock = runtime.hold_pipeline_test_boundary().await;
    let replay = tokio::time::timeout(
        Duration::from_secs(1),
        runtime.handle_control(&stream, abandon),
    )
    .await
    .expect("committed replay must bypass admission")
    .unwrap();
    assert!(
        matches!(replay, ControlResponse::PipelineRecovered { receipt: replay } if replay == receipt)
    );
    assert_eq!(counts(&f), committed);
    drop(lock);
    runtime.shutdown().await.unwrap();
}

/// A held prepare retries from a verified absent workspace and retains the original journal.
#[tokio::test]
async fn b10_recovery_control_retries_prepare() {
    use crate::runtime::control::PipelineRecoveryAction;

    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let (f, runtime, id) = super::b5::prepare_fixture_from(f, false).await;
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_hold(&f.owner, &cursor, "prepare interrupted", None)
        .unwrap();
    let before = f.store().pipeline_goal_view(f.goal).unwrap();
    let request = ControlRequest {
        request_id: Uuid::new_v4(),
        action: ControlAction::PipelineRecover {
            cursor: f.cursor(&id),
            then: PipelineRecoveryAction::Retry,
            reason: "resume materialization".into(),
        },
        ..f.accepted.clone()
    };
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    let response = runtime.handle_control(&stream, request).await.unwrap();
    let ControlResponse::PipelineRecovered { receipt } = response else {
        panic!("expected recovered prepare, got {response:?}")
    };
    assert_eq!(receipt.next_attempt, Some(2));
    let recovered = f.store().pipeline_goal_view(f.goal).unwrap();
    assert_eq!(recovered.journals, before.journals);
    assert_eq!(recovered.steps[0].state, "abandoned");
    assert_eq!(recovered.steps[1].state, "planned");
    assert!(runtime.prepare_pipeline_task(f.cursor(&id)).await.unwrap());
    runtime.shutdown().await.unwrap();
}

/// Goal status provides the Goal check cursor without requiring a Task ID.
#[tokio::test]
async fn b10_recovery_cursor_identifies_goal_check() {
    use crate::runtime::control::GoalReadView;
    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let cursor = claim_goal_check(&f, goal_check_run(&f));
    f.store()
        .pipeline_hold(&f.owner, &cursor, "test checkout stopped", None)
        .unwrap();
    let status = f
        .store()
        .runtime_goal_facts(
            &f.ingress,
            f.project,
            f.goal,
            Some(GoalReadView::RecordedV1),
            PipelineServiceState::Inactive,
        )
        .unwrap();
    let ControlResponse::GoalFacts {
        pipeline: Some(ref pipeline),
        ..
    } = status
    else {
        panic!("expected Goal check status")
    };
    let run = pipeline.goal_check.as_ref().unwrap();
    assert_eq!(run.kind, "goal");
    assert_eq!(run.cursor.run_id, cursor.run_id);
    assert_eq!(run.cursor.run_version, cursor.run_version + 1);
    assert_eq!(run.cursor.step_version, cursor.step_version + 1);
    assert!(run.recovery_target);
    assert!(
        crate::cli::goal_facts::render(&status, false)
            .unwrap()
            .contains(&format!("Recovery cursor: \"{}\"", cursor.run_id))
    );
}

/// Reviewer preparation, launch and adoption hold unresolved scopes without changing verdict stage.
#[tokio::test]
async fn f_k2f_reviewer() {
    let output = r#"{"type":"result","subtype":"success","is_error":false,"modelUsage":{"PINNED_MODEL":{}},"structured_output":{"schema":"rrx.review.v1","verdict":"approve","summary":"safe","findings":[]}}"#;
    for entry in ["prepare", "launch", "adopt"] {
        let h = super::b7::ReviewFixture::new(output).await;
        if entry == "adopt" {
            h.exited().await;
        }
        let before = h.f.store().pipeline_goal_view(h.f.goal).unwrap();
        h.runtime.wait_pipeline_test_boundary().await;
        let failure = ScopeFailure::new();
        match entry {
            "prepare" => assert!(
                h.runtime
                    .prepare_pipeline_review(h.f.cursor(&h.id))
                    .await
                    .unwrap()
                    .is_none()
            ),
            "launch" => assert!(matches!(
                h.runtime
                    .launch_pipeline_review(h.f.cursor(&h.id))
                    .await
                    .unwrap(),
                LaunchResult::Held
            )),
            _ => assert!(
                !h.runtime
                    .adopt_pipeline_round_review(h.f.cursor(&h.id))
                    .await
                    .unwrap()
            ),
        }
        let held = assert_hold(&h.f, &h.id, "task_scope_unresolved");
        assert_eq!(held.body["round_result_validated"], Value::Null);
        if entry == "adopt" {
            assert_eq!(
                held.body["death_evidence"],
                before.steps.last().unwrap().body["death_evidence"]
            );
        } else {
            assert_eq!(held.body["death_confirmed"], true);
            assert!(!h.attempt.exists());
        }
        drop(failure);
        h.close().await;
    }
}

/// Fix preflight can only hold a step after it acquires lifecycle admission.
#[tokio::test]
async fn b9_fix_preflight_waits_for_admission() {
    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.advance_prepare(&id);
    let mut fix = planned(&id, 2, 1, "fix");
    fix.round = 1;
    f.seed_next(&id, &fix);
    let runtime = Arc::new(Runtime::new(f.owner.clone(), f.config.clone()).unwrap());
    runtime.start_pipeline_fixture().await.unwrap();

    let boundary = runtime.hold_pipeline_test_boundary().await;
    let cursor = f.cursor(&id);
    let before = f.store().pipeline_goal_view(f.goal).unwrap();
    let failure = ScopeFailure::new();
    assert!(matches!(
        runtime.launch_pipeline_fix(cursor.clone()).await.unwrap(),
        LaunchResult::Waiting
    ));
    assert_eq!(f.store().pipeline_goal_view(f.goal).unwrap(), before);
    drop(boundary);

    runtime.wait_pipeline_test_boundary().await;
    assert!(matches!(
        runtime.launch_pipeline_fix(cursor).await.unwrap(),
        LaunchResult::Held
    ));
    let held = assert_hold(&f, &id, "task_scope_unresolved");
    assert!(held.cookie.is_none() && held.body.get("intent").is_none());
    drop(failure);
    runtime.shutdown().await.unwrap();
}

/// A qualified Resume lets the service advance from a durable paused boundary.
#[tokio::test]
async fn b9_tick_advances_prepared_task() {
    use crate::runtime::control::{
        AttentionOperationKind, GoalControl, OperationAvailability, UnavailableReason,
    };
    use std::time::Duration;

    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.advance_prepare(&id);
    let runtime = Arc::new(Runtime::new(f.owner.clone(), f.config.clone()).unwrap());
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    let lifecycle = |target, expected_goal| ControlRequest {
        request_id: Uuid::new_v4(),
        action: ControlAction::SetGoalLifecycle {
            project: f.project,
            goal: f.goal,
            expected_goal,
            target,
            reason: "pause between pipeline steps".into(),
        },
        ..f.accepted.clone()
    };
    let version = f.store().goal(f.goal).unwrap().unwrap().version;
    let ControlResponse::GoalLifecycleChanged {
        version,
        state: GoalState::Paused,
        ..
    } = runtime
        .handle_control(&stream, lifecycle(GoalControl::Pause, version))
        .await
        .unwrap()
    else {
        panic!("Goal did not pause")
    };
    runtime.start_qualified_service().await.unwrap();
    let resume = lifecycle(GoalControl::Resume, version);
    let rejected = f
        .store()
        .set_runtime_goal_lifecycle(
            &f.ingress,
            &resume,
            &crate::state::ResumeInputs {
                mode: f.config.execution.mode,
                policy_sha256: &f.profile.policy_sha256,
                stopping: false,
                pipeline_clis_sha256: Some(&"0".repeat(64)),
            },
        )
        .unwrap();
    assert!(matches!(
        rejected,
        ControlResponse::Unavailable {
            reason: UnavailableReason::GoalResumeHeld,
            ..
        }
    ));
    assert!(
        f.store()
            .pipeline_next_step(&f.owner, None)
            .unwrap()
            .is_none()
    );

    let queue = ControlRequest {
        request_id: Uuid::new_v4(),
        action: ControlAction::AttentionQueue {
            project: Some(f.project),
            after: None,
            maximum: 8,
        },
        ..f.accepted.clone()
    };
    let ControlResponse::AttentionPage { items, .. } =
        runtime.handle_control(&stream, queue).await.unwrap()
    else {
        panic!("expected attention page")
    };
    assert!(
        items
            .iter()
            .filter(|item| item.goal == f.goal)
            .flat_map(|item| &item.operations)
            .any(|op| {
                op.kind == AttentionOperationKind::GoalResume
                    && op.expected_version == version
                    && op.availability == OperationAvailability::Available
            })
    );
    assert!(matches!(
        runtime.handle_control(&stream, resume).await.unwrap(),
        ControlResponse::GoalLifecycleChanged {
            state: GoalState::Running,
            ..
        }
    ));
    let planned = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let view = f.store().pipeline_goal_view(f.goal).unwrap();
            if let Some(step) = view.steps.into_iter().find(|step| step.kind == "implement") {
                break step;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("daemon sweep must plan implementation after prepare");
    assert_eq!(planned.seq, 2);
    assert_eq!(planned.step_base, "a".repeat(40));
    assert_ne!(
        planned.input_sha256,
        crate::execution::verification::hash(&[])
    );
    assert!(planned.body["implement_nonce"].as_str().is_some());
    runtime.shutdown().await.unwrap();
}

/// Cancellation abandons unstarted work and holds an attempt with uncertain custody.
#[tokio::test]
async fn b9_tick_settles_cancelled_run() {
    use crate::runtime::control::GoalControl;
    use std::time::Duration;

    for unknown in [false, true] {
        let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
        let id = f.claim();
        if unknown {
            f.unknown(&id);
        }
        let runtime = Arc::new(Runtime::new(f.owner.clone(), f.config.clone()).unwrap());
        let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
        let version = f.store().goal(f.goal).unwrap().unwrap().version;
        let request = ControlRequest {
            request_id: Uuid::new_v4(),
            action: ControlAction::SetGoalLifecycle {
                target: GoalControl::Cancel,
                project: f.project,
                goal: f.goal,
                expected_goal: version,
                reason: "cancel pipeline work".into(),
            },
            ..f.accepted.clone()
        };
        runtime.handle_control(&stream, request).await.unwrap();
        runtime.start_qualified_service().await.unwrap();
        let view = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let view = f.store().pipeline_goal_view(f.goal).unwrap();
                let run = &view.runs[0];
                if run.state == "abandoned" || run.body["held"]["reason"] == "cancel_pending" {
                    break view;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("daemon sweep must settle a cancelled run");
        if unknown {
            assert_eq!(view.runs[0].state, "held");
            assert_eq!(view.steps.last().unwrap().state, "unknown");
            assert!(process_slot_occupied(&f.store().connection).unwrap());
        } else {
            assert_eq!(view.runs[0].state, "abandoned");
            assert_eq!(view.steps[0].state, "abandoned");
            assert_eq!(view.journals[0].state, "aborted");
            assert!(!schedule::project_occupied(&f.store().connection, f.project).unwrap());
        }
        assert!(
            f.store()
                .pipeline_next_step(&f.owner, None)
                .unwrap()
                .is_none()
        );
        runtime.shutdown().await.unwrap();
    }
}

/// The first Executor prompt is bound to the Task and a lost scope is held before launch.
#[tokio::test]
async fn b9_tick_implementation_input_uses_admitted_scope() {
    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.advance_prepare(&id);
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_plan_implementation(&f.owner, &cursor)
        .unwrap();
    let cursor = f.cursor(&id);
    let prompt = f
        .store()
        .pipeline_implementation_prompt(&f.owner, &cursor)
        .unwrap()
        .unwrap();
    let view = f.store().pipeline_goal_view(f.goal).unwrap();
    let step = view.steps.last().unwrap();
    assert_eq!(
        step.input_sha256,
        crate::execution::verification::hash(&prompt)
    );
    let prompt = String::from_utf8(prompt).unwrap();
    assert!(prompt.contains(r#""scope":["src/**"]"#));
    assert!(prompt.contains(r#""acceptance_criteria":["pass"]"#));

    let failure = ScopeFailure::new();
    assert!(
        f.store()
            .pipeline_implementation_prompt(&f.owner, &cursor)
            .unwrap()
            .is_none()
    );
    let held = assert_hold(&f, &id, "task_scope_unresolved");
    assert!(held.cookie.is_none() && held.body.get("intent").is_none());
    drop(failure);
}

/// Restart fences an unknown launch and settles its probe before admitting work.
#[tokio::test]
async fn b9_startup_reconciles_retired_launch_probe() {
    use crate::execution::owner::reopen_owner_for_test;

    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    // The first eligible Agent becomes the recorded probe after the wait matures.
    {
        let mut store = f.store();
        let tx = store.connection.transaction().unwrap();
        write_wait(&tx, &f.owner, &initial_wait(&f.owner)).unwrap();
        tx.commit().unwrap();
    }
    f.launching(&id, "implement");
    let old = f.owner.epoch;
    let state = f.owner.state_path().to_path_buf();
    let config = f.config.clone();
    let goal = f.goal;
    {
        let before = f.store().pipeline_takeover_view().unwrap();
        assert_eq!(before.steps[0].state, "launching");
        let wait = before.limit_wait.unwrap();
        assert_eq!(wait.state, "probing");
        assert_eq!(wait.probe_run.as_deref(), Some(id.as_str()));
    }
    // The fixture Runtime's aborted IPC task still holds the owner until Tokio drops it.
    let released = Arc::downgrade(&f.owner);
    drop(f.owner);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while released.upgrade().is_some() {
        assert!(tokio::time::Instant::now() < deadline, "owner retained");
        tokio::task::yield_now().await;
    }
    let owner = reopen_owner_for_test(&released, || {
        RuntimeOwner::open_mode(&state, crate::config::ExecutionMode::CliPipeline)
    })
    .unwrap();
    assert!(owner.epoch > old);
    model_pipeline_qualification(&owner, &config);
    let runtime = Arc::new(Runtime::new(owner.clone(), config).unwrap());
    runtime.start_qualified_service().await.unwrap();
    {
        let mut store = owner.store.lock().unwrap();
        let snapshot = store.pipeline_takeover_view().unwrap();
        assert_eq!(
            (
                snapshot.runs[0].owner_epoch,
                snapshot.runs[0].state.as_str()
            ),
            (owner.epoch, "held")
        );
        assert_eq!(
            (
                snapshot.steps[0].owner_epoch,
                snapshot.steps[0].state.as_str()
            ),
            (owner.epoch, "unknown")
        );
        assert_eq!(snapshot.steps[0].body["reason"], "launch_unknown");
        assert_eq!(snapshot.steps[0].body["death_confirmed"], false);
        let wait = snapshot.limit_wait.as_ref().unwrap();
        assert_eq!(
            (wait.owner_epoch, wait.state.as_str()),
            (owner.epoch, "waiting")
        );
        assert!(wait.probe_run.is_none());
        assert_eq!(store.pipeline_goal_view(goal).unwrap().steps.len(), 2);

        store.pipeline_take_over(&owner, &snapshot).unwrap();
        assert_eq!(store.pipeline_takeover_view().unwrap(), snapshot);
    }
    runtime.shutdown().await.unwrap();
}

/// Observing a matching orphan records its PID and never certifies its death.
#[tokio::test]
async fn b9_startup_orphan_match_keeps_process_slot() {
    use startup::StartupProcessObservation;

    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.launching(&id, "implement");
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_record_running(&f.owner, &cursor, 42, "1:2")
        .unwrap();
    let mut store = f.store();
    let step = store.pipeline_takeover_view().unwrap().steps.remove(0);
    store
        .pipeline_reconcile_startup_process(&f.owner, &step, StartupProcessObservation::Alive(77))
        .unwrap();
    let after = store.pipeline_takeover_view().unwrap();
    assert_eq!(after.runs[0].state, "held");
    assert_eq!(after.steps[0].body["reason"], "alive_orphan");
    assert_eq!(after.steps[0].body["orphan_pid"], 77);
    assert_eq!(after.steps[0].body["death_confirmed"], false);
    assert!(process_slot_occupied(&store.connection).unwrap());
}

/// Retry regenerates the Executor input and leaves the provider wait in force.
#[tokio::test]
async fn b9_retry_regenerates_input_after_certified_limit() {
    use retry::AutomaticRetryEvidence;

    for verified in [true, false] {
        let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
        let id = f.claim();
        f.advance_prepare(&id);
        let cursor = f.cursor(&id);
        f.store()
            .pipeline_plan_implementation(&f.owner, &cursor)
            .unwrap();
        let cursor = f.cursor(&id);
        assert_eq!(
            f.store()
                .pipeline_begin_launch(
                    &f.owner,
                    &cursor,
                    Some("0123456789abcdef"),
                    Some(&rrx_process_tracker::launch_mark().unwrap()),
                    &json!({})
                )
                .unwrap(),
            PipelineLaunch::Started
        );
        let cursor = f.cursor(&id);
        f.store()
            .pipeline_record_running(&f.owner, &cursor, 42, "1:2")
            .unwrap();
        let cursor = f.cursor(&id);
        f.store()
            .pipeline_record_exit(&f.owner, &cursor, &death(), Some("limit"), &json!({}))
            .unwrap();
        let cursor = f.cursor(&id);
        f.store()
            .pipeline_record_limited(&f.owner, &cursor)
            .unwrap();
        let cursor = f.cursor(&id);
        let mut store = f.store();
        let before = store.pipeline_goal_view(f.goal).unwrap();
        let prior = before.steps.last().unwrap();
        let evidence = if verified {
            AutomaticRetryEvidence::Verified { agent_diff: None }
        } else {
            AutomaticRetryEvidence::WorkspaceUnverified
        };
        store
            .pipeline_plan_automatic_retry(&f.owner, &cursor, evidence)
            .unwrap();
        let after = store.pipeline_goal_view(f.goal).unwrap();
        assert_eq!(&after.steps[..before.steps.len()], &before.steps);
        assert_eq!(after.provider_wait, before.provider_wait);
        let next = after.steps.last().unwrap();
        assert_eq!(
            (next.seq, next.attempt, next.kind.as_str()),
            (prior.seq, 2, "implement")
        );
        assert!(next.cookie.is_none());
        assert!(store.pipeline_next_step(&f.owner, None).unwrap().is_none());
        if verified {
            assert_eq!(next.state, "planned");
            assert_ne!(next.body["implement_nonce"], prior.body["implement_nonce"]);
            assert_ne!(next.input_sha256, prior.input_sha256);
        } else {
            assert_eq!(after.runs[0].state, "held");
            assert_eq!(next.state, "held");
            assert_eq!(next.body["reason"], "worktree_drift");
        }
    }
}

/// An unknown launch cannot authorize a new attempt through the automatic path.
#[tokio::test]
async fn b9_retry_refuses_unknown_process() {
    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.unknown(&id);
    let cursor = f.cursor(&id);
    let mut store = f.store();
    let before = store.pipeline_goal_view(f.goal).unwrap();
    let error = store
        .pipeline_plan_automatic_retry(
            &f.owner,
            &cursor,
            retry::AutomaticRetryEvidence::Verified { agent_diff: None },
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "pipeline retry source changed");
    assert_eq!(store.pipeline_goal_view(f.goal).unwrap(), before);
}

/// Scope loss after Reviewer preparation leaves a recoverable hold before launch intent.
#[tokio::test]
async fn f_k2f_reviewer_late_scope_holds_before_intent() {
    use crate::execution::pipeline::{
        StepInput,
        review::REVIEW_SCHEMA,
        review_snapshot::snapshot_path,
        test_support::{LaunchPhase, pause_launch},
    };

    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.advance_prepare(&id);
    let mut next = planned(&id, 2, 1, "review");
    next.body["review_nonce"] = json!(Uuid::new_v4().simple().to_string());
    f.seed_next(&id, &next);
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_review_preflight(&f.owner, &cursor, &"b".repeat(40))
        .unwrap();

    let root = &f.config.pipeline.as_ref().unwrap().work_root;
    let input = StepInput {
        work: snapshot_path(root, &id, 2, 1).unwrap(),
        prompt: b"fixture review prompt\n".to_vec(),
        schema: REVIEW_SCHEMA.into(),
    };
    let runtime = Arc::new(Runtime::new(f.owner.clone(), f.config.clone()).unwrap());
    runtime.start_pipeline_fixture().await.unwrap();
    runtime.wait_pipeline_test_boundary().await;
    let (_release, intent_attempted) = pause_launch(LaunchPhase::BeforeIntent);
    let failure = ScopeFailure::new();
    let result = tokio::select! {
        result = runtime.launch_pipeline_step(f.cursor(&id), input) => result.unwrap(),
        _ = intent_attempted => panic!("Reviewer launch reached the Store intent transaction after losing scope"),
    };
    assert!(matches!(result, LaunchResult::Held));
    let held = assert_hold(&f, &id, "task_scope_unresolved");
    assert!(held.cookie.is_none() && held.body.get("intent").is_none());
    assert_eq!(held.body["death_confirmed"], true);
    assert_eq!(held.body["snapshot_tree"], "b".repeat(40));
    assert!(!root.join("runs").join(&id).join("2-1").exists());
    drop(failure);
    runtime.shutdown().await.unwrap();
}

/// Invalid typed Store plans and control requests roll back the entire acceptance.
#[tokio::test]
async fn f_k4_store_and_control_acceptance() {
    let f = fixture().await;
    let runtime = Runtime::new(f.owner.clone(), f.config.clone()).unwrap();
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    for mutation in 0..19 {
        let mut plan = plan(&f);
        match mutation {
            0 => plan.execution = None,
            1 => plan.execution.as_mut().unwrap()["task_scopes"] = json!({}),
            2 => plan.execution.as_mut().unwrap()["task_scopes"]["extra"] = json!(["src/**"]),
            3 => plan.tasks.push(plan.tasks[0].clone()),
            4 => plan.tasks[0].key.clear(),
            5 => plan.execution.as_mut().unwrap()["task_scopes"]["task"] = json!([]),
            6 => plan.execution.as_mut().unwrap()["task_scopes"]["task"] = json!("src/**"),
            7 => plan.execution.as_mut().unwrap()["task_scopes"]["task"] = json!(vec!["a"; 65]),
            8 => plan.execution.as_mut().unwrap()["task_scopes"]["task"] = json!(["a".repeat(513)]),
            9 => plan.execution.as_mut().unwrap()["task_scopes"]["task"] = json!(["src//a"]),
            10 => plan.execution.as_mut().unwrap()["blocking_severity"] = json!("info"),
            11 => plan.execution.as_mut().unwrap()["max_fix_rounds"] = json!(3),
            12 => plan.execution.as_mut().unwrap()["max_limit_waits"] = json!(7),
            13 => plan.tasks[0].executor = "other".into(),
            14 => plan.tasks[0].reviewers = vec![],
            15 => {
                plan.definition.criteria[0].evaluator = CriterionEvaluator::Human {
                    goal_pack_input: false,
                }
            }
            16 => plan.execution.as_mut().unwrap()["task_scopes"]["task"] = json!([1]),
            17 => plan.execution.as_mut().unwrap()["task_scopes"]["task"] = json!(["./src"]),
            _ => plan.execution.as_mut().unwrap()["task_scopes"]["task"] = json!(["a\\b"]),
        }
        let profile = profile(&f, &plan);
        let req = request(&f, plan.clone());
        let unchecked = ValidatedGoalPlan::store_test_plan(plan);
        let before = counts(&f);
        assert!(
            f.store()
                .pipeline_accept_goal(&f.ingress, &req, &unchecked, &profile)
                .is_err(),
            "Store {mutation}"
        );
        assert_eq!(counts(&f), before);
        assert!(
            runtime.handle_control(&stream, req).await.is_err(),
            "control {mutation}"
        );
        assert_eq!(counts(&f), before);
    }
    for field in ["policy", "tests", "clis", "plan"] {
        let plan = plan(&f);
        let mut profile = profile(&f, &plan);
        match field {
            "policy" => profile.policy_sha256 = "0".repeat(64),
            "tests" => {
                profile.tests_profile_digest = "0".repeat(64);
                profile.policy_sha256 = profile.policy_digest().unwrap();
            }
            "clis" => profile.clis_sha256 = "INVALID".into(),
            _ => {
                profile.body["task_scopes"]["task"] = json!(["tests/**"]);
                profile.policy_sha256 = profile.policy_digest().unwrap();
            }
        }
        let before = counts(&f);
        assert!(
            f.store()
                .pipeline_accept_goal(
                    &f.ingress,
                    &request(&f, plan.clone()),
                    &ValidatedGoalPlan::store_test_plan(plan),
                    &profile
                )
                .is_err()
        );
        assert_eq!(counts(&f), before);
    }
    runtime.shutdown().await.unwrap();
}

/// Store acceptance binds the exact request while allowing workflow normalization and binary keys.
#[tokio::test]
async fn f_k4_acceptance_binds_source_plan() {
    let f = fixture().await;
    let mut source = plan(&f);
    let key = "\0task";
    source.tasks[0].key = key.into();
    source.tasks[0].workflow = crate::config::WorkflowClass::Quick;
    source.execution.as_mut().unwrap()["task_scopes"] = json!({(key): ["src/**"]});
    let profile = profile(&f, &source);
    let request = request(&f, source.clone());
    let mut config = f.config.clone();
    config.minimum_workflow = crate::config::WorkflowClass::Strict;
    let mut unrelated = source.clone();
    unrelated.tasks[0].title.push_str(" changed");
    let unrelated = unrelated.validate(&config).unwrap();
    let before = counts(&f);
    assert_eq!(
        f.store()
            .pipeline_accept_goal(&f.ingress, &request, &unrelated, &profile)
            .unwrap_err()
            .to_string(),
        "validated Goal plan differs from request"
    );
    assert_eq!(counts(&f), before);

    let validated = source.validate(&config).unwrap();
    let mut store = f.store();
    let response = store
        .pipeline_accept_goal(&f.ingress, &request, &validated, &profile)
        .unwrap();
    assert_eq!(
        store
            .pipeline_accept_goal(&f.ingress, &request, &unrelated, &profile)
            .unwrap_err()
            .to_string(),
        "validated Goal plan differs from request"
    );
    let replay = store
        .pipeline_accept_goal(&f.ingress, &request, &validated, &profile)
        .unwrap();
    assert_eq!(
        serde_json::to_value(&response).unwrap(),
        serde_json::to_value(replay).unwrap()
    );
    let ControlResponse::GoalAccepted { goal, .. } = response else {
        panic!("expected Goal acceptance")
    };
    let task = store.tasks(f.project, Some(goal)).unwrap().remove(0);
    assert_eq!(task.workflow, crate::config::WorkflowClass::Strict);
    let (stored_key, scope): (String, String) = store.connection.query_row(
        "SELECT plan_key,scope_json FROM pipeline_task_bindings WHERE goal_id=?1 AND task_id=?2",
        params![goal.to_string(), task.id.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(stored_key, key);
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&scope).unwrap(),
        ["src/**"]
    );
}

/// Control pin currency and pipeline configuration are checked independently of native agents.
#[tokio::test]
async fn f_k4_control_pins() {
    for mismatch in [false, true] {
        let f = fixture().await;
        let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
        let mut config = f.config.clone();
        config.agents.clear();
        CliQualifier::current(&f.owner, config.pipeline.as_ref().unwrap()).unwrap();
        if mismatch {
            config
                .pipeline
                .as_mut()
                .unwrap()
                .clis
                .codex
                .version
                .push_str("changed");
        }
        let runtime = Runtime::new(f.owner.clone(), config).unwrap();
        let before = counts(&f);
        let result = runtime.handle_control(&stream, request(&f, plan(&f))).await;
        if mismatch {
            assert!(result.is_err());
            assert_eq!(counts(&f), before);
        } else {
            assert!(matches!(
                result.unwrap(),
                ControlResponse::GoalAccepted { .. }
            ));
        }
        runtime.shutdown().await.unwrap();
    }
}

/// Binding SQL guards reject mutation and replacement while retaining the accepted rows.
#[tokio::test]
async fn f_k5_binding_guards() {
    let f = fixture().await;
    let store = f.store();
    let original: String = store
        .connection
        .query_row(
            "SELECT scope_json FROM pipeline_task_bindings WHERE goal_id=?1",
            [f.goal.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    store
        .connection
        .pragma_update(None, "recursive_triggers", false)
        .unwrap();
    for sql in [
        "UPDATE pipeline_task_bindings SET plan_key='other'",
        "DELETE FROM pipeline_task_bindings",
        "INSERT OR REPLACE INTO pipeline_task_bindings SELECT * FROM pipeline_task_bindings",
        "INSERT OR REPLACE INTO pipeline_task_bindings(goal_id,task_id,project_id,plan_key,scope_json,accepted_epoch) SELECT goal_id,'00000000-0000-0000-0000-000000000001',project_id,plan_key,scope_json,accepted_epoch FROM pipeline_task_bindings",
        "INSERT INTO pipeline_task_bindings(goal_id,task_id,project_id,plan_key,scope_json,accepted_epoch) SELECT goal_id,'00000000-0000-0000-0000-000000000001',project_id,'foreign',scope_json,accepted_epoch-1 FROM pipeline_task_bindings",
        "UPDATE goal_execution_profiles SET binding_sha256=printf('%064d',0)",
    ] {
        assert!(store.connection.execute(sql, []).is_err(), "{sql}");
    }
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT scope_json FROM pipeline_task_bindings WHERE goal_id=?1",
                [f.goal.to_string()],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        original
    );
    let cleanup_guards:u64=store.connection.query_row("SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND tbl_name='pipeline_test_cleanup'",[],|r|r.get(0)).unwrap();
    assert_eq!(cleanup_guards, 10);
    let tables: BTreeSet<String>=store.connection.prepare("SELECT name FROM sqlite_schema WHERE type='table' AND (name GLOB 'pipeline_*' OR name='goal_execution_profiles')").unwrap().query_map([],|r|r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(
        tables,
        tables_at(SCHEMA_VERSION).map(str::to_owned).collect()
    );
}

/// Acceptance rolls back earlier bindings when a later binding or the ack cannot be written.
#[tokio::test]
async fn f_k4_acceptance_atomicity() {
    for fail_binding in [false, true] {
        let f = fixture().await;
        let mut plan = plan(&f);
        plan.tasks[0].key = "a".into();
        let mut second = plan.tasks[0].clone();
        second.key = "z".into();
        second.title = "distinct task".into();
        plan.tasks.push(second);
        plan.execution.as_mut().unwrap()["task_scopes"] =
            json!({"a":["src/a/**"],"z":["src/z/**"]});
        let profile = profile(&f, &plan);
        let validated = plan.clone().validate(&f.config).unwrap();
        let req = request(&f, plan);
        let before = counts(&f);
        if fail_binding {
            f.store().connection.execute_batch("CREATE TRIGGER d28_injected_failure BEFORE INSERT ON pipeline_task_bindings WHEN NEW.plan_key='z' BEGIN SELECT RAISE(ABORT,'injected binding failure'); END;").unwrap();
        } else {
            f.store()
                .connection
                .authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
                    AuthAction::Insert {
                        table_name: "runtime_control_acks",
                    } => Authorization::Deny,
                    _ => Authorization::Allow,
                }));
        }
        assert!(
            f.store()
                .pipeline_accept_goal(&f.ingress, &req, &validated, &profile)
                .is_err()
        );
        assert_eq!(counts(&f), before);
        if fail_binding {
            f.store()
                .connection
                .execute_batch("DROP TRIGGER d28_injected_failure")
                .unwrap();
        } else {
            f.store()
                .connection
                .authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
        }
        let first = f
            .store()
            .pipeline_accept_goal(&f.ingress, &req, &validated, &profile)
            .unwrap();
        let saved = counts(&f);
        assert_eq!(
            serde_json::to_value(first).unwrap(),
            serde_json::to_value(
                f.store()
                    .pipeline_accept_goal(&f.ingress, &req, &validated, &profile)
                    .unwrap()
            )
            .unwrap()
        );
        assert_eq!(counts(&f), saved);
    }
}

/// Corrupt, foreign and unadmitted TestsProfiles cannot be accepted through Store or control.
#[tokio::test]
async fn f_k4_tests_profile_integrity() {
    let f = fixture().await;
    let other = fixture_with_owner(true, Some(f.owner.clone())).await;
    let mut foreign = f.profile.clone();
    foreign.tests_profile_digest = other.profile.tests_profile_digest.clone();
    foreign.policy_sha256 = foreign.policy_digest().unwrap();
    let req = request(&f, plan(&f));
    let before = counts(&f);
    assert!(
        f.store()
            .pipeline_accept_goal(&f.ingress, &req, &f.validated, &foreign)
            .is_err()
    );
    assert_eq!(counts(&f), before);
    f.store().connection.execute("INSERT OR REPLACE INTO verification_profiles(project_id,digest,body) SELECT project_id,digest,body || ' ' FROM verification_profiles WHERE project_id=?1",[f.project.to_string()]).unwrap();
    assert!(
        f.store()
            .pipeline_accept_goal(&f.ingress, &req, &f.validated, &f.profile)
            .is_err()
    );
    let runtime = Runtime::new(f.owner.clone(), f.config.clone()).unwrap();
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    assert!(runtime.handle_control(&stream, req).await.is_err());
    assert_eq!(counts(&f), before);
    runtime.shutdown().await.unwrap();
}

/// Native acceptance refuses execution policies and never creates pipeline records.
#[tokio::test]
async fn f_k4_native_execution_refused() {
    let f = fixture_mode(false).await;
    assert!(matches!(
        f.store()
            .runtime_goal_facts(
                &f.ingress,
                f.project,
                f.goal,
                None,
                PipelineServiceState::ModeMismatch
            )
            .unwrap(),
        ControlResponse::GoalFacts {
            pipeline: None,
            attention: crate::runtime::control::UnavailableReason::NativeBindingUnavailable,
            ..
        }
    ));
    let mut plan = plan(&f);
    plan.execution = Some(f.profile.body.clone());
    assert!(plan.clone().validate(&f.config).is_err());
    let req = request(&f, plan.clone());
    let before = counts(&f);
    assert!(
        f.store()
            .accept_runtime_goal(
                &f.ingress,
                &req,
                &ValidatedGoalPlan::store_test_plan(plan),
                &"a".repeat(64)
            )
            .is_err()
    );
    assert_eq!(counts(&f), before);
}

/// Takeover retains original binding epochs and retry refuses unresolved scope while abandonment remains available.
#[tokio::test]
async fn f_k5_takeover_and_recovery() {
    use crate::execution::owner::reopen_owner_for_test;

    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let state = f.owner.state_path().to_path_buf();
    let config = f.config.clone();
    let mut run = read_run_fixture(&f);
    let goal = f.goal;
    let task = f.task;
    let original: String = f
        .store()
        .connection
        .query_row(
            "SELECT binding_sha256 FROM goal_execution_profiles WHERE goal_id=?1",
            [goal.to_string()],
            |r| r.get(0),
        )
        .unwrap();
    drop(f.ingress);
    let released = Arc::downgrade(&f.owner);
    drop(f.owner);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while released.upgrade().is_some() {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::task::yield_now().await;
    }
    let owner = reopen_owner_for_test(&released, || {
        RuntimeOwner::open_mode(&state, crate::config::ExecutionMode::CliPipeline)
    })
    .unwrap();
    let runtime = Runtime::new(owner.clone(), config).unwrap();
    let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
    let ingress = HumanIngress::from_connection(&runtime, &stream).unwrap();
    {
        let mut store = owner.store.lock().unwrap();
        let expected = store.pipeline_takeover_view().unwrap();
        store.pipeline_take_over(&owner, &expected).unwrap();
        run.owner_epoch = owner.epoch;
        let tx = store.connection.transaction().unwrap();
        assert_eq!(executor_scopes(&tx, &run).unwrap(), vec!["src/**"]);
        tx.commit().unwrap();
        let view = store.pipeline_task_view(goal, task).unwrap();
        let last = view.steps.last().unwrap();
        let cursor = PipelineCursor {
            run_id: id,
            run_version: view.runs[0].version,
            seq: last.seq,
            attempt: last.attempt,
            step_version: last.version,
            wait_version: view.provider_wait.as_ref().map(|w| w.version),
        };
        let mut req = PipelineRecoveryRequest {
            request_id: Uuid::new_v4(),
            cursor,
            then_action: "retry".into(),
            reason: "operator".into(),
        };
        let failure = ScopeFailure::new();
        assert_eq!(
            store
                .pipeline_recover(&owner, &ingress, &req, &recovery_evidence())
                .unwrap_err()
                .to_string(),
            "task_scope_unresolved"
        );
        assert_eq!(store.pipeline_task_view(goal, task).unwrap(), view);
        req.then_action = "abandon_run".into();
        store
            .pipeline_recover(&owner, &ingress, &req, &recovery_evidence())
            .unwrap();
        assert_eq!(
            store.pipeline_task_view(goal, task).unwrap().runs[0].state,
            "abandoned"
        );
        let current: String = store
            .connection
            .query_row(
                "SELECT binding_sha256 FROM goal_execution_profiles WHERE goal_id=?1",
                [goal.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(current, original);
        drop(failure);
    }
    runtime.shutdown().await.unwrap();
}
