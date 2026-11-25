use super::super::*;
use super::goals::{current_goal, owner_current, scoped_tasks};
use crate::{
    runtime::control::{
        HumanIngress, PipelinePrAuthorization, PipelinePrIntent, PipelinePrPlan,
        PipelinePrPlanRefusal::*, PipelinePrPlanRequest,
    },
    state::pipeline::publication::{
        DispatchOperation, PrDispatch, PublicationEvidence, publication_evidence,
    },
};
use uuid::Uuid;

impl Store {
    pub(crate) fn pipeline_pr_source(
        &self,
        ingress: &HumanIngress,
        query: &PipelinePrPlanRequest,
    ) -> Result<(Project, PublicationEvidence)> {
        let tx = self.connection.unchecked_transaction()?;
        owner_current(&tx, ingress)?;
        let snapshot = snapshot(&tx, query, ingress.identity().1)?;
        tx.commit()?;
        Ok(snapshot)
    }

    pub(crate) fn pipeline_pr_intent(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
    ) -> Result<Option<PipelinePrIntent>> {
        approval.validate().map_err(|_| InvalidRequest)?;
        let tx = self.connection.unchecked_transaction()?;
        owner_current(&tx, ingress)?;
        let intent = existing_intent(&tx, ingress, approval)?;
        tx.commit()?;
        Ok(intent)
    }

    pub(crate) fn record_pipeline_pr_intent(
        &mut self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
        plan: &PipelinePrPlan,
    ) -> Result<PipelinePrIntent> {
        approval.validate().map_err(|_| InvalidRequest)?;
        ensure!(
            approval.source == plan.source && approval.plan_sha256 == plan.sha256()?,
            PlanChanged
        );
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner_current(&tx, ingress)?;
        if let Some(intent) = existing_intent(&tx, ingress, approval)? {
            tx.commit()?;
            return Ok(intent);
        }
        let (_, epoch, uid) = ingress.identity();
        verify_plan_snapshot(&tx, plan, epoch)?;
        let intent = PipelinePrIntent {
            source: approval.source.clone(),
            plan_sha256: approval.plan_sha256.clone(),
            base_branch: plan.base_branch.clone(),
            base_commit: plan.base_commit.clone(),
            head_branch: plan.head_branch.clone(),
            accepted_epoch: epoch,
        };
        tx.execute(
            "INSERT INTO pipeline_pr_intents(goal_id,project_id,ingress_uid,accepted_epoch,body)
             VALUES(?1,?2,?3,?4,?5)",
            params![
                intent.source.goal.to_string(),
                intent.source.project.to_string(),
                uid,
                epoch,
                serde_json::to_string(&intent)?
            ],
        )?;
        tx.commit()?;
        Ok(intent)
    }

    pub(crate) fn pipeline_publication(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
    ) -> Result<(PipelinePrIntent, Option<PrDispatch>, Option<PrDispatch>)> {
        approval.validate().map_err(|_| InvalidRequest)?;
        let tx = self.connection.unchecked_transaction()?;
        owner_current(&tx, ingress)?;
        let intent = existing_intent(&tx, ingress, approval)?.ok_or(IntentMissing)?;
        let branch = read_dispatch(&tx, &intent, DispatchOperation::PushBranch)?;
        let draft = read_dispatch(&tx, &intent, DispatchOperation::CreateDraft)?;
        tx.commit()?;
        Ok((intent, branch, draft))
    }

    pub(crate) fn claim_pipeline_publication(
        &mut self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
        plan: &PipelinePrPlan,
        repository_id: &str,
        operation: DispatchOperation,
    ) -> Result<PrDispatch> {
        approval.validate().map_err(|_| InvalidRequest)?;
        ensure!(
            approval.source == plan.source && approval.plan_sha256 == plan.sha256()?,
            PlanChanged
        );
        ensure!(
            (1..=256).contains(&repository_id.len())
                && repository_id.bytes().all(|b| b.is_ascii_graphic()),
            RemoteConflict
        );
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner_current(&tx, ingress)?;
        let intent = existing_intent(&tx, ingress, approval)?.ok_or(IntentMissing)?;
        ensure!(
            intent.head_branch == plan.head_branch
                && intent.base_branch == plan.base_branch
                && intent.base_commit == plan.base_commit,
            PlanChanged
        );
        ensure!(
            read_dispatch(&tx, &intent, operation)?.is_none(),
            match operation {
                DispatchOperation::PushBranch => BranchPublicationPending,
                DispatchOperation::CreateDraft => PublicationPending,
            }
        );
        for other in [
            DispatchOperation::PushBranch,
            DispatchOperation::CreateDraft,
        ] {
            ensure!(
                read_dispatch(&tx, &intent, other)?
                    .is_none_or(|claim| claim.repository_id == repository_id),
                RemoteConflict
            );
        }
        let epoch = ingress.identity().1;
        verify_plan_snapshot(&tx, plan, epoch)?;
        let attempt_id = Uuid::new_v4();
        tx.execute(
            &format!(
                "INSERT INTO {}(goal_id,project_id,repository_id,attempt_id,owner_epoch)
                      VALUES(?1,?2,?3,?4,?5)",
                operation.table()
            ),
            params![
                intent.source.goal.to_string(),
                intent.source.project.to_string(),
                repository_id,
                attempt_id.to_string(),
                epoch
            ],
        )?;
        tx.commit()?;
        Ok(PrDispatch {
            repository_id: repository_id.to_owned(),
            attempt_id,
        })
    }
}

fn read_dispatch(
    tx: &Transaction<'_>,
    intent: &PipelinePrIntent,
    operation: DispatchOperation,
) -> Result<Option<PrDispatch>> {
    let dispatch: Option<(String, String)> = tx
        .query_row(
            &format!(
                "SELECT repository_id,attempt_id FROM {} WHERE goal_id=?1 AND project_id=?2",
                operation.table()
            ),
            params![
                intent.source.goal.to_string(),
                intent.source.project.to_string()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    dispatch
        .map(|(repository_id, attempt)| {
            let attempt_id = Uuid::parse_str(&attempt)?;
            ensure!(!attempt_id.is_nil(), "invalid PR dispatch attempt");
            Ok(PrDispatch {
                repository_id,
                attempt_id,
            })
        })
        .transpose()
}

fn verify_plan_snapshot(tx: &Transaction<'_>, plan: &PipelinePrPlan, epoch: u64) -> Result<()> {
    let (project, evidence) = snapshot(tx, &plan.source, epoch)?;
    ensure!(
        project.base_branch == plan.base_branch
            && evidence.completion == plan.completion
            && evidence.tests_profile_sha256 == plan.tests_profile_sha256,
        SnapshotChanged
    );
    Ok(())
}

fn existing_intent(
    tx: &Transaction<'_>,
    ingress: &HumanIngress,
    approval: &PipelinePrAuthorization,
) -> Result<Option<PipelinePrIntent>> {
    let record: Option<(String, u32, u64)> = tx
        .query_row(
            "SELECT body,ingress_uid,accepted_epoch FROM pipeline_pr_intents
         WHERE goal_id=?1 AND project_id=?2",
            params![
                approval.source.goal.to_string(),
                approval.source.project.to_string()
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    record
        .map(|(body, uid, epoch)| {
            let intent: PipelinePrIntent = serde_json::from_str(&body)?;
            ensure!(
                uid == ingress.identity().2
                    && (1..=ingress.identity().1).contains(&epoch)
                    && intent.accepted_epoch == epoch
                    && intent.source == approval.source
                    && intent.plan_sha256 == approval.plan_sha256,
                IntentConflict
            );
            Ok(intent)
        })
        .transpose()
}

fn snapshot(
    tx: &Transaction<'_>,
    query: &PipelinePrPlanRequest,
    epoch: u64,
) -> Result<(Project, PublicationEvidence)> {
    let issue_url = query.issue_url().map_err(|_| InvalidRequest)?;
    let project: Project =
        read_tx(tx, "projects", &query.project.to_string())?.ok_or(SnapshotChanged)?;
    ensure!(
        project.id == query.project
            && project.version == query.expected_project
            && project.state == ProjectState::Registered,
        SnapshotChanged
    );
    let goal = current_goal(tx, query.project, query.goal).map_err(|_| GoalEvidenceUnavailable)?;
    ensure!(goal.version == query.expected_goal, SnapshotChanged);
    ensure!(
        goal.source_refs
            .iter()
            .any(|source| source.eq_ignore_ascii_case(&issue_url)),
        IssueNotLinked
    );
    scoped_tasks(tx, &goal).map_err(|_| GoalEvidenceUnavailable)?;
    let evidence = publication_evidence(tx, &goal, epoch).map_err(|_| GoalEvidenceUnavailable)?;
    ensure!(evidence.completion.head == query.expected_head, HeadChanged);
    Ok((project, evidence))
}
