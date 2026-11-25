use super::valid_github_repository;
use crate::{config::WorkflowClass, domain::ProjectId, execution::pipeline::SecretScanner};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const MAX_ISSUE_SPEC_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineIssueSpec {
    pub title: String,
    pub background: String,
    pub purpose: String,
    pub acceptance_criteria: Vec<String>,
    pub non_scope: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineIssueRequest {
    pub project: ProjectId,
    pub expected_project: u64,
    pub repository: String,
    pub workflow: WorkflowClass,
    pub spec: PipelineIssueSpec,
}

impl PipelineIssueRequest {
    pub(crate) fn prepare(&self, request_id: Uuid) -> Result<(String, String)> {
        ensure!(
            self.expected_project > 0
                && !request_id.is_nil()
                && valid_github_repository(&self.repository)
                && matches!(
                    self.workflow,
                    WorkflowClass::Standard | WorkflowClass::Strict
                ),
            "Issue requires a registered Project and STANDARD or STRICT workflow"
        );
        let spec = &self.spec;
        ensure!(
            !spec.title.is_empty()
                && spec.title.trim() == spec.title
                && spec.title.len() <= 256
                && !spec.title.chars().any(char::is_control)
                && !spec.background.trim().is_empty()
                && !spec.purpose.trim().is_empty(),
            "invalid Issue heading or description"
        );
        for items in [&spec.acceptance_criteria, &spec.non_scope] {
            ensure!(
                (1..=32).contains(&items.len())
                    && items.iter().all(|item| {
                        !item.trim().is_empty()
                            && item.len() <= 2048
                            && !item.chars().any(char::is_control)
                    }),
                "Issue requires explicit acceptance criteria and non-scope"
            );
        }
        let encoded = serde_json::to_vec(self)?;
        ensure!(
            encoded.len() <= MAX_ISSUE_SPEC_BYTES,
            "Issue request too large"
        );
        let mut hash = Sha256::new();
        hash.update(b"rrx pipeline issue v1\n");
        hash.update(&encoded);
        let digest = format!("{:x}", hash.finalize());
        let body = format!(
            "## Background\n\n{}\n\n## Purpose\n\n{}\n\n## Acceptance criteria\n\n- {}\n\n## Non-scope\n\n- {}\n",
            spec.background,
            spec.purpose,
            spec.acceptance_criteria.join("\n- "),
            spec.non_scope.join("\n- "),
        );
        ensure!(
            !body.contains("<!-- rrx-issue:")
                && !body
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t'),
            "Issue body contains a reserved marker or control characters"
        );
        SecretScanner::check(spec.title.as_bytes())?;
        SecretScanner::check(body.as_bytes())?;
        Ok((
            digest.clone(),
            format!("{body}\n<!-- rrx-issue:{request_id}:{digest} -->\n"),
        ))
    }

    pub(crate) fn receipt(&self, request_id: Uuid, number: u64) -> PipelineIssueReceipt {
        PipelineIssueReceipt {
            request_id,
            project: self.project,
            number,
            source_ref: format!("https://github.com/{}/issues/{number}", self.repository),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineIssueReceipt {
    pub request_id: Uuid,
    pub project: ProjectId,
    pub number: u64,
    pub source_ref: String,
}
