//! Claim one run under the daemon's control admission boundary.
use super::{PipelineAdmission, Runtime};
use crate::{
    domain::GoalId,
    execution::pipeline::{PipelineGit, ensure_private_directory},
    state::pipeline::{PipelineJournal, PipelineRun, PipelineStep, schedule::PipelineClaimTarget},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use uuid::Uuid;

impl Runtime {
    pub async fn claim_next_pipeline_run(&self, after: &mut Option<GoalId>) -> Result<bool> {
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(false);
        };
        self.claim_next_pipeline_run_admitted(&admission, after)
            .await
    }

    pub(super) async fn claim_next_pipeline_run_admitted(
        &self,
        _admission: &PipelineAdmission,
        after: &mut Option<GoalId>,
    ) -> Result<bool> {
        let page = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_next_claim(&self.owner, *after)?;
        *after = page.next_after;
        let Some(candidate) = page.candidate else {
            return Ok(false);
        };
        let project = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .project(candidate.project)?
            .context("pipeline Project missing")?;
        ensure!(
            project.id == candidate.project
                && project.max_tasks == crate::config::MVP_PROJECT_TASKS,
            "pipeline Project facts changed"
        );
        let git = PipelineGit::for_project(&project).await?;
        let goal_ref = format!("refs/heads/rrx/goal/{}", candidate.goal);
        let run_id = Uuid::new_v4().to_string();
        let (base, task, command, create) = match candidate.target {
            PipelineClaimTarget::Task {
                task,
                goal_head: Some(head),
            } => (head, Some(task), None, None),
            PipelineClaimTarget::Task {
                task,
                goal_head: None,
            } => {
                let project_ref = format!("refs/heads/{}", project.base_branch);
                let base = git
                    .direct_branch_oid(&project_ref)
                    .await?
                    .context("pipeline Project base missing")?;
                let creation = PipelineJournal {
                    id: Uuid::new_v4().to_string(),
                    goal_id: candidate.goal,
                    project_id: project.id,
                    run_id: None,
                    kind: "goal_create".into(),
                    ref_name: goal_ref,
                    old_commit: "0".repeat(base.len()),
                    new_commit: base.clone(),
                    owner_epoch: self.owner.epoch(),
                    state: "pending".into(),
                    version: 0,
                    body: json!({}),
                };
                (base, Some(task), None, Some(creation))
            }
            PipelineClaimTarget::GoalCheck {
                goal_head,
                first_command,
            } => {
                ensure!(
                    git.direct_branch_oid(&goal_ref).await?.as_deref() == Some(&goal_head),
                    "pipeline Goal ref differs from last release"
                );
                (goal_head, None, Some(first_command), None)
            }
        };
        let worktree = if task.is_some() {
            let root = &self
                .config
                .pipeline
                .as_ref()
                .context("pipeline config missing")?
                .work_root;
            ensure!(root.canonicalize()? == *root, "pipeline work root changed");
            ensure_private_directory(root)?;
            let parent = root.join("wt");
            ensure_private_directory(&parent)?;
            Some(
                parent
                    .join(&run_id)
                    .to_str()
                    .context("Task worktree encoding")?
                    .to_owned(),
            )
        } else {
            None
        };
        let run = PipelineRun {
            id: run_id.clone(),
            kind: if task.is_some() { "task" } else { "goal" }.into(),
            task_id: task,
            goal_id: candidate.goal,
            project_id: project.id,
            owner_epoch: self.owner.epoch(),
            version: 0,
            state: "running".into(),
            round: 0,
            base_commit: base.clone(),
            head_commit: base.clone(),
            worktree,
            branch: task.map(|task| format!("rrx/pipeline/{task}")),
            body: json!({}),
        };
        let (kind, body) = match command {
            Some(id) => ("test", json!({"command_id":id,"command_index":0})),
            None => ("prepare", json!({})),
        };
        let first = PipelineStep {
            run_id,
            seq: 1,
            attempt: 1,
            kind: kind.into(),
            provider: None,
            owner_epoch: self.owner.epoch(),
            round: 0,
            state: "planned".into(),
            version: 0,
            cookie: None,
            pid: None,
            birth: None,
            step_base: base,
            input_sha256: crate::execution::verification::hash(&[]),
            result_commit: None,
            result_tree: None,
            body,
        };
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_claim_run(
                &self.owner,
                &run,
                candidate.goal_version,
                &first,
                create.as_ref(),
            )?;
        self.wake.notify_one();
        Ok(true)
    }
}
