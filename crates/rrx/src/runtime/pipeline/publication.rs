//! Prepare a publication plan from local Git observations and durable Goal evidence.
use super::Runtime;
use crate::{
    execution::pipeline::{PipelineGit, SecretScanner},
    runtime::control::{
        ControlResponse, HumanIngress, PipelineObservedPullState, PipelinePrAuthorization,
        PipelinePrBranchObservation, PipelinePrIntent, PipelinePrObservation, PipelinePrPlan,
        PipelinePrPlanRefusal, PipelinePrPlanRequest, valid_github_repository,
    },
    state::pipeline::publication::PublicationEvidence,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
mod github;

impl Runtime {
    pub(in crate::runtime) async fn prepare_pipeline_pr(
        &self,
        ingress: &HumanIngress,
        query: &PipelinePrPlanRequest,
    ) -> ControlResponse {
        match self.prepare_pipeline_pr_plan(ingress, query).await {
            Ok(plan) => ControlResponse::PipelinePrPlanned {
                plan: Box::new(plan),
            },
            Err(error) => refuse(&error),
        }
    }

    pub(in crate::runtime) async fn authorize_pipeline_pr(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
    ) -> ControlResponse {
        match self
            .record_pipeline_pr_authorization(ingress, approval)
            .await
        {
            Ok(intent) => ControlResponse::PipelinePrAuthorized {
                intent: Box::new(intent),
            },
            Err(error) => refuse(&error),
        }
    }

    pub(in crate::runtime) async fn observe_pipeline_pr(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
    ) -> ControlResponse {
        observation_response(self.pipeline_pr_observation(ingress, approval).await)
    }

    pub(in crate::runtime) async fn create_pipeline_pr(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
    ) -> ControlResponse {
        observation_response(self.submit_pipeline_pr(ingress, approval).await)
    }

    async fn pipeline_pr_observation(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
    ) -> Result<PipelinePrObservation> {
        use PipelinePrPlanRefusal::*;
        let (intent, dispatch) = self
            .owner
            .store
            .lock()
            .map_err(|_| GoalEvidenceUnavailable)?
            .pipeline_pr_dispatch(ingress, approval)?;
        let executable = self.publication_executable(&intent)?;
        let remote = github::observe(&executable, intent, dispatch.as_ref()).await?;
        let (current, current_dispatch) = self
            .owner
            .store
            .lock()
            .map_err(|_| GoalEvidenceUnavailable)?
            .pipeline_pr_dispatch(ingress, approval)?;
        ensure!(
            current == remote.report.intent && dispatch == current_dispatch,
            SnapshotChanged
        );
        Ok(remote.report)
    }

    fn publication_executable(&self, intent: &PipelinePrIntent) -> Result<PathBuf> {
        use PipelinePrPlanRefusal::*;
        let config = self.config.pipeline.as_ref().ok_or(GithubUnavailable)?;
        let executable = config.github_cli.as_ref().ok_or(GithubUnavailable)?;
        let executable = executable.canonicalize().map_err(|_| GithubUnavailable)?;
        let project = self
            .owner
            .store
            .lock()
            .map_err(|_| GoalEvidenceUnavailable)?
            .project(intent.source.project)?
            .ok_or(SnapshotChanged)?;
        ensure!(
            !executable.starts_with(&project.root)
                && !config
                    .test_writable_paths()?
                    .iter()
                    .any(|path| executable.starts_with(path)),
            GithubUnavailable
        );
        Ok(executable)
    }

    async fn submit_pipeline_pr(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
    ) -> Result<PipelinePrObservation> {
        use PipelinePrPlanRefusal::*;
        let store = || self.owner.store.lock().map_err(|_| GoalEvidenceUnavailable);
        let (intent, dispatch) = store()?.pipeline_pr_dispatch(ingress, approval)?;
        if dispatch.is_some() {
            let observed = self.pipeline_pr_observation(ingress, approval).await?;
            ensure!(observed.pull.is_some(), PublicationPending);
            return Ok(observed);
        }
        let executable = self.publication_executable(&intent)?;
        let plan = self
            .prepare_pipeline_pr_plan(ingress, &approval.source)
            .await?;
        ensure!(plan.sha256()? == approval.plan_sha256, PlanChanged);
        let remote = github::observe(&executable, intent, None).await?;
        draft_preflight(&remote)?;

        let dispatch = {
            let _admission = self.control_admission.lock().await;
            ensure!(
                !self.stopping.load(std::sync::atomic::Ordering::SeqCst),
                RuntimeStopping
            );
            store()?.claim_pipeline_pr_dispatch(ingress, approval, &plan, &remote.repository_id)?
        };
        // The committed attempt is never dispatched again. A successful HTTP
        // response is insufficient until an independent read matches the marker.
        let _ = github::create_draft(&executable, &plan, &dispatch).await;
        let result = self
            .pipeline_pr_observation(ingress, approval)
            .await
            .map_err(|error| {
                if error.downcast_ref::<PipelinePrPlanRefusal>() == Some(&GithubUnavailable) {
                    PublicationPending.into()
                } else {
                    error
                }
            })?;
        ensure!(
            result.branch == PipelinePrBranchObservation::Exact
                && result.base == PipelinePrBranchObservation::Exact,
            RemoteConflict
        );
        let pull = result.pull.as_ref().ok_or(PublicationPending)?;
        ensure!(
            pull.state == PipelineObservedPullState::Draft,
            RemoteConflict
        );
        Ok(result)
    }

    async fn record_pipeline_pr_authorization(
        &self,
        ingress: &HumanIngress,
        approval: &PipelinePrAuthorization,
    ) -> Result<PipelinePrIntent> {
        use PipelinePrPlanRefusal::*;
        let store = || self.owner.store.lock().map_err(|_| GoalEvidenceUnavailable);
        if let Some(intent) = store()?.pipeline_pr_intent(ingress, approval)? {
            return Ok(intent);
        }
        let plan = self
            .prepare_pipeline_pr_plan(ingress, &approval.source)
            .await?;
        let _admission = self.control_admission.lock().await;
        ensure!(
            !self.stopping.load(std::sync::atomic::Ordering::SeqCst),
            RuntimeStopping
        );
        store()?.record_pipeline_pr_intent(ingress, approval, &plan)
    }

    async fn prepare_pipeline_pr_plan(
        &self,
        ingress: &HumanIngress,
        query: &PipelinePrPlanRequest,
    ) -> Result<PipelinePrPlan> {
        use PipelinePrPlanRefusal::*;
        let issue_url = query.issue_url().map_err(|_| InvalidRequest)?;
        let source = || {
            self.owner
                .store
                .lock()
                .map_err(|_| GoalEvidenceUnavailable)?
                .pipeline_pr_source(ingress, query)
        };
        let (project, evidence) = source()?;
        let git = PipelineGit::for_project(&project)
            .await
            .map_err(|_| RepositoryChanged)?;
        observe_origin(&git, &query.repository)
            .await
            .map_err(|_| RepositoryChanged)?;
        let head_branch = format!("rrx/goal/{}", query.goal);
        let head_ref = format!("refs/heads/{head_branch}");
        let base_ref = format!("refs/heads/{}", project.base_branch);
        let head = direct_commit(&git, &head_ref)
            .await
            .map_err(|_| HeadChanged)?;
        ensure!(head == evidence.completion.head, HeadChanged);
        let base = direct_commit(&git, &base_ref)
            .await
            .map_err(|_| HeadChanged)?;
        ensure!(base != head, NoChanges);
        ensure!(
            git.is_ancestor(&base, &head)
                .await
                .map_err(|_| HeadChanged)?,
            HeadChanged
        );
        let diff = git.diff(&base, &head).await.map_err(|_| DiffUnverified)?;
        ensure!(!diff.is_empty(), NoChanges);
        SecretScanner::check(&diff).map_err(|_| DiffUnverified)?;
        let path_records = git
            .run(&[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "-r",
                "-z",
                &base,
                &head,
                "--",
            ])
            .await
            .map_err(|_| DiffUnverified)?;
        ensure!(path_records.last() == Some(&0), DiffUnverified);
        let changed_paths = path_records.iter().filter(|byte| **byte == 0).count();

        git.verify_project_repository(&project)
            .await
            .map_err(|_| RepositoryChanged)?;
        observe_origin(&git, &query.repository)
            .await
            .map_err(|_| RepositoryChanged)?;
        ensure!(
            direct_commit(&git, &base_ref)
                .await
                .map_err(|_| HeadChanged)?
                == base
                && direct_commit(&git, &head_ref)
                    .await
                    .map_err(|_| HeadChanged)?
                    == head,
            HeadChanged
        );
        let (current, current_evidence) = source()?;
        ensure!(
            current.base_branch == project.base_branch
                && current.root == project.root
                && current.repository_identity == project.repository_identity
                && current_evidence == evidence,
            SnapshotChanged
        );

        let body = render_body(&issue_url, &base, changed_paths, &evidence);
        Ok(PipelinePrPlan {
            source: query.clone(),
            base_branch: project.base_branch,
            base_commit: base,
            head_branch,
            issue_url,
            title: format!("Implement {}#{}", query.repository, query.issue),
            body,
            changed_paths,
            completion: evidence.completion,
            tests_profile_sha256: evidence.tests_profile_sha256,
        })
    }
}

fn draft_preflight(remote: &github::RemoteObservation) -> Result<()> {
    use PipelinePrBranchObservation::{Exact, Missing};
    use PipelinePrPlanRefusal::*;
    ensure!(remote.private_repository, PublicationRepositoryRefused);
    ensure!(remote.report.branch != Missing, RemoteHeadMissing);
    ensure!(
        remote.report.branch == Exact
            && remote.report.base == Exact
            && remote.report.pull.is_none(),
        RemoteConflict
    );
    Ok(())
}

fn observation_response(result: Result<PipelinePrObservation>) -> ControlResponse {
    match result {
        Ok(observation) => ControlResponse::PipelinePrObserved {
            observation: Box::new(observation),
        },
        Err(error) => refuse(&error),
    }
}

fn refuse(error: &anyhow::Error) -> ControlResponse {
    ControlResponse::PipelinePrPlanRefused {
        reason: error
            .downcast_ref::<PipelinePrPlanRefusal>()
            .copied()
            .unwrap_or(PipelinePrPlanRefusal::GoalEvidenceUnavailable),
    }
}

async fn direct_commit(git: &PipelineGit, name: &str) -> Result<String> {
    git.require_direct_ref(name).await?;
    git.direct_branch_oid(name)
        .await?
        .context("direct Git branch missing")
}

async fn observe_origin(git: &PipelineGit, expected: &str) -> Result<()> {
    let fetch = git.run(&["remote", "get-url", "--all", "origin"]).await?;
    let push = git
        .run(&["remote", "get-url", "--push", "--all", "origin"])
        .await?;
    ensure!(
        github_origin(&fetch)?.eq_ignore_ascii_case(expected)
            && github_origin(&push)?.eq_ignore_ascii_case(expected),
        "origin fetch or push repository differs"
    );
    Ok(())
}

fn github_origin(output: &[u8]) -> Result<&str> {
    let url = std::str::from_utf8(output)?
        .strip_suffix('\n')
        .context("Git remote output incomplete")?;
    let path = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))
        .context("unsupported GitHub origin")?;
    let name = path.strip_suffix(".git").unwrap_or(path);
    ensure!(
        valid_github_repository(name),
        "invalid GitHub origin repository"
    );
    Ok(name)
}

fn render_body(
    issue_url: &str,
    base: &str,
    changed_paths: usize,
    evidence: &PublicationEvidence,
) -> String {
    format!(
        "## Summary\n\n- Implements work for {issue_url}.\n\n\
         ## Test plan\n\n- All {} admitted Goal checks passed at `{}`.\n\
         - The recorded release approvals were verified for {} Tasks.\n\
         - TestsProfile digest `{}`.\n\n\
         ## Impact\n\n- {} tracked paths changed from local base `{base}`.\n\n\
         ## Regression\n\n- Integrated Goal checks use the same verified head.\n\
         - GitHub checks are pending observation.\n",
        evidence.goal_checks,
        evidence.completion.head,
        evidence.tasks,
        evidence.tests_profile_sha256,
        changed_paths,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_plan_origin_requires_one_exact_github_repository() {
        for remote in [
            b"https://github.com/team/project.git\n".as_slice(),
            b"git@github.com:team/project.git\n",
            b"ssh://git@github.com/team/project\n",
        ] {
            assert_eq!(github_origin(remote).unwrap(), "team/project");
        }
        for remote in [
            b"https://github.com.example.com/team/project\n".as_slice(),
            b"https://oauth@github.com/team/project\n",
            b"https://github.com/team/project\nhttps://github.com/other/destination\n",
            b"https://github.com/team/project?target=other\n",
            b"ssh://other@github.com/team/project\n",
        ] {
            assert!(github_origin(remote).is_err());
        }
    }
}
