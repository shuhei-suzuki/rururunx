use super::{Runtime, github, refuse};
use crate::runtime::control::{
    ControlResponse, HumanIngress, PipelineObservedChecks, PipelineObservedPullState,
    PipelinePrAuthorization, PipelinePrBranchObservation, PipelinePrCheckOutcome,
    PipelinePrCheckReport, PipelinePrObservation, PipelinePrPlanRefusal::*, PipelineWorkflowRun,
    valid_workflow_file,
};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

const MAX_RUNS: usize = 20;

impl Runtime {
    pub(in crate::runtime) async fn check_pipeline_pr(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
        workflow: &str,
    ) -> ControlResponse {
        match self.verify_pipeline_pr(ingress, approval, workflow).await {
            Ok(report) => ControlResponse::PipelinePrChecked {
                report: Box::new(report),
            },
            Err(error) => refuse(&error),
        }
    }

    async fn verify_pipeline_pr(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
        workflow: &str,
    ) -> Result<PipelinePrCheckReport> {
        ensure!(valid_workflow_file(workflow), InvalidRequest);
        let before = self.pipeline_pr_observation(ingress, approval).await?;
        let number = verified_pull(&before)?;
        let (_, _, draft) = self
            .owner
            .store
            .lock()
            .map_err(|_| GoalEvidenceUnavailable)?
            .pipeline_publication(ingress, approval)?;
        let draft = draft.ok_or(PrVerificationUnavailable)?;
        let executable = self.publication_executable(before.intent.source.project)?;
        let endpoint = format!(
            "repos/{}/actions/workflows/{workflow}/runs?event=pull_request&head_sha={}&per_page={MAX_RUNS}",
            before.intent.source.repository, before.intent.source.expected_head
        );
        let data = github::get(&executable, &endpoint).await?;
        let (run, run_result) =
            workflow_result(data, &before, &draft.repository_id, number, workflow)?;
        let after = self.pipeline_pr_observation(ingress, approval).await?;
        ensure!(
            after.intent == before.intent && verified_pull(&after)? == number,
            RemoteConflict
        );
        let outcome = combine(run_result, after.checks);
        Ok(PipelinePrCheckReport {
            observation: after,
            workflow: workflow.into(),
            run,
            outcome,
        })
    }
}

fn verified_pull(view: &PipelinePrObservation) -> Result<u64> {
    use PipelinePrBranchObservation::Exact;
    let pull = view.pull.as_ref().ok_or(PrVerificationUnavailable)?;
    ensure!(
        view.submission_recorded
            && view.branch == Exact
            && view.base == Exact
            && matches!(
                pull.state,
                PipelineObservedPullState::Draft | PipelineObservedPullState::Open
            ),
        PrVerificationUnavailable
    );
    Ok(pull.number)
}

#[derive(Deserialize)]
struct ActionsRuns {
    total_count: usize,
    workflow_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    run_number: u64,
    run_attempt: u64,
    event: String,
    head_sha: String,
    head_branch: String,
    path: String,
    repository: Repository,
    head_repository: Repository,
    pull_requests: Vec<Pull>,
    status: String,
    conclusion: Option<String>,
}

#[derive(Deserialize)]
struct Repository {
    id: u64,
    node_id: String,
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
    head: Ref,
    base: Ref,
}

#[derive(Deserialize)]
struct Ref {
    sha: String,
    #[serde(rename = "ref")]
    name: String,
    repo: RepositoryID,
}

#[derive(Deserialize)]
struct RepositoryID {
    id: u64,
}

fn workflow_result(
    data: Value,
    view: &PipelinePrObservation,
    repository_id: &str,
    pull_number: u64,
    workflow: &str,
) -> Result<(Option<PipelineWorkflowRun>, PipelinePrCheckOutcome)> {
    use PipelinePrCheckOutcome::*;
    let listing: ActionsRuns = serde_json::from_value(data).map_err(|_| GithubUnavailable)?;
    ensure!(
        listing.total_count == listing.workflow_runs.len() && listing.total_count <= MAX_RUNS,
        GithubUnavailable
    );
    let intent = &view.intent;
    let path = format!(".github/workflows/{workflow}");
    let mut run_numbers = BTreeSet::new();
    let mut run_ids = BTreeSet::new();
    for run in &listing.workflow_runs {
        ensure!(
            run.event == "pull_request"
                && run.head_sha == intent.source.expected_head
                && run.head_branch == intent.head_branch
                && run.path.split('@').next() == Some(path.as_str())
                && run.repository.id > 0
                && run.repository.id == run.head_repository.id
                && run.repository.node_id == repository_id
                && run.head_repository.node_id == repository_id
                && run.run_number > 0
                && run.run_attempt > 0
                && run.id > 0
                && run_numbers.insert(run.run_number)
                && run_ids.insert(run.id),
            RemoteConflict
        );
    }
    let Some(run) = listing
        .workflow_runs
        .into_iter()
        .max_by_key(|run| run.run_number)
    else {
        return Ok((None, Pending));
    };
    let receipt = PipelineWorkflowRun {
        id: run.id,
        attempt: run.run_attempt,
        url: format!(
            "https://github.com/{}/actions/runs/{}/attempts/{}",
            intent.source.repository, run.id, run.run_attempt
        ),
    };
    if run.pull_requests.is_empty() {
        return Ok((Some(receipt), Unlinked));
    }
    ensure!(
        run.pull_requests.len() == 1
            && run.pull_requests.iter().any(|pull| {
                pull.number == pull_number
                    && pull.head.sha == intent.source.expected_head
                    && pull.head.name == intent.head_branch
                    && pull.base.sha == intent.base_commit
                    && pull.base.name == intent.base_branch
                    && pull.head.repo.id == run.repository.id
                    && pull.base.repo.id == run.repository.id
            }),
        RemoteConflict
    );
    let outcome = match (run.status.as_str(), run.conclusion.as_deref()) {
        ("completed", Some("success")) => Passed,
        (
            "completed",
            Some(
                "action_required" | "cancelled" | "failure" | "neutral" | "skipped" | "stale"
                | "timed_out" | "startup_failure",
            ),
        ) => Failed,
        ("queued" | "requested" | "in_progress" | "waiting" | "pending", None) => Pending,
        _ => return Err(GithubUnavailable.into()),
    };
    Ok((Some(receipt), outcome))
}

fn combine(run: PipelinePrCheckOutcome, checks: PipelineObservedChecks) -> PipelinePrCheckOutcome {
    use PipelinePrCheckOutcome::*;
    match (run, checks) {
        (Failed, _) | (_, PipelineObservedChecks::Failed) => Failed,
        (Passed, PipelineObservedChecks::Successful) => Passed,
        (Unlinked, _) => Unlinked,
        _ => Pending,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::{GoalId, ProjectId},
        runtime::control::{PipelineObservedPull, PipelinePrIntent, PipelinePrPlanRequest},
    };
    use serde_json::json;

    fn fixture() -> (PipelinePrObservation, Value) {
        let goal = GoalId::new();
        let intent = PipelinePrIntent {
            source: PipelinePrPlanRequest {
                project: ProjectId::new(),
                expected_project: 1,
                goal,
                expected_goal: 2,
                repository: "team/project".into(),
                issue: 17,
                expected_head: "a".repeat(40),
            },
            plan_sha256: "c".repeat(64),
            base_branch: "main".into(),
            base_commit: "b".repeat(40),
            head_branch: format!("rrx/goal/{goal}"),
            accepted_epoch: 1,
        };
        let run = json!({
            "id": 42, "run_number": 1, "run_attempt": 1, "event": "pull_request",
            "head_sha": &intent.source.expected_head, "head_branch": &intent.head_branch,
            "path": ".github/workflows/ci.yml@refs/pull/23/merge",
            "repository": {"id": 50, "node_id": "REPO"},
            "head_repository": {"id": 50, "node_id": "REPO"},
            "pull_requests": [{
                "number": 23,
                "head": {"sha": &intent.source.expected_head, "ref": &intent.head_branch, "repo": {"id": 50}},
                "base": {"sha": &intent.base_commit, "ref": &intent.base_branch, "repo": {"id": 50}},
            }],
            "status": "completed", "conclusion": "success"
        });
        (
            PipelinePrObservation {
                intent,
                branch_submission_recorded: true,
                submission_recorded: true,
                branch: PipelinePrBranchObservation::Exact,
                base: PipelinePrBranchObservation::Exact,
                pull: Some(PipelineObservedPull {
                    number: 23,
                    url: "https://github.com/team/project/pull/23".into(),
                    state: PipelineObservedPullState::Draft,
                }),
                checks: PipelineObservedChecks::Successful,
            },
            run,
        )
    }

    fn listing(runs: Vec<Value>) -> Value {
        json!({"total_count": runs.len(), "workflow_runs": runs})
    }

    #[test]
    fn pr_check_requires_successful_latest_workflow_and_rollup() {
        use PipelinePrCheckOutcome::*;
        let (view, first) = fixture();
        let report = |runs| workflow_result(listing(runs), &view, "REPO", 23, "ci.yml");
        let (run, result) = report(vec![first.clone()]).unwrap();
        assert_eq!(result, Passed);
        assert_eq!(run.unwrap().id, 42);
        assert_eq!(combine(result, PipelineObservedChecks::Pending), Pending);
        assert_eq!(combine(result, PipelineObservedChecks::Failed), Failed);
        assert_eq!(combine(result, view.checks), Passed);
        let mut latest = first.clone();
        latest["id"] = json!(45);
        latest["run_number"] = json!(2);
        latest["run_attempt"] = json!(2);
        latest["conclusion"] = json!("failure");
        let (run, result) = report(vec![latest.clone(), first.clone()]).unwrap();
        assert_eq!(result, Failed);
        assert_eq!(run.unwrap().attempt, 2);
        latest["conclusion"] = Value::Null;
        latest["status"] = json!("in_progress");
        assert_eq!(report(vec![first, latest]).unwrap().1, Pending);
        assert_eq!(report(vec![]).unwrap(), (None, Pending));
    }

    #[test]
    fn pr_check_refuses_foreign_or_unlinked_run_and_truncated_listing() {
        let (view, run) = fixture();
        for (path, altered) in [
            ("/event", json!("push")),
            ("/head_sha", json!("f".repeat(40))),
            ("/head_repository/node_id", json!("FORK")),
            ("/pull_requests/0/number", json!(24)),
            ("/pull_requests/0/base/sha", json!("f".repeat(40))),
            ("/path", json!(".github/workflows/other.yml")),
        ] {
            let mut changed = run.clone();
            *changed.pointer_mut(path).unwrap() = altered;
            assert!(
                workflow_result(listing(vec![changed]), &view, "REPO", 23, "ci.yml").is_err(),
                "{path}"
            );
        }
        let mut changed = run.clone();
        changed["pull_requests"] = json!([]);
        assert_eq!(
            workflow_result(listing(vec![changed]), &view, "REPO", 23, "ci.yml")
                .unwrap()
                .1,
            PipelinePrCheckOutcome::Unlinked
        );
        let mut truncated = listing(vec![run]);
        truncated["total_count"] = json!(21);
        assert!(workflow_result(truncated, &view, "REPO", 23, "ci.yml").is_err());
    }
}
