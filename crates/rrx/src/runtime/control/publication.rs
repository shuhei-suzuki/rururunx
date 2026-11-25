use crate::domain::{GoalId, ProjectId};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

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
        };
        f.write_str(detail)
    }
}

impl std::error::Error for PipelinePrPlanRefusal {}
