use super::super::b9::ScopeFailure;
use super::*;

/// Round context commits a recoverable re-test hold and preserves the real admitted command for recovery.
#[tokio::test]
async fn f_k2e_terminal_round() {
    for corrupt_profile in [false, true] {
        for action in ["retry", "abandon_run"] {
            let h = Harness::new(2, false).await;
            let original = h.step();
            let expected =
                h.f.store()
                    .pipeline_tests_profile_digest(h.f.project)
                    .unwrap();
            let profile = decode_tests_profile(
                &expected,
                &h.f.store()
                    .connection
                    .query_row(
                        "SELECT body FROM verification_profiles WHERE project_id=?1",
                        [h.f.project.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                    .unwrap(),
            )
            .unwrap();
            if corrupt_profile {
                change_catalog(&h.f);
            }
            let failure = ScopeFailure::new();
            h.runtime.wait_pipeline_test_boundary().await;
            assert!(
                !h.runtime
                    .plan_pipeline_round_test(h.f.cursor(&h.id))
                    .await
                    .unwrap()
            );
            let step = h.step();
            let reason = if corrupt_profile {
                "tests_profile_changed"
            } else {
                "task_scope_unresolved"
            };
            assert_eq!(step.state, "held");
            assert_eq!(step.body["reason"], reason);
            assert_eq!(step.seq, original.seq + 1);
            assert_eq!(step.attempt, 1);
            assert_eq!(step.body["death_confirmed"], true);
            assert_eq!(
                step.body["command_id"],
                if corrupt_profile {
                    "tests_profile_changed"
                } else {
                    &profile.proposal.commands[0].id
                }
            );
            assert_eq!(
                h.f.store()
                    .pipeline_goal_view(h.f.goal)
                    .unwrap()
                    .steps
                    .iter()
                    .find(|s| s.seq == original.seq && s.attempt == original.attempt)
                    .unwrap(),
                &original
            );
            drop(failure);
            if !corrupt_profile {
                let request = recovery(&h.f, &h.id, action);
                h.f.store()
                    .pipeline_recover(&h.f.owner, &h.f.ingress, &request, &recovery_evidence())
                    .unwrap();
                if action == "retry" {
                    let step = h.step();
                    crate::execution::pipeline::tests_runner::selected(&profile, &step).unwrap();
                    assert_eq!(step.state, "planned");
                }
            }
            h.close().await;
        }
    }
}

/// Planned, exited and committed round contexts hold once and retain existing death observations.
#[tokio::test]
async fn f_k2e_store_context_states() {
    for state in ["planned", "exited", "committed"] {
        let f = fixture().await;
        let id = store_exited(&f, "implement");
        if state == "committed" {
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
        }
        if state == "planned" {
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
            let cursor = f.cursor(&id);
            f.store()
                .pipeline_adopt(&f.owner, &cursor, &json!({}))
                .unwrap();
            let mut next = planned(&id, 3, 1, "test");
            next.step_base = "b".repeat(40);
            let cursor = f.cursor(&id);
            f.store()
                .pipeline_plan_next(&f.owner, &cursor, &next, true)
                .unwrap();
        }
        let before = f.store().pipeline_goal_view(f.goal).unwrap();
        let cursor = f.cursor(&id);
        let failure = ScopeFailure::new();
        assert_eq!(
            f.store()
                .pipeline_round_context(&f.owner, &cursor)
                .err()
                .unwrap()
                .to_string(),
            "task_scope_unresolved"
        );
        let view = f.store().pipeline_goal_view(f.goal).unwrap();
        let step = view.steps.last().unwrap();
        assert_eq!(step.state, "held");
        assert_eq!(view.runs[0].state, "held");
        assert_eq!(step.body["reason"], "task_scope_unresolved");
        if state == "planned" {
            assert_eq!(step.body["death_confirmed"], true);
        } else {
            assert_eq!(
                step.body["death_evidence"],
                before.steps.last().unwrap().body["death_evidence"]
            );
        }
        drop(failure);
    }
}

/// Runtime round, confirm and fix boundaries return the Store's committed hold without a second CAS.
#[tokio::test]
async fn f_k2e_runtime_boundaries() {
    for entry in [
        "decide",
        "confirm_prepare",
        "confirm_launch",
        "confirm_adopt",
        "fix",
    ] {
        let h = Harness::new(2, entry == "fix").await;
        if entry == "fix" {
            assert_eq!(h.test().await, RoundDecision::Fix);
        } else {
            h.to_confirm().await;
            if entry == "confirm_adopt" {
                h.confirmation_exit(&serde_json::to_string(&h.labels("confirmed")).unwrap())
                    .await;
            }
        }
        h.runtime.wait_pipeline_test_boundary().await;
        let cursor = h.f.cursor(&h.id);
        let version = cursor.step_version;
        let failure = ScopeFailure::new();
        match entry {
            "decide" => assert_eq!(
                h.runtime.decide_pipeline_round(cursor).await.unwrap(),
                Some(RoundDecision::Hold("task_scope_unresolved"))
            ),
            "confirm_prepare" => assert!(
                h.runtime
                    .prepare_pipeline_confirm(cursor)
                    .await
                    .unwrap()
                    .is_none()
            ),
            "confirm_launch" => assert!(matches!(
                h.runtime.launch_pipeline_confirm(cursor).await.unwrap(),
                LaunchResult::Held
            )),
            "confirm_adopt" => assert!(!h.runtime.adopt_pipeline_confirm(cursor).await.unwrap()),
            _ => assert!(matches!(
                h.runtime.launch_pipeline_fix(cursor).await.unwrap(),
                LaunchResult::Held
            )),
        }
        let step = h.step();
        assert_eq!(step.state, "held");
        assert_eq!(step.body["reason"], "task_scope_unresolved");
        assert_eq!(step.version, version + 1);
        drop(failure);
        h.close().await;
    }
}

/// Mid-operation Store holds retain their reason through filtering, confirm preparation and fix input reads.
#[tokio::test]
async fn f_k2e_runtime_rereads() {
    for (entry, reads) in [
        ("decide", 1),
        ("decide", 2),
        ("confirm_prepare", 1),
        ("confirm_prepare", 2),
        ("confirm_launch", 1),
        ("confirm_launch", 2),
        ("fix", 1),
    ] {
        let h = Harness::new(2, entry == "fix").await;
        if entry == "decide" {
            assert_eq!(h.test().await, RoundDecision::Review);
            h.reviewed(h.findings(), "request_changes").await;
        } else if entry == "fix" {
            assert_eq!(h.test().await, RoundDecision::Fix);
        } else {
            h.to_confirm().await;
        }
        h.runtime.wait_pipeline_test_boundary().await;
        let failure = ScopeFailure::after(reads);
        let cursor = h.f.cursor(&h.id);
        match entry {
            "decide" => assert_eq!(
                h.runtime.decide_pipeline_round(cursor).await.unwrap(),
                Some(RoundDecision::Hold("task_scope_unresolved"))
            ),
            "confirm_prepare" => assert!(
                h.runtime
                    .prepare_pipeline_confirm(cursor)
                    .await
                    .unwrap()
                    .is_none()
            ),
            "confirm_launch" => assert!(matches!(
                h.runtime.launch_pipeline_confirm(cursor).await.unwrap(),
                LaunchResult::Held
            )),
            _ => assert!(matches!(
                h.runtime.launch_pipeline_fix(cursor).await.unwrap(),
                LaunchResult::Held
            )),
        }
        assert_eq!(h.step().body["reason"], "task_scope_unresolved");
        assert_eq!(h.step().state, "held");
        drop(failure);
        h.close().await;
    }
}
