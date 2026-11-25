use crate::domain::{GoalId, ProjectId};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelinePrPlanRequest {
    pub project: ProjectId,
    pub expected_project: u64,
    pub goal: GoalId,
    pub expected_goal: u64,
    pub repository: String,
    pub issue: u64,
    pub expected_head: String,
}

impl PipelinePrPlanRequest {
    pub(crate) fn issue_url(&self) -> Result<String> {
        ensure!(
            self.issue > 0 && self.expected_project > 0 && self.expected_goal > 0,
            "PR plan requires an Issue and exact Project and Goal versions"
        );
        ensure!(
            valid_github_repository(&self.repository)
                && crate::execution::valid_oid(&self.expected_head)
                && self.expected_head.bytes().any(|b| b != b'0'),
            "invalid PR plan repository or head"
        );
        Ok(format!(
            "https://github.com/{}/issues/{}",
            self.repository, self.issue
        ))
    }
}

pub(crate) fn valid_github_repository(value: &str) -> bool {
    let Some((owner, repo)) = value.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && owner.len() <= 39
        && owner.starts_with(|c: char| c.is_ascii_alphanumeric())
        && owner.ends_with(|c: char| c.is_ascii_alphanumeric())
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !matches!(repo, "" | "." | "..")
        && repo.len() <= 100
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelinePrPlan {
    pub source: PipelinePrPlanRequest,
    pub base_branch: String,
    pub base_commit: String,
    pub head_branch: String,
    pub issue_url: String,
    pub title: String,
    pub body: String,
    pub changed_paths: usize,
    pub completion: super::PipelineGoalCompletion,
    pub tests_profile_sha256: String,
}

impl PipelinePrPlan {
    pub fn sha256(&self) -> Result<String> {
        let mut digest = Sha256::new();
        digest.update(b"rrx pipeline pr-plan v1\n");
        digest.update(serde_json::to_vec(self)?);
        Ok(format!("{:x}", digest.finalize()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelinePrAuthorization {
    pub source: PipelinePrPlanRequest,
    pub plan_sha256: String,
}

impl PipelinePrAuthorization {
    pub(crate) fn validate(&self) -> Result<()> {
        self.source.issue_url()?;
        ensure!(
            self.plan_sha256.len() == 64
                && self
                    .plan_sha256
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "invalid PR plan digest"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelinePrIntent {
    pub source: PipelinePrPlanRequest,
    pub plan_sha256: String,
    pub base_branch: String,
    pub base_commit: String,
    pub head_branch: String,
    pub accepted_epoch: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelinePrObservation {
    pub intent: PipelinePrIntent,
    pub branch_submission_recorded: bool,
    pub submission_recorded: bool,
    pub branch: PipelinePrBranchObservation,
    pub base: PipelinePrBranchObservation,
    pub pull: Option<PipelineObservedPull>,
    pub checks: PipelineObservedChecks,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelinePrCheckReport {
    pub observation: PipelinePrObservation,
    pub workflow: String,
    pub run: Option<PipelineWorkflowRun>,
    pub outcome: PipelinePrCheckOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineWorkflowRun {
    pub id: u64,
    pub attempt: u64,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelinePrCheckOutcome {
    Pending,
    Passed,
    Failed,
    Unlinked,
}

pub(crate) fn valid_workflow_file(file: &str) -> bool {
    file.len() <= 100
        && file
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && (file.ends_with(".yaml") || file.ends_with(".yml"))
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelinePrBranchObservation {
    Missing,
    Exact,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineObservedPull {
    pub number: u64,
    pub url: String,
    pub state: PipelineObservedPullState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineObservedPullState {
    Draft,
    Open,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineObservedChecks {
    Unavailable,
    Pending,
    Successful,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelinePrPlanRefusal {
    InvalidRequest,
    SnapshotChanged,
    GoalEvidenceUnavailable,
    IssueNotLinked,
    RepositoryChanged,
    HeadChanged,
    NoChanges,
    DiffUnverified,
    PlanChanged,
    IntentConflict,
    RuntimeStopping,
    IntentMissing,
    GithubUnavailable,
    RemoteConflict,
    RemoteHeadMissing,
    PublicationPending,
    PublicationRepositoryRefused,
    BranchPublicationPending,
    BranchContentUnverified,
    IssueSubmissionPending,
    IssueSubmissionConflict,
    IssueContentRefused,
    PrVerificationUnavailable,
}

impl std::fmt::Display for PipelinePrPlanRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let detail = match self {
            Self::InvalidRequest => "invalid PR plan request",
            Self::SnapshotChanged => "Project or Goal version changed",
            Self::GoalEvidenceUnavailable => "completed pipeline evidence unavailable",
            Self::IssueNotLinked => "Issue is not linked in the accepted Goal",
            Self::RepositoryChanged => "registered GitHub repository could not be verified",
            Self::HeadChanged => "Git refs differ from the verified Goal or its base",
            Self::NoChanges => "verified head has no tracked changes",
            Self::DiffUnverified => "verified diff could not be inspected",
            Self::PlanChanged => "verified PR plan differs from the authorized digest",
            Self::IntentConflict => "Goal already has a different publication intent",
            Self::RuntimeStopping => "runtime is stopping",
            Self::IntentMissing => "approved PR intent is missing",
            Self::GithubUnavailable => "GitHub observation unavailable",
            Self::RemoteConflict => "GitHub evidence conflicts with the approved PR intent",
            Self::RemoteHeadMissing => "approved Goal branch is missing on GitHub",
            Self::PublicationPending => {
                "a previous PR submission may have reached GitHub; verify its outcome"
            }
            Self::PublicationRepositoryRefused => {
                "publication requires a private GitHub repository"
            }
            Self::BranchPublicationPending => {
                "a previous push may have reached GitHub; verify the Goal branch"
            }
            Self::BranchContentUnverified => {
                "reachable Goal objects could not be verified for publication"
            }
            Self::IssueSubmissionPending => "a previous Issue submission may have reached GitHub",
            Self::IssueSubmissionConflict => {
                "Issue submission or observed Issue differs from the recorded request"
            }
            Self::IssueContentRefused => "Issue specification did not pass validation",
            Self::PrVerificationUnavailable => {
                "the approved PR and exact remote branches could not be verified"
            }
        };
        f.write_str(detail)
    }
}

impl std::error::Error for PipelinePrPlanRefusal {}
