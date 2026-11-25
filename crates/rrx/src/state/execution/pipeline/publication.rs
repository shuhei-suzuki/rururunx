//! Read the completed pipeline evidence required to prepare a pull request.
use super::*;
use crate::runtime::control::PipelineGoalCompletion;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PublicationEvidence {
    pub(crate) completion: PipelineGoalCompletion,
    pub(crate) tests_profile_sha256: String,
    pub(crate) goal_checks: usize,
    pub(crate) tasks: usize,
}

pub(in crate::state) fn publication_evidence(
    tx: &Transaction<'_>,
    goal: &Goal,
    epoch: u64,
) -> Result<PublicationEvidence> {
    ensure!(goal.state == GoalState::Completed, "Goal has not completed");
    let (run_id, completion) = tx
        .query_row(
            "SELECT goal_check_run,goal_branch_head,runs_sha256,completed_epoch
           FROM pipeline_goal_completions WHERE goal_id=?1 AND project_id=?2",
            params![goal.id.to_string(), goal.project_id.to_string()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    PipelineGoalCompletion {
                        head: r.get(1)?,
                        runs_sha256: r.get(2)?,
                        epoch: r.get(3)?,
                    },
                ))
            },
        )
        .context("pipeline completion receipt missing")?;
    let goal_run = read_run(tx, &run_id)?;
    let history = schedule::ClaimHistory::read(tx, goal)?;
    ensure!(
        goal_run.kind == "goal"
            && goal_run.goal_id == goal.id
            && goal_run.project_id == goal.project_id
            && goal_run.state == "completed"
            && goal_run.head_commit == completion.head
            && valid_oid(&completion.head)
            && history.goal_head() == Some(completion.head.as_str())
            && (1..=epoch).contains(&completion.epoch)
            && history.all_tasks_complete(goal),
        "pipeline Goal completion scope or head changed"
    );
    let (runs, digest) = completion_digest(tx, goal, &goal_run)?;
    ensure!(
        digest == completion.runs_sha256,
        "pipeline completion digest changed"
    );

    let profile = admitted_profile(tx, goal.id)?;
    let count = profile.proposal.commands.len();
    ensure!(
        count > 0 && goal_check_adopted_prefix(tx, &goal_run, u32::try_from(count)?, &profile)?,
        "pipeline Goal checks incomplete"
    );
    for (task_run_id, _) in runs.iter().filter(|(id, _)| id != &run_id) {
        let run = read_run(tx, task_run_id)?;
        let release = tx.query_row(
            &format!("SELECT {STEP_COLUMNS} FROM pipeline_steps WHERE run_id=?1 ORDER BY seq DESC,attempt DESC LIMIT 1"),
            [task_run_id], step_row,
        )?;
        let journal = tx.query_row(
            &format!("SELECT {JOURNAL_COLUMNS} FROM pipeline_ref_journal WHERE run_id=?1 AND kind='task_release'"),
            [task_run_id], journal_row,
        )?;
        check_release_journal(&run, &journal)?;
        ensure!(
            journal.state == "done"
                && release.kind == "release"
                && release.seq > 1
                && matches!(release.state.as_str(), "adopted" | "abandoned")
                && release.body["approval"] == rounds::release_approval(tx, &run, &release)?,
            "pipeline Task release approval missing or changed"
        );
    }
    let tests_profile_sha256 = tx.query_row(
        "SELECT tests_profile_digest FROM goal_execution_profiles WHERE goal_id=?1 AND project_id=?2",
        params![goal.id.to_string(), goal.project_id.to_string()], |r| r.get(0),
    )?;
    Ok(PublicationEvidence {
        completion,
        tests_profile_sha256,
        goal_checks: count,
        tasks: goal.dag.nodes.len(),
    })
}
