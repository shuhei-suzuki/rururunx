use super::{Runtime, github, observe_origin, refuse};
use crate::{
    domain::ProjectState,
    execution::pipeline::PipelineGit,
    runtime::control::{
        ControlResponse, HumanIngress, PipelineIssueReceipt, PipelineIssueRequest,
        PipelinePrPlanRefusal::*,
    },
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

const DESTINATION: &str = "
query IssueDestination($owner: String!, $name: String!) {
  repository(owner: $owner, name: $name) { id nameWithOwner isPrivate isArchived hasIssuesEnabled }
}";
const CREATE: &str = "
mutation CreatePipelineIssue($input: CreateIssueInput!) {
  createIssue(input: $input) { clientMutationId issue { number title body repository { id } } }
}";
const OBSERVE: &str = "
query ObservePipelineIssue($repository: ID!, $number: Int!) {
  node(id: $repository) {
    ... on Repository { nameWithOwner issue(number: $number) { number title body repository { id } } }
  }
}";

impl Runtime {
    pub(in crate::runtime) async fn create_pipeline_issue(
        &self,
        ingress: &HumanIngress,
        id: Uuid,
        request: &PipelineIssueRequest,
        reconcile: Option<u64>,
    ) -> ControlResponse {
        match self
            .submit_pipeline_issue(ingress, id, request, reconcile)
            .await
        {
            Ok(receipt) => ControlResponse::PipelineIssueCreated { receipt },
            Err(error) => refuse(&error),
        }
    }

    async fn submit_pipeline_issue(
        &self,
        ingress: &HumanIngress,
        id: Uuid,
        request: &PipelineIssueRequest,
        reconcile: Option<u64>,
    ) -> Result<PipelineIssueReceipt> {
        let (digest, body) = request.prepare(id).map_err(|_| IssueContentRefused)?;
        let store = || self.owner.store.lock().map_err(|_| GoalEvidenceUnavailable);
        let recorded = store()?.pipeline_issue_dispatch(ingress, request, id, &digest)?;
        if let Some(existing) = recorded {
            if let Some(number) = existing.number {
                ensure!(
                    reconcile.is_none_or(|asked| asked == number),
                    IssueSubmissionConflict
                );
                return Ok(request.receipt(id, number));
            }
            let number = reconcile.ok_or(IssueSubmissionPending)?;
            let github_number = i32::try_from(number).map_err(|_| InvalidRequest)?;
            ensure!(github_number > 0, InvalidRequest);
            let executable = self.publication_executable(request.project)?;
            let result = request_data(
                &executable,
                OBSERVE,
                json!({
                    "repository": existing.repository_id, "number": github_number,
                }),
            )
            .await?;
            let repository = &result["node"];
            ensure!(
                repository["nameWithOwner"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&request.repository)),
                IssueSubmissionConflict
            );
            let observed = checked_issue(
                &repository["issue"],
                &existing.repository_id,
                request,
                &body,
            )?;
            ensure!(observed == number, IssueSubmissionConflict);
            store()?.observe_pipeline_issue(
                ingress,
                request,
                id,
                &digest,
                &existing.repository_id,
                number,
            )?;
            return Ok(request.receipt(id, number));
        }
        ensure!(reconcile.is_none(), IssueSubmissionConflict);
        let project = store()?.project(request.project)?.ok_or(SnapshotChanged)?;
        ensure!(
            project.state == ProjectState::Registered
                && project.version == request.expected_project,
            SnapshotChanged
        );
        let git = PipelineGit::for_project(&project)
            .await
            .map_err(|_| RepositoryChanged)?;
        observe_origin(&git, &request.repository)
            .await
            .map_err(|_| RepositoryChanged)?;
        let executable = self.publication_executable(project.id)?;
        let (owner, name) = request.repository.split_once('/').ok_or(InvalidRequest)?;
        let remote = request_data(
            &executable,
            DESTINATION,
            json!({"owner": owner, "name": name}),
        )
        .await?;
        let repository_id = destination(&remote["repository"], &request.repository)?;
        git.verify_project_repository(&project)
            .await
            .map_err(|_| RepositoryChanged)?;
        observe_origin(&git, &request.repository)
            .await
            .map_err(|_| RepositoryChanged)?;
        {
            let _admission = self.control_admission.lock().await;
            ensure!(
                !self.stopping.load(std::sync::atomic::Ordering::SeqCst),
                RuntimeStopping
            );
            store()?.claim_pipeline_issue(ingress, request, id, &digest, repository_id)?;
        }
        let result = request_data(
            &executable,
            CREATE,
            json!({"input":{
                "repositoryId": repository_id, "clientMutationId": id,
                "title": request.spec.title, "body": body
            }}),
        )
        .await
        .map_err(|_| IssueSubmissionPending)?;
        let created = &result["createIssue"];
        ensure!(
            created["clientMutationId"].as_str() == Some(id.to_string().as_str()),
            IssueSubmissionPending
        );
        let number = checked_issue(&created["issue"], repository_id, request, &body)?;
        store()?.observe_pipeline_issue(ingress, request, id, &digest, repository_id, number)?;
        Ok(request.receipt(id, number))
    }
}

async fn request_data(executable: &Path, query: &str, variables: Value) -> Result<Value> {
    let input = serde_json::to_vec(&json!({"query": query, "variables": variables}))?;
    let output = github::graphql(executable, &input)
        .await
        .map_err(|_| GithubUnavailable)?;
    github::graphql_data(&output)
}

fn destination<'a>(value: &'a Value, expected: &str) -> Result<&'a str> {
    ensure!(
        value["nameWithOwner"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(expected)),
        RepositoryChanged
    );
    ensure!(
        value["isPrivate"].as_bool() == Some(true),
        PublicationRepositoryRefused
    );
    ensure!(
        value["hasIssuesEnabled"].as_bool() == Some(true)
            && value["isArchived"].as_bool() == Some(false),
        GithubUnavailable
    );
    let id = value["id"].as_str().ok_or(RepositoryChanged)?;
    ensure!(
        (1..=256).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic()),
        RepositoryChanged
    );
    Ok(id)
}

fn checked_issue(
    value: &Value,
    repository_id: &str,
    request: &PipelineIssueRequest,
    body: &str,
) -> Result<u64> {
    let number = value["number"].as_u64().ok_or(IssueSubmissionConflict)?;
    ensure!(
        (1..=i32::MAX as u64).contains(&number)
            && value["repository"]["id"].as_str() == Some(repository_id)
            && value["title"].as_str() == Some(request.spec.title.as_str())
            && value["body"]
                .as_str()
                .is_some_and(|remote| remote.trim_end_matches('\n') == body.trim_end_matches('\n')),
        IssueSubmissionConflict
    );
    Ok(number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::WorkflowClass, domain::ProjectId, runtime::control::PipelineIssueSpec};

    #[test]
    fn pipeline_issue_receipt_requires_exact_repository_and_request_marker() {
        let request = PipelineIssueRequest {
            project: ProjectId::new(),
            expected_project: 1,
            repository: "team/project".into(),
            workflow: WorkflowClass::Standard,
            spec: PipelineIssueSpec {
                title: "Preserve status".into(),
                background: "Test report".into(),
                purpose: "Keep status visible".into(),
                acceptance_criteria: vec!["Check completed run".into()],
                non_scope: vec!["No data changes".into()],
            },
        };
        let id = Uuid::new_v4();
        let (_, body) = request.prepare(id).unwrap();
        let remote = json!({"number": 17, "title": request.spec.title, "body": body,
            "repository": {"id": "REPO"}
        });
        assert_eq!(checked_issue(&remote, "REPO", &request, &body).unwrap(), 17);
        assert_eq!(
            request.receipt(id, 17).source_ref,
            "https://github.com/team/project/issues/17"
        );
        assert!(checked_issue(&remote, "FORK", &request, &body).is_err());
        let mut other = remote;
        other["body"] = json!(body.replace(&id.to_string(), &Uuid::new_v4().to_string()));
        assert!(checked_issue(&other, "REPO", &request, &body).is_err());
    }

    #[test]
    fn pipeline_issue_refuses_incomplete_or_secret_bearing_specs() {
        let mut request = PipelineIssueRequest {
            project: ProjectId::new(),
            expected_project: 1,
            repository: "team/project".into(),
            workflow: WorkflowClass::Strict,
            spec: PipelineIssueSpec {
                title: "Status".into(),
                background: "Tested case".into(),
                purpose: "Report".into(),
                acceptance_criteria: vec!["Visible result".into()],
                non_scope: vec!["Timing".into()],
            },
        };
        let id = Uuid::new_v4();
        assert!(request.prepare(id).is_ok());
        request.workflow = WorkflowClass::Quick;
        assert!(request.prepare(id).is_err());
        request.workflow = WorkflowClass::Strict;
        request.spec.background = "DEMO_TOKEN=synthetic".into();
        assert!(request.prepare(id).is_err());
        request.spec.background = "Tested case".into();
        request.spec.non_scope.clear();
        assert!(request.prepare(id).is_err());
    }
}
