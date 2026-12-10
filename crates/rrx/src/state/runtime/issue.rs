use super::{super::*, goals::owner_current};
use crate::runtime::control::{HumanIngress, PipelineIssueRequest, PipelinePrPlanRefusal::*};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct IssueDispatch {
    pub(crate) repository_id: String,
    pub(crate) number: Option<u64>,
}

impl Store {
    pub(crate) fn pipeline_issue_dispatch(
        &self,
        ingress: &HumanIngress,
        request: &PipelineIssueRequest,
        id: Uuid,
        digest: &str,
    ) -> Result<Option<IssueDispatch>> {
        let tx = self.connection.unchecked_transaction()?;
        owner_current(&tx, ingress)?;
        let dispatch = read_dispatch(&tx, ingress, request, id, digest)?;
        tx.commit()?;
        Ok(dispatch)
    }

    pub(crate) fn claim_pipeline_issue(
        &mut self,
        ingress: &HumanIngress,
        request: &PipelineIssueRequest,
        id: Uuid,
        digest: &str,
        repository_id: &str,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner_current(&tx, ingress)?;
        ensure!(
            read_dispatch(&tx, ingress, request, id, digest)?.is_none(),
            IssueSubmissionPending
        );
        let project: Project =
            read_tx(&tx, "projects", &request.project.to_string())?.ok_or(SnapshotChanged)?;
        ensure!(
            project.id == request.project
                && project.version == request.expected_project
                && project.state == ProjectState::Registered,
            SnapshotChanged
        );
        let (_, epoch, uid) = ingress.identity();
        tx.execute(
            "INSERT INTO pipeline_issue_dispatches(request_id,project_id,repository_id,request_sha256,ingress_uid,accepted_epoch)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![id.to_string(), request.project.to_string(), repository_id, digest, uid, epoch],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn observe_pipeline_issue(
        &mut self,
        ingress: &HumanIngress,
        request: &PipelineIssueRequest,
        id: Uuid,
        digest: &str,
        repository_id: &str,
        number: u64,
    ) -> Result<()> {
        ensure!(
            (1..=i32::MAX as u64).contains(&number),
            IssueSubmissionConflict
        );
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner_current(&tx, ingress)?;
        let record =
            read_dispatch(&tx, ingress, request, id, digest)?.ok_or(IssueSubmissionConflict)?;
        ensure!(
            record.repository_id == repository_id
                && record.number.is_none_or(|recorded| recorded == number),
            IssueSubmissionConflict
        );
        if record.number.is_none() {
            let changed = tx.execute(
                "UPDATE pipeline_issue_dispatches SET issue_number=?2,observed_epoch=?3
                 WHERE request_id=?1 AND issue_number IS NULL",
                params![id.to_string(), number, ingress.identity().1],
            )?;
            ensure!(changed == 1, IssueSubmissionConflict);
        }
        tx.commit()?;
        Ok(())
    }
}

fn read_dispatch(
    tx: &Transaction<'_>,
    ingress: &HumanIngress,
    request: &PipelineIssueRequest,
    id: Uuid,
    digest: &str,
) -> Result<Option<IssueDispatch>> {
    let record = tx
        .query_row(
            "SELECT project_id,repository_id,request_sha256,ingress_uid,accepted_epoch,issue_number
         FROM pipeline_issue_dispatches WHERE request_id=?1",
            [id.to_string()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, u32>(3)?,
                    row.get::<_, u64>(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    let (_, epoch, uid) = ingress.identity();
    record
        .map(
            |(project, repository_id, saved_digest, saved_uid, accepted_epoch, number)| {
                ensure!(
                    project == request.project.to_string()
                        && saved_digest == digest
                        && saved_uid == uid
                        && (1..=epoch).contains(&accepted_epoch),
                    IssueSubmissionConflict
                );
                Ok(IssueDispatch {
                    repository_id,
                    number,
                })
            },
        )
        .transpose()
}
