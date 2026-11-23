//! Bounded, read-only control projection. No raw pipeline body reaches clients.
use super::*;
use crate::runtime::control::{PipelineGoalStatus, PipelineWaitStatus};
use std::collections::BTreeMap;

/// Called only inside the authenticated GoalStatus transaction after scope validation.
pub(in crate::state) fn goal_status(
    tx: &Transaction<'_>,
    project: ProjectId,
    goal: GoalId,
) -> Result<Option<PipelineGoalStatus>> {
    let accepted: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM goal_execution_profiles WHERE goal_id=?1 AND project_id=?2)",
        params![goal.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    if !accepted {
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
        "SELECT count(*) FROM pipeline_test_cleanup c JOIN pipeline_runs r ON r.id=c.run_id WHERE r.goal_id=?1 AND r.project_id=?2 AND c.state='pending'",
        params![goal.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    // Provider capacity is daemon-global by contract. Project/run identities,
    // provider bodies and account information are deliberately not projected.
    let provider_wait = tx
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
        provider_wait
            .as_ref()
            .is_none_or(|wait| matches!(wait.state.as_str(), "waiting" | "probing")),
        "pipeline status contains invalid wait state"
    );
    Ok(Some(PipelineGoalStatus {
        runs: counts,
        pending_cleanup,
        provider_wait,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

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
