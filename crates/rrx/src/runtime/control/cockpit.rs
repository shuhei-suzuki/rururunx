//! Bounded, value-free refusals and data-only rows for the cockpit read surface.
use crate::domain::{GoalId, GoalState, ProjectId, ProjectState, TaskId, TaskState};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub use crate::cockpit::limits::{COCKPIT_KEY_BYTES, COCKPIT_PAGE_MAXIMUM};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, try_from = "String")]
pub struct CockpitKey(String);

impl CockpitKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CockpitKey {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.len() > COCKPIT_KEY_BYTES {
            return Err("cockpit cursor key exceeds bound");
        }
        Ok(Self(text))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitCursor {
    pub epoch: u64,
    pub after: CockpitKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitTaskCursor {
    pub epoch: u64,
    pub goal_version: u64,
    pub after: CockpitKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case", deny_unknown_fields)]
pub enum Shown<T> {
    Value { value: T },
    Absent {}, // Serde ignores extra fields on internally tagged unit variants.
    Withheld { reason: Withheld },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Withheld {
    TooLarge,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitProjectRow {
    pub id: ProjectId,
    pub version: u64,
    pub body: Shown<CockpitProjectFields>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitProjectFields {
    pub name: Shown<String>,
    pub state: ProjectState,
    pub blocked_reason: Option<String>,
    pub root: Shown<PathBuf>,
    pub worktree_root: Shown<PathBuf>,
    pub base_branch: Shown<String>,
    pub repository: Shown<CockpitRepositoryIdentity>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitRepositoryIdentity {
    pub common_dir: PathBuf,
    pub base_root_commits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitGoalRow {
    pub id: GoalId,
    pub version: u64,
    pub body: Shown<CockpitGoalFields>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitGoalFields {
    pub title: Shown<String>,
    pub state: GoalState,
    pub accepted: bool,
    pub pipeline: bool,
    pub status: CockpitState,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CockpitGoalHeader {
    Readable {
        state: GoalState,
        accepted: bool,
        pipeline: bool,
        status: CockpitState,
    },
    Unreadable {
        reason: Withheld,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitTaskRow {
    pub id: TaskId,
    pub version: u64,
    pub body: Shown<CockpitTaskFields>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitTaskFields {
    pub stored_state: TaskState,
    pub status: CockpitState,
    pub phase: Shown<CockpitPhase>,
    pub title: Shown<String>,
    pub issue: Option<u64>,
    pub worktree: Shown<PathBuf>,
    pub branch: Shown<String>,
    pub location_source: CockpitLocationSource,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CockpitPhase {
    Stored {
        name: String,
    },
    PipelineStep {
        kind: CockpitPipelineStep,
        state: CockpitPipelineStepState,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CockpitPipelineStep {
    Prepare,
    Implement,
    Test,
    Review,
    Confirm,
    Fix,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CockpitPipelineStepState {
    Planned,
    Launching,
    Running,
    Exited,
    Committed,
    Adopted,
    Rejected,
    Limited,
    Interrupted,
    Unknown,
    Held,
    Abandoned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CockpitLocationSource {
    TaskRecord,
    PipelineRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitState {
    pub status: CockpitStatus,
    pub reason: CockpitStateReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CockpitStatus {
    Active,
    WaitingForHuman,
    Stopped,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CockpitStateReason {
    GoalWaitingHuman,
    TaskWaitingHuman,
    TaskWaitingApproval,
    PipelineHeld,
    GoalRunning,
    TaskWorking,
    PipelineRunning,
    GoalCompleted,
    GoalCancelled,
    GoalPaused,
    TaskCompleted,
    TaskCancelled,
    TaskMerged,
    PipelineCompleted,
    PipelineAbandoned,
    GoalFailed,
    TaskFailed,
    GoalUnreadable,
    GoalNotAccepted,
    GoalNotRunning,
    GoalBlocked,
    TaskStateNotClassified,
    PipelineRunMismatch,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{AgentConfig, Config},
        domain::Scope,
        runtime::{
            control::{ControlAction, ControlResponse, HumanIngress, UnavailableReason},
            tests::{ControlFixture, plan},
        },
    };
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    fn golden<T: Serialize + DeserializeOwned>(expected: Value) {
        let decoded = serde_json::from_value::<T>(expected.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), expected);
        if expected.is_object() {
            let mut unknown = expected;
            unknown["extra"] = 1.into();
            assert!(serde_json::from_value::<T>(unknown).is_err());
        }
    }

    // T-A-WIRE mutations: rename a stored enum, change a new enum's tag,
    // accept unknown keys, or admit keys over the cursor cap.
    #[test]
    fn t_a_wire_closed_shapes_and_enum_spellings() {
        let id = "00000000-0000-0000-0000-000000000001";
        let epoch = 3;
        let version = 5;
        let cursor = json!({"epoch":epoch,"after":""});
        let task_cursor = json!({"epoch":epoch,"goal_version":version,"after":id});
        golden::<CockpitKey>(json!(""));
        golden::<CockpitKey>(json!("é".repeat(COCKPIT_KEY_BYTES / 2)));
        assert!(
            serde_json::from_value::<CockpitKey>(json!("é".repeat(COCKPIT_KEY_BYTES / 2 + 1)))
                .is_err()
        );
        golden::<CockpitCursor>(cursor.clone());
        golden::<CockpitTaskCursor>(task_cursor.clone());
        golden::<ControlAction>(json!({"action":"cockpit_projects","after":cursor,"maximum":1}));
        golden::<ControlAction>(
            json!({"action":"cockpit_goals","project":id,"after":null,"maximum":1}),
        );
        golden::<ControlAction>(
            json!({"action":"cockpit_tasks","project":id,"goal":id,"after":task_cursor,"maximum":1}),
        );

        let shown = |v| json!({"is":"value","value":v});
        let absent = json!({"is":"absent"});
        let invalid = json!({"is":"withheld","reason":"invalid"});
        golden::<Shown<String>>(shown(json!("title")));
        golden::<Shown<String>>(absent.clone());
        golden::<Shown<String>>(invalid.clone());
        golden::<Withheld>(json!("invalid"));
        golden::<Withheld>(json!("too_large"));
        let repo = json!({"common_dir":"/git","base_root_commits":["a".repeat(40)]});
        golden::<CockpitRepositoryIdentity>(repo.clone());
        let project = json!({
            "name":shown(json!("Project")), "state":"REGISTERED", "blocked_reason":"fixed",
            "root":shown(json!("/source")), "worktree_root":shown(json!("/worktree")),
            "base_branch":shown(json!("main")), "repository":shown(repo), "updated_at":9,
        });
        golden::<CockpitProjectFields>(project.clone());
        let row = |fields| json!({"id":id,"version":version,"body":shown(fields)});
        let project_row = row(project);
        golden::<CockpitProjectRow>(project_row.clone());
        golden::<ControlResponse>(json!({
            "outcome":"cockpit_project_page","epoch":epoch,"rows":[project_row],"invalid_rows":1,"next":cursor,
        }));

        let status = json!({"status":"waiting_for_human","reason":"goal_waiting_human"});
        golden::<CockpitState>(status.clone());
        golden::<CockpitStatus>(json!("waiting_for_human"));
        golden::<CockpitStateReason>(json!("goal_waiting_human"));
        let goal = json!({
            "title":shown(json!("Goal")),"state":"WAITING_HUMAN","accepted":true,"pipeline":true,
            "status":status,"updated_at":9,
        });
        golden::<CockpitGoalFields>(goal.clone());
        let goal_row = row(goal);
        golden::<CockpitGoalRow>(goal_row.clone());
        golden::<ControlResponse>(json!({
            "outcome":"cockpit_goal_page","project":id,"epoch":epoch,"rows":[goal_row],"invalid_rows":0,"next":null
        }));
        let header = json!({"readable":{"state":"WAITING_HUMAN","accepted":true,"pipeline":true,"status":status}});
        golden::<CockpitGoalHeader>(header.clone());
        golden::<CockpitGoalHeader>(json!({"unreadable":{"reason":"too_large"}}));
        assert!(
            serde_json::from_value::<CockpitGoalHeader>(
                json!({"unreadable":{"reason":"invalid","extra":1}})
            )
            .is_err()
        );

        let step = json!({"pipeline_step":{"kind":"implement","state":"planned"}});
        golden::<CockpitPhase>(step.clone());
        golden::<CockpitPhase>(json!({"stored":{"name":"implement"}}));
        assert!(
            serde_json::from_value::<CockpitPhase>(
                json!({"stored":{"name":"implement","extra":1}})
            )
            .is_err()
        );
        for name in [
            "prepare",
            "implement",
            "test",
            "review",
            "confirm",
            "fix",
            "release",
        ] {
            golden::<CockpitPipelineStep>(json!(name));
        }
        for state in [
            "planned",
            "launching",
            "running",
            "exited",
            "committed",
            "adopted",
            "rejected",
            "limited",
            "interrupted",
            "unknown",
            "held",
            "abandoned",
        ] {
            golden::<CockpitPipelineStepState>(json!(state));
        }
        for source in ["pipeline_run", "task_record"] {
            golden::<CockpitLocationSource>(json!(source));
        }
        let task = json!({
            "stored_state":"WAITING_APPROVAL", "status":{"status":"waiting_for_human","reason":"pipeline_held"},
            "phase":shown(step),"title":shown(json!("Task")), "issue":6, "worktree":shown(json!("/worktree/task")),
            "branch":shown(json!("topic")),"location_source":"pipeline_run","updated_at":9,
        });
        golden::<CockpitTaskFields>(task.clone());
        let task_row = row(task);
        golden::<CockpitTaskRow>(task_row.clone());
        golden::<ControlResponse>(json!({
            "outcome":"cockpit_task_page","project":id,"goal":id,"epoch":epoch,"goal_version":version,
            "header":header,"rows":[task_row],"invalid_rows":0,"next":task_cursor,
        }));
        for reason in ["read_scope_changed", "read_key_unrepresentable"] {
            golden::<UnavailableReason>(json!(reason));
            golden::<ControlResponse>(
                json!({"outcome":"unavailable","request_id":id,"reason":reason}),
            );
        }
    }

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

    fn actions(project: ProjectId, goal: GoalId, maximum: usize) -> [ControlAction; 3] {
        [
            ControlAction::CockpitProjects {
                after: None,
                maximum,
            },
            ControlAction::CockpitGoals {
                project,
                after: None,
                maximum,
            },
            ControlAction::CockpitTasks {
                project,
                goal,
                after: None,
                maximum,
            },
        ]
    }

    // T-A-ROUTE mutation: remove any arm from handle_read.
    #[tokio::test]
    async fn t_a_route_all_actions_answer_through_the_read_handler() {
        let f = fixture();
        let goal = f.create(plan()).await;
        let ingress = HumanIngress::from_connection(&f.runtime, &f.socket).unwrap();
        for (action, outcome) in actions(f.project.id, goal, 1).into_iter().zip([
            "cockpit_project_page",
            "cockpit_goal_page",
            "cockpit_task_page",
        ]) {
            let request = f.request(action);
            let direct = f.runtime.handle_read(&ingress, &request).unwrap().unwrap();
            let control = f.runtime.handle_control(&f.socket, request).await.unwrap();
            let direct = serde_json::to_value(direct).unwrap();
            assert_eq!(direct["outcome"], outcome);
            assert_eq!(serde_json::to_value(control).unwrap(), direct);
        }
    }

    // T-A-PURE / T-A-NORECONCILE mutations: reconcile the deleted project
    // or recompute its repository identity on CockpitProjects.
    #[tokio::test]
    async fn t_a_pure_and_noreconcile_success_and_refusal_preserve_state() {
        let mut f = fixture();
        let goal = f.create(plan()).await;
        let identity = CockpitRepositoryIdentity {
            common_dir: f.project.root.join(".git"),
            base_root_commits: vec!["a".repeat(40)],
        };
        f.project.repository_identity =
            serde_json::to_string(&(&identity.common_dir, &identity.base_root_commits)).unwrap();
        let db = crate::state::current_test_writer(&f.state_path()).unwrap();
        db.execute(
            "UPDATE projects SET body=?1 WHERE id=?2",
            rusqlite::params![
                serde_json::to_string(&f.project).unwrap(),
                f.project.id.to_string()
            ],
        )
        .unwrap();
        std::fs::remove_dir(&f.project.root).unwrap();
        let project = f.project.id;
        // Two more Goals whose Tasks are refused: one key over its size, and
        // one Task more than the inventory bound.
        let long_key = GoalId(uuid::Uuid::from_u128(u128::MAX));
        let too_many = GoalId(uuid::Uuid::from_u128(u128::MAX - 1));
        for goal in [long_key, too_many] {
            db.execute(
                "INSERT INTO goals VALUES(?1,?2,1,'{}')",
                rusqlite::params![goal.to_string(), project.to_string()],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO tasks VALUES(?1,?2,?3,NULL,1,'{}')",
            rusqlite::params![
                "z".repeat(crate::cockpit::limits::COCKPIT_KEY_BYTES + 1),
                project.to_string(),
                long_key.to_string()
            ],
        )
        .unwrap();
        db.execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<?3)
             INSERT INTO tasks SELECT printf('inventory-%08d',x),?1,?2,NULL,1,'{}' FROM n",
            rusqlite::params![
                project.to_string(),
                too_many.to_string(),
                crate::cockpit::limits::COCKPIT_GOAL_TASKS as i64 + 1
            ],
        )
        .unwrap();
        // Two raw Project keys sort after every UUID key: a representable
        // one, `y`, and one over the key size. The first Projects page reads
        // only UUID keys (its lookahead is a UUID-keyed Project added here);
        // `y` is a valid cursor, and the page after it reaches the long key,
        // which the Projects refusal below expects.
        let before_long = "y";
        let long_project = "z".repeat(crate::cockpit::limits::COCKPIT_KEY_BYTES + 1);
        for (key, root) in [
            (before_long, "/cockpit-pure-representable"),
            (long_project.as_str(), "/cockpit-pure-long"),
        ] {
            db.execute(
                "INSERT INTO projects VALUES(?1,?2,1,'{}')",
                rusqlite::params![key, root],
            )
            .unwrap();
        }
        // A Project of its own whose only Goal key is over its size, so the
        // Goals reader refuses it typed. Its UUID key sorts after the
        // stored Project and before the raw keys above.
        let goal_key_project = ProjectId(uuid::Uuid::from_u128(u128::MAX - 2));
        db.execute(
            "INSERT INTO projects VALUES(?1,?2,1,'{}')",
            rusqlite::params![goal_key_project.to_string(), "/cockpit-pure-goal-key"],
        )
        .unwrap();
        db.execute(
            "INSERT INTO goals VALUES(?1,?2,1,'{}')",
            rusqlite::params![
                "z".repeat(crate::cockpit::limits::COCKPIT_KEY_BYTES + 1),
                goal_key_project.to_string()
            ],
        )
        .unwrap();
        let epoch = f.owner.epoch();
        let baseline = f.store().lock().unwrap().cockpit_test_fingerprint();
        let ingress = HumanIngress::from_connection(&f.runtime, &f.socket).unwrap();
        let missing = CockpitKey::try_from(String::from("missing")).unwrap();
        let refusals = [
            ControlAction::CockpitProjects {
                after: Some(CockpitCursor {
                    epoch,
                    after: missing.clone(),
                }),
                maximum: 1,
            },
            ControlAction::CockpitGoals {
                project,
                after: Some(CockpitCursor {
                    epoch,
                    after: missing.clone(),
                }),
                maximum: 1,
            },
            ControlAction::CockpitTasks {
                project,
                goal,
                after: Some(CockpitTaskCursor {
                    epoch: epoch + 1,
                    goal_version: 1,
                    after: missing,
                }),
                maximum: 1,
            },
        ];
        let refusals = refusals.map(|action| (action, None)).into_iter().chain([
            (
                ControlAction::CockpitProjects {
                    after: Some(CockpitCursor {
                        epoch,
                        after: CockpitKey::try_from(String::from(before_long)).unwrap(),
                    }),
                    maximum: 1,
                },
                Some(UnavailableReason::ReadKeyUnrepresentable),
            ),
            (
                ControlAction::CockpitGoals {
                    project: goal_key_project,
                    after: None,
                    maximum: crate::cockpit::limits::COCKPIT_PAGE_MAXIMUM,
                },
                Some(UnavailableReason::ReadKeyUnrepresentable),
            ),
            (
                ControlAction::CockpitTasks {
                    project,
                    goal: long_key,
                    after: None,
                    maximum: 1,
                },
                Some(UnavailableReason::ReadKeyUnrepresentable),
            ),
            (
                ControlAction::CockpitTasks {
                    project,
                    goal: too_many,
                    after: None,
                    maximum: 1,
                },
                Some(UnavailableReason::ReadProjectionTooLarge),
            ),
        ]);
        let refusals = refusals.collect::<Vec<_>>();
        // Unknown scopes are refused untyped (`Rejected` at the service).
        let unknown = ProjectId(uuid::Uuid::from_u128(7));
        let errors = actions(unknown, goal, 1)
            .into_iter()
            .skip(1)
            .chain([ControlAction::CockpitTasks {
                project,
                goal: GoalId(uuid::Uuid::from_u128(7)),
                after: None,
                maximum: 1,
            }])
            .chain(actions(project, goal, 0))
            .chain(actions(project, goal, COCKPIT_PAGE_MAXIMUM + 1))
            .collect::<Vec<_>>();
        // Sol 11 mutation: write on one refusal path only. Each refusal is
        // checked against the fingerprint on its own, then repeated.
        for (action, reason) in &refusals {
            let response = f
                .runtime
                .handle_read(&ingress, &f.request(action.clone()))
                .unwrap()
                .unwrap();
            if let Some(expected) = reason {
                assert!(matches!(
                    response,
                    ControlResponse::Unavailable { reason, .. } if reason == *expected
                ));
            }
            assert_eq!(
                f.store().lock().unwrap().cockpit_test_fingerprint(),
                baseline
            );
        }
        for action in &errors {
            assert!(
                f.runtime
                    .handle_read(&ingress, &f.request(action.clone()))
                    .is_err()
            );
            assert_eq!(
                f.store().lock().unwrap().cockpit_test_fingerprint(),
                baseline
            );
        }
        for _ in 0..100 {
            for action in actions(project, goal, 1) {
                let response = f
                    .runtime
                    .handle_read(&ingress, &f.request(action))
                    .unwrap()
                    .unwrap();
                match response {
                    ControlResponse::CockpitProjectPage { rows, .. } => {
                        let Shown::Value { value: fields } = &rows[0].body else {
                            panic!("stored Project");
                        };
                        assert_eq!(fields.state, ProjectState::Registered);
                        assert_eq!(
                            fields.repository,
                            Shown::Value {
                                value: identity.clone()
                            }
                        );
                    }
                    ControlResponse::CockpitGoalPage { .. }
                    | ControlResponse::CockpitTaskPage { .. } => {}
                    response => panic!("unexpected refusal {response:?}"),
                }
            }
            for (action, expected) in refusals.clone() {
                let response = f
                    .runtime
                    .handle_read(&ingress, &f.request(action))
                    .unwrap()
                    .unwrap();
                let ControlResponse::Unavailable { reason, .. } = response else {
                    panic!("expected a typed refusal, got {response:?}");
                };
                assert!(expected.map_or(
                    matches!(
                        reason,
                        UnavailableReason::ReadScopeChanged | UnavailableReason::ReadCursorInvalid
                    ),
                    |expected| reason == expected
                ));
            }
            for action in errors.clone() {
                assert!(f.runtime.handle_read(&ingress, &f.request(action)).is_err());
            }
        }
        assert_eq!(
            f.store().lock().unwrap().cockpit_test_fingerprint(),
            baseline
        );
        // ProjectList decodes every stored Project, so the raw rows are
        // removed first; the list must then still write (its reconcile).
        let goal_key_project = goal_key_project.to_string();
        db.execute(
            "DELETE FROM goals WHERE project_id=?1",
            [goal_key_project.as_str()],
        )
        .unwrap();
        for key in [
            before_long,
            long_project.as_str(),
            goal_key_project.as_str(),
        ] {
            db.execute("DELETE FROM projects WHERE id=?1", [key])
                .unwrap();
        }
        let baseline = f.store().lock().unwrap().cockpit_test_fingerprint();
        let response = f
            .runtime
            .handle_control(
                &f.socket,
                f.request(ControlAction::ProjectList { all: true }),
            )
            .await
            .unwrap();
        assert!(matches!(response, ControlResponse::ProjectRows { ref rows }
            if rows[0].project.state == ProjectState::Blocked));
        assert_ne!(
            f.store().lock().unwrap().cockpit_test_fingerprint(),
            baseline
        );
    }

    // T-A-COMPAT mutation: route an existing reader through the cockpit projection.
    #[tokio::test]
    async fn t_a_compat_old_reads_keep_their_shapes_and_results() {
        let f = fixture();
        let project = f.project.id;
        let goal = f.create(plan()).await;
        let task = f
            .store()
            .lock()
            .unwrap()
            .goal(goal)
            .unwrap()
            .unwrap()
            .dag
            .nodes[0];
        let scope = Scope::task(project, goal, task);
        for (action, outcome) in [
            (
                ControlAction::ProjectGoals {
                    project,
                    after: None,
                    maximum: 1,
                },
                "project_goal_page",
            ),
            (
                ControlAction::GoalTasks {
                    project,
                    goal,
                    after: None,
                    maximum: 1,
                    view: None,
                },
                "goal_task_page",
            ),
            (
                ControlAction::TaskSessions {
                    scope: scope.clone(),
                    after: None,
                    maximum: 1,
                },
                "task_session_page",
            ),
            (
                ControlAction::Events {
                    scope,
                    after: None,
                    maximum: 1,
                },
                "event_page",
            ),
        ] {
            let request = f.request(action);
            let before = f
                .runtime
                .handle_control(&f.socket, request.clone())
                .await
                .unwrap();
            for action in actions(project, goal, 1) {
                f.runtime
                    .handle_control(&f.socket, f.request(action))
                    .await
                    .unwrap();
            }
            let after = f.runtime.handle_control(&f.socket, request).await.unwrap();
            let before = serde_json::to_value(before).unwrap();
            assert_eq!(before["outcome"], outcome);
            assert_eq!(serde_json::to_value(after).unwrap(), before);
        }
    }

    // T-A-PIPE mutation: elide an unresolved Task under a terminal Goal.
    #[tokio::test]
    async fn t_a_pipe_cancelled_goal_keeps_unresolved_task() {
        use crate::runtime::control::GoalControl;
        let f = fixture();
        let goal = f.create(plan()).await;
        let project = f.project.id;
        let before = f.store().lock().unwrap().goal(goal).unwrap().unwrap();
        let response = f
            .runtime
            .handle_control(
                &f.socket,
                f.request(ControlAction::SetGoalLifecycle {
                    project,
                    goal,
                    expected_goal: before.version,
                    target: GoalControl::Cancel,
                    reason: "fixture".into(),
                }),
            )
            .await
            .unwrap();
        assert!(matches!(
            response,
            ControlResponse::GoalLifecycleChanged {
                state: GoalState::Cancelled,
                ..
            }
        ));
        let ControlResponse::CockpitTaskPage { header, rows, .. } = f
            .runtime
            .handle_control(
                &f.socket,
                f.request(ControlAction::CockpitTasks {
                    project,
                    goal,
                    after: None,
                    maximum: 1,
                }),
            )
            .await
            .unwrap()
        else {
            panic!("Tasks under a cancelled Goal");
        };
        assert!(matches!(
            header,
            CockpitGoalHeader::Readable {
                state: GoalState::Cancelled,
                status: CockpitState {
                    status: CockpitStatus::Stopped,
                    reason: CockpitStateReason::GoalCancelled
                },
                ..
            }
        ));
        assert_eq!(rows[0].id, before.dag.nodes[0]);
        let Shown::Value { value: fields } = &rows[0].body else {
            panic!("unresolved Task exists");
        };
        assert_eq!(
            fields.status,
            CockpitState {
                status: CockpitStatus::Unknown,
                reason: CockpitStateReason::GoalNotRunning
            }
        );
    }
}
