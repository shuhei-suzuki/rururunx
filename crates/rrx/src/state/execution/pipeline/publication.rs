//! Storage and evidence for publishing a completed Goal as a pull request.
use super::*;
use crate::runtime::control::PipelineGoalCompletion;

pub(in crate::state) fn install_schema(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(include_str!("publication.sql"))?;
    Ok(())
}

pub(in crate::state) fn install_dispatch_schema(
    tx: &Transaction<'_>,
    from: i64,
    to: i64,
) -> Result<()> {
    let schema = include_str!("pr_dispatch.sql");
    if (from + 1..=to).contains(&crate::state::PIPELINE_PR_DISPATCH_VERSION) {
        tx.execute_batch(schema)?;
    }
    if (from + 1..=to).contains(&crate::state::PIPELINE_BRANCH_DISPATCH_VERSION) {
        tx.execute_batch(&schema.replace("pipeline_pr_dispatches", "pipeline_branch_dispatches"))?;
    }
    if (from + 1..=to).contains(&crate::state::PIPELINE_ISSUE_DISPATCH_VERSION) {
        tx.execute_batch(include_str!("issue_dispatch.sql"))?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum DispatchOperation {
    PushBranch,
    CreateDraft,
}

impl DispatchOperation {
    pub(crate) fn table(self) -> &'static str {
        match self {
            Self::PushBranch => "pipeline_branch_dispatches",
            Self::CreateDraft => "pipeline_pr_dispatches",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PrDispatch {
    pub(crate) repository_id: String,
    pub(crate) attempt_id: uuid::Uuid,
}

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
        let approval = &release.body["approval"];
        ensure!(
            journal.state == "done"
                && release.kind == "release"
                && release.seq > 1
                && matches!(release.state.as_str(), "adopted" | "abandoned")
                && approval["seq"].as_u64() == Some(u64::from(release.seq - 1))
                && approval["round"].as_u64() == Some(u64::from(run.round))
                && approval["head_commit"].as_str() == Some(run.head_commit.as_str()),
            "pipeline Task release approval missing or changed"
        );
        // The release writer verifies the full round before it records approval.
        // Rebind that receipt to its adopted decision without rescanning every Task scope for each run.
        let attempt = approval["attempt"]
            .as_u64()
            .context("release approval attempt missing")?;
        let decision = read_step(tx, task_run_id, release.seq - 1, u32::try_from(attempt)?)?;
        ensure!(
            decision.state == "adopted"
                && matches!(decision.kind.as_str(), "review" | "confirm")
                && decision.round == run.round
                && decision.step_base == run.head_commit,
            "pipeline release decision changed"
        );
        certifying_exit(&decision)?;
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
