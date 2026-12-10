//! Bounded, read-only control projection. No raw pipeline body reaches clients.
use super::*;
use crate::runtime::control::{
    PipelineGoalCompletion, PipelineGoalStatus, PipelineRunStatus, PipelineServiceState,
    PipelineWaitStatus, UnavailableReason,
};
use std::collections::BTreeMap;

pub(in crate::state) fn is_pipeline_goal(
    tx: &Transaction<'_>,
    project: ProjectId,
    goal: GoalId,
) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM goal_execution_profiles WHERE goal_id=?1 AND project_id=?2)",
        params![goal.to_string(), project.to_string()],
        |row| row.get(0),
    )?)
}

/// Called only inside the authenticated GoalStatus transaction after scope validation.
pub(in crate::state) fn goal_status(
    tx: &Transaction<'_>,
    project: ProjectId,
    goal: GoalId,
) -> Result<Option<PipelineGoalStatus>> {
    if !is_pipeline_goal(tx, project, goal)? {
        return Ok(None);
    }
    let mut query = tx.prepare(
        "SELECT state,count(*) FROM pipeline_runs WHERE goal_id=?1 AND project_id=?2 GROUP BY state",
    )?;
    let counts = query
        .query_map(params![goal.to_string(), project.to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    ensure!(
        counts.keys().all(|state| matches!(
            state.as_str(),
            "running" | "held" | "completed" | "abandoned"
        )),
        "pipeline status contains invalid run state"
    );
    let pending_cleanup = tx.query_row(
        "SELECT count(*) FROM pipeline_test_cleanup WHERE state='pending' AND run_id IN (SELECT id FROM pipeline_runs WHERE goal_id=?1 AND project_id=?2)",
        params![goal.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    Ok(Some(PipelineGoalStatus {
        mode: crate::config::ExecutionMode::CliPipeline,
        goal_ref: format!("refs/heads/rrx/goal/{goal}"),
        journal_head: None,
        completion: None,
        runs: counts,
        pending_cleanup,
        provider_wait: provider_wait(tx)?,
        goal_check: None,
    }))
}

/// Attach journal facts without observing or changing a Git ref.
pub(in crate::state) fn enrich_goal_status(
    tx: &Transaction<'_>,
    goal: &Goal,
    epoch: u64,
    status: &mut PipelineGoalStatus,
) -> Result<()> {
    let history = schedule::ClaimHistory::read(tx, goal)?;
    if let Some(head) = history.goal_head() {
        ensure!(valid_oid(head), "invalid pipeline journal head");
        status.journal_head = Some(head.into());
    }
    status.goal_check = run_status(tx, goal, None, epoch)?;
    let completion = tx
        .query_row(
            "SELECT goal_branch_head,runs_sha256,completed_epoch FROM pipeline_goal_completions
          WHERE goal_id=?1 AND project_id=?2",
            params![goal.id.to_string(), goal.project_id.to_string()],
            |row| {
                Ok(PipelineGoalCompletion {
                    head: row.get(0)?,
                    runs_sha256: row.get(1)?,
                    epoch: row.get(2)?,
                })
            },
        )
        .optional()?;
    if let Some(receipt) = &completion {
        ensure!(
            goal.state == GoalState::Completed
                && status.journal_head.as_deref() == Some(receipt.head.as_str())
                && status
                    .goal_check
                    .as_ref()
                    .is_some_and(|run| run.state == "completed" && run.head == receipt.head)
                && receipt.runs_sha256.len() == 64
                && valid_oid(&receipt.runs_sha256)
                && (1..=epoch).contains(&receipt.epoch),
            "invalid pipeline completion receipt"
        );
    }
    status.completion = completion;
    Ok(())
}

/// Reads the exact run tail and wait version inside the caller's authenticated read snapshot.
pub(in crate::state) fn run_status(
    tx: &Transaction<'_>,
    goal: &Goal,
    task: Option<TaskId>,
    epoch: u64,
) -> Result<Option<PipelineRunStatus>> {
    let status = tx.query_row(
        "SELECT r.id,r.version,r.kind,r.state,r.round,r.head_commit,s.seq,s.attempt,s.version,s.kind,s.state,
                r.state='held' AND s.state IN ('unknown','held','rejected') AND r.owner_epoch=?4 AND s.owner_epoch=?4,
                COALESCE(json_extract(s.body,'$.exit.wire')='unmapped',0),
                (SELECT version FROM pipeline_limit_wait WHERE singleton=1)
           FROM pipeline_runs r
           JOIN pipeline_steps s ON s.rowid=(SELECT latest.rowid FROM pipeline_steps latest
                WHERE latest.run_id=r.id ORDER BY latest.seq DESC,latest.attempt DESC LIMIT 1)
          WHERE r.goal_id=?1 AND r.project_id=?2 AND r.task_id IS ?3 AND r.kind=?5",
        params![goal.id.to_string(), goal.project_id.to_string(), task.map(|id| id.to_string()), epoch,
                if task.is_some() { "task" } else { "goal" }],
        |r| Ok(PipelineRunStatus {
            cursor: PipelineCursor { run_id: r.get(0)?, run_version: r.get(1)?, seq: r.get(6)?,
                attempt: r.get(7)?, step_version: r.get(8)?, wait_version: r.get(13)? },
            kind: r.get(2)?, state: r.get(3)?, round: r.get(4)?, head: r.get(5)?,
            step_kind: r.get(9)?, step_state: r.get(10)?, recovery_target: r.get(11)?, wire_unmapped: r.get(12)?,
        }),
    ).optional()?;
    if let Some(status) = &status {
        ensure!(
            valid_pipeline_run_id(&status.cursor.run_id)
                && valid_oid(&status.head)
                && matches!(
                    status.state.as_str(),
                    "running" | "held" | "abandoned" | "completed"
                )
                && matches!(
                    status.step_kind.as_str(),
                    "prepare" | "implement" | "fix" | "test" | "review" | "confirm" | "release"
                )
                && matches!(
                    status.step_state.as_str(),
                    "planned"
                        | "launching"
                        | "running"
                        | "exited"
                        | "committed"
                        | "adopted"
                        | "interrupted"
                        | "limited"
                        | "unknown"
                        | "held"
                        | "rejected"
                        | "abandoned"
                ),
            "invalid pipeline run projection"
        );
    }
    Ok(status)
}

pub(in crate::state) fn provider_wait(tx: &Transaction<'_>) -> Result<Option<PipelineWaitStatus>> {
    // Provider capacity is daemon-global. The projection contains only wait metadata.
    let wait = tx
        .query_row(
            "SELECT state,version,not_before,backoff_ms FROM pipeline_limit_wait WHERE singleton=1 AND state<>'clear'",
            [],
            |row| Ok(PipelineWaitStatus {
                state: row.get(0)?,
                version: row.get(1)?,
                not_before: row.get(2)?,
                backoff_ms: row.get(3)?,
            }),
        )
        .optional()?;
    ensure!(
        wait.as_ref()
            .is_none_or(|wait| matches!(wait.state.as_str(), "waiting" | "probing")),
        "pipeline status contains invalid wait state"
    );
    Ok(wait)
}

/// Call after validating the accepted Goal and its Task inventory in this transaction.
pub(in crate::state) fn task_states(
    tx: &Transaction<'_>,
    goal: &Goal,
    provider_wait: bool,
) -> Result<BTreeMap<TaskId, TaskState>> {
    let mut occupied = None;
    let mut query = tx.prepare(
        "SELECT r.task_id,r.state,s.kind,s.state
           FROM pipeline_runs r
           JOIN tasks t ON t.id=r.task_id AND t.goal_id=r.goal_id AND t.project_id=r.project_id
           LEFT JOIN pipeline_steps s ON s.rowid=(
                SELECT latest.rowid FROM pipeline_steps latest
                 WHERE latest.run_id=r.id ORDER BY latest.seq DESC,latest.attempt DESC LIMIT 1
           )
          WHERE r.goal_id=?1 AND r.project_id=?2 AND r.kind='task'",
    )?;
    let mut rows = query.query(params![goal.id.to_string(), goal.project_id.to_string()])?;
    let mut states = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let task = row.get::<_, String>(0)?.parse::<TaskId>()?;
        let run_state: String = row.get(1)?;
        let kind: Option<String> = row.get(2)?;
        let step_state: Option<String> = row.get(3)?;
        let state = match run_state.as_str() {
            "held" => TaskState::WaitingHuman,
            "completed" => TaskState::Completed,
            "abandoned" => TaskState::Cancelled,
            "running" => {
                let kind = kind.as_deref().context("pipeline Task step missing")?;
                let planned = step_state.as_deref() == Some("planned");
                let stage = match kind {
                    "prepare" | "implement" => TaskState::Implementing,
                    "test" => TaskState::Testing,
                    "review" | "confirm" => TaskState::Reviewing,
                    "fix" => TaskState::Fixing,
                    "release" => TaskState::ReadyForPr,
                    _ => bail!("pipeline Task step kind invalid"),
                };
                if planned
                    && provider_wait
                    && matches!(kind, "implement" | "review" | "confirm" | "fix")
                {
                    TaskState::WaitingQuota
                } else if planned && !matches!(kind, "prepare" | "release") {
                    let busy = match occupied {
                        Some(busy) => busy,
                        None => *occupied.insert(process_slot_occupied(tx)?),
                    };
                    if busy {
                        TaskState::WaitingCapacity
                    } else {
                        stage
                    }
                } else {
                    stage
                }
            }
            _ => bail!("pipeline Task run state invalid"),
        };
        ensure!(
            states.insert(task, state).is_none(),
            "duplicate pipeline Task run"
        );
    }
    Ok(states)
}

pub(in crate::state) fn goal_attention(
    tx: &Transaction<'_>,
    goal: &Goal,
    project_state: ProjectState,
    status: &PipelineGoalStatus,
    service: PipelineServiceState,
) -> Result<UnavailableReason> {
    if matches!(service, PipelineServiceState::ModeMismatch) {
        return Ok(UnavailableReason::ExecutionModeMismatch);
    }
    if status.runs.contains_key("held") {
        return Ok(UnavailableReason::PipelineHeld);
    }
    if goal.state != GoalState::Running {
        return Ok(UnavailableReason::PipelineContinuationUnavailable);
    }
    if project_state != ProjectState::Registered {
        return Ok(UnavailableReason::PipelineProjectInactive);
    }
    if matches!(service, PipelineServiceState::Unqualified) {
        return Ok(UnavailableReason::PipelineUnqualified);
    }
    if matches!(service, PipelineServiceState::Unmapped) {
        return Ok(UnavailableReason::PipelineWireProfileUnmapped);
    }
    if status.provider_wait.is_some() {
        let blocked: bool = tx.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM pipeline_runs r JOIN pipeline_steps s ON s.run_id=r.id
                WHERE r.goal_id=?1 AND r.project_id=?2 AND r.state='running'
                  AND s.state='planned' AND s.kind IN ('implement','fix','review','confirm')
                  AND (s.seq,s.attempt) = (
                    SELECT latest.seq,latest.attempt FROM pipeline_steps latest
                    WHERE latest.run_id=r.id ORDER BY latest.seq DESC,latest.attempt DESC LIMIT 1
                  )
            )",
            params![goal.id.to_string(), goal.project_id.to_string()],
            |row| row.get(0),
        )?;
        if blocked {
            return Ok(UnavailableReason::PipelineProviderWait);
        }
    }
    Ok(if matches!(service, PipelineServiceState::Active) {
        UnavailableReason::PipelineActive
    } else {
        UnavailableReason::PipelineContinuationUnavailable
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Latest attempts determine effective state within the requested Goal and Project.
    #[test]
    fn task_states_scope_latest_attempt_and_waits() {
        use TaskState::*;
        let mut connection = Connection::open_in_memory().unwrap();
        let tx = connection.transaction().unwrap();
        tx.execute_batch(
            "CREATE TABLE tasks(id TEXT,goal_id TEXT,project_id TEXT);
             CREATE TABLE pipeline_runs(id TEXT,task_id TEXT,goal_id TEXT,project_id TEXT,kind TEXT,state TEXT);
             CREATE TABLE pipeline_steps(run_id TEXT,seq INTEGER,attempt INTEGER,state TEXT,kind TEXT,body TEXT);
             INSERT INTO pipeline_steps VALUES('own',1,1,'adopted','prepare','{}'),
                 ('own',2,1,'limited','implement','{}'), ('own',2,2,'planned','implement','{}'),
                 ('sibling',1,1,'held','review','{\"death_confirmed\":false}');",
        ).unwrap();
        let goal = Goal::new(ProjectId::new(), "goal".into(), vec![]);
        let own = TaskId::new();
        for (id, task, goal_id, project, state) in [
            ("own", own, goal.id, goal.project_id, "running"),
            (
                "sibling",
                TaskId::new(),
                GoalId::new(),
                goal.project_id,
                "held",
            ),
            ("foreign", TaskId::new(), goal.id, ProjectId::new(), "held"),
        ] {
            tx.execute(
                "INSERT INTO tasks VALUES(?1,?2,?3)",
                params![task.to_string(), goal_id.to_string(), project.to_string()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO pipeline_runs VALUES(?1,?2,?3,?4,'task',?5)",
                params![
                    id,
                    task.to_string(),
                    goal_id.to_string(),
                    project.to_string(),
                    state
                ],
            )
            .unwrap();
        }
        let wrong_binding = TaskId::new().to_string();
        tx.execute(
            "INSERT INTO tasks VALUES(?1,?2,?3)",
            params![
                wrong_binding,
                GoalId::new().to_string(),
                goal.project_id.to_string()
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO pipeline_runs VALUES('wrong-binding',?1,?2,?3,'task','held')",
            params![
                wrong_binding,
                goal.id.to_string(),
                goal.project_id.to_string()
            ],
        )
        .unwrap();
        let before = tx.total_changes();
        let read = |waiting| task_states(&tx, &goal, waiting).unwrap();
        assert_eq!(read(true), BTreeMap::from([(own, WaitingQuota)]));
        assert_eq!(read(false), BTreeMap::from([(own, WaitingCapacity)]));
        assert_eq!(tx.total_changes(), before);

        for (kind, expected) in [
            ("prepare", Implementing),
            ("release", ReadyForPr),
            ("test", WaitingCapacity),
        ] {
            tx.execute(
                "UPDATE pipeline_steps SET kind=?1 WHERE run_id='own' AND seq=2 AND attempt=2",
                [kind],
            )
            .unwrap();
            assert_eq!(read(true), BTreeMap::from([(own, expected)]));
        }

        tx.execute(
            "UPDATE pipeline_steps SET kind='implement',state='running' WHERE run_id='own' AND seq=2 AND attempt=2",
            [],
        )
        .unwrap();
        assert_eq!(read(true), BTreeMap::from([(own, Implementing)]));
        tx.execute(
            "UPDATE pipeline_steps SET state='planned' WHERE run_id='own' AND seq=2 AND attempt=2",
            [],
        )
        .unwrap();

        tx.execute(
            "UPDATE pipeline_steps SET body='{\"death_confirmed\":true}' WHERE run_id='sibling'",
            [],
        )
        .unwrap();
        for (kind, expected) in [
            ("prepare", Implementing),
            ("implement", Implementing),
            ("test", Testing),
            ("review", Reviewing),
            ("confirm", Reviewing),
            ("fix", Fixing),
            ("release", ReadyForPr),
        ] {
            tx.execute(
                "UPDATE pipeline_steps SET kind=?1 WHERE run_id='own' AND seq=2 AND attempt=2",
                [kind],
            )
            .unwrap();
            assert_eq!(read(false), BTreeMap::from([(own, expected)]));
        }
        for (state, expected) in [
            ("held", WaitingHuman),
            ("completed", Completed),
            ("abandoned", Cancelled),
        ] {
            tx.execute("UPDATE pipeline_runs SET state=?1 WHERE id='own'", [state])
                .unwrap();
            assert_eq!(read(true), BTreeMap::from([(own, expected)]));
        }
    }

    /// A global wait only blocks a running Goal with its own latest planned Agent step.
    #[test]
    fn provider_wait_attention_is_scoped_to_latest_agent_step() {
        use UnavailableReason::*;
        let mut connection = Connection::open_in_memory().unwrap();
        let tx = connection.transaction().unwrap();
        tx.execute_batch(
            "CREATE TABLE goal_execution_profiles(goal_id TEXT,project_id TEXT);
             CREATE TABLE pipeline_runs(id TEXT,goal_id TEXT,project_id TEXT,state TEXT);
             CREATE TABLE pipeline_steps(run_id TEXT,seq INTEGER,attempt INTEGER,state TEXT,kind TEXT);
             CREATE TABLE pipeline_test_cleanup(run_id TEXT,state TEXT);
             CREATE TABLE pipeline_limit_wait(singleton INTEGER,state TEXT,version INTEGER,not_before INTEGER,backoff_ms INTEGER);
             INSERT INTO pipeline_limit_wait VALUES(1,'probing',3,100,120000);
             INSERT INTO pipeline_steps VALUES('foreign',1,1,'planned','review'),
                                              ('sibling',1,1,'planned','review');",
        ).unwrap();
        let mut goal = Goal::new(ProjectId::new(), "goal".into(), vec![]);
        goal.state = GoalState::Running;
        let goal_id = goal.id.to_string();
        let project_id = goal.project_id.to_string();
        tx.execute(
            "INSERT INTO goal_execution_profiles VALUES(?1,?2)",
            params![goal_id, project_id],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO pipeline_runs VALUES('foreign',?1,?2,'running')",
            params![goal_id, ProjectId::new().to_string()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO pipeline_runs VALUES('sibling',?1,?2,'running')",
            params![GoalId::new().to_string(), project_id],
        )
        .unwrap();
        let read_service = |goal: &Goal, service| {
            let status = goal_status(&tx, goal.project_id, goal.id).unwrap().unwrap();
            let attention =
                goal_attention(&tx, goal, ProjectState::Registered, &status, service).unwrap();
            (attention, status.provider_wait.map(|wait| wait.state))
        };
        let read = |goal: &Goal| read_service(goal, PipelineServiceState::Inactive);
        assert_eq!(
            read(&goal),
            (PipelineContinuationUnavailable, Some("probing".into()))
        );

        tx.execute(
            "INSERT INTO pipeline_runs VALUES('own',?1,?2,'running')",
            params![goal_id, project_id],
        )
        .unwrap();
        tx.execute_batch(
            "INSERT INTO pipeline_steps VALUES('own',1,1,'planned','review');
             INSERT INTO pipeline_steps VALUES('own',2,1,'planned','test');",
        )
        .unwrap();
        assert_eq!(read(&goal).0, PipelineContinuationUnavailable);
        tx.execute(
            "UPDATE pipeline_steps SET kind='implement' WHERE run_id='own' AND seq=2",
            [],
        )
        .unwrap();
        assert_eq!(read(&goal).0, PipelineProviderWait);

        goal.state = GoalState::Paused;
        assert_eq!(read(&goal).0, PipelineContinuationUnavailable);
        goal.state = GoalState::Running;
        tx.execute(
            "INSERT INTO pipeline_runs VALUES('held',?1,?2,'held')",
            params![goal_id, project_id],
        )
        .unwrap();
        assert_eq!(read(&goal).0, PipelineHeld);
        tx.execute_batch(
            "DELETE FROM pipeline_runs WHERE id='held';
                          UPDATE pipeline_limit_wait SET state='clear' WHERE singleton=1;",
        )
        .unwrap();
        assert_eq!(read(&goal), (PipelineContinuationUnavailable, None));
        assert_eq!(
            read_service(&goal, PipelineServiceState::ModeMismatch).0,
            ExecutionModeMismatch
        );
        assert_eq!(
            read_service(&goal, PipelineServiceState::Unqualified).0,
            PipelineUnqualified
        );
        assert_eq!(
            read_service(&goal, PipelineServiceState::Unmapped).0,
            PipelineWireProfileUnmapped
        );
        assert_eq!(
            read_service(&goal, PipelineServiceState::Active).0,
            PipelineActive
        );
    }

    /// A Goal sees only its own counts and the explicitly global wait metadata.
    #[test]
    fn status_scopes_rows_and_omits_raw_bodies() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(
            "CREATE TABLE goal_execution_profiles(goal_id TEXT,project_id TEXT);
             CREATE TABLE pipeline_runs(id TEXT,goal_id TEXT,project_id TEXT,state TEXT,body TEXT);
             CREATE TABLE pipeline_test_cleanup(run_id TEXT,state TEXT,path TEXT);
             CREATE TABLE pipeline_limit_wait(singleton INTEGER,state TEXT,version INTEGER,not_before INTEGER,backoff_ms INTEGER,body TEXT);",
        ).unwrap();
        let project = ProjectId::new();
        let goal = GoalId::new();
        let other_project = ProjectId::new();
        let other_goal = GoalId::new();
        connection
            .execute(
                "INSERT INTO goal_execution_profiles VALUES(?1,?2)",
                params![goal.to_string(), project.to_string()],
            )
            .unwrap();
        for (id, owner, parent, state) in [
            ("own", project, goal, "held"),
            ("other_goal", project, other_goal, "running"),
            ("other_project", other_project, goal, "running"),
        ] {
            connection
                .execute(
                    "INSERT INTO pipeline_runs VALUES(?1,?2,?3,?4,'private_body_marker')",
                    params![id, parent.to_string(), owner.to_string(), state],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO pipeline_test_cleanup VALUES(?1,'pending','private_path_marker')",
                    [id],
                )
                .unwrap();
        }
        connection.execute_batch("INSERT INTO pipeline_test_cleanup VALUES('own','done','private_path_marker');
            INSERT INTO pipeline_limit_wait VALUES(1,'waiting',3,123456,120000,'private_account_marker');").unwrap();
        let tx = connection.transaction().unwrap();
        let before = tx.total_changes();
        let status = goal_status(&tx, project, goal).unwrap().unwrap();
        assert_eq!(status.runs, BTreeMap::from([("held".into(), 1)]));
        assert_eq!(status.pending_cleanup, 1);
        let wait = status.provider_wait.as_ref().unwrap();
        assert_eq!(
            (wait.version, wait.not_before, wait.backoff_ms),
            (3, 123456, 120000)
        );
        let encoded = serde_json::to_string(&status).unwrap();
        for marker in [
            "private_body_marker",
            "private_path_marker",
            "private_account_marker",
            "other_goal",
            "other_project",
        ] {
            assert!(!encoded.contains(marker));
        }
        assert!(goal_status(&tx, other_project, goal).unwrap().is_none());
        assert!(goal_status(&tx, project, other_goal).unwrap().is_none());
        assert_eq!(tx.total_changes(), before);
    }
}
