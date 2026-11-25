//! Local release of a Task onto its Goal ref, serialized with lifecycle controls.
use super::*;
use crate::domain::GoalState;
use crate::execution::pipeline::PipelineGit;
use crate::state::pipeline::{PipelineContextHold, PipelineJournal};
use serde_json::json;

impl Runtime {
    /// Start or reconcile one release. Returns true once the Task run is completed.
    pub async fn release_pipeline_task(&self, mut cursor: PipelineCursor) -> Result<bool> {
        ensure!(
            self.config.execution.mode == ExecutionMode::CliPipeline,
            "ExecutionModeMismatch"
        );
        let Ok(_boundary) = self.control_admission.try_lock() else {
            return Ok(false);
        };
        if !self.service_running() || self.stopping.load(Ordering::SeqCst) {
            return Ok(false);
        }

        let context = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_release_context(&self.owner, &cursor)?;
        let Some(context) = context else {
            return Ok(false);
        };
        let run = context.run;
        let git = PipelineGit::new(&context.project.root)?;
        git.verify_project_repository(&context.project).await?;
        let journal = match context.journal {
            Some(journal) => journal,
            None => {
                let mut journal = PipelineJournal {
                    id: uuid::Uuid::new_v4().to_string(),
                    goal_id: run.goal_id,
                    project_id: run.project_id,
                    run_id: Some(run.id),
                    kind: "task_release".into(),
                    ref_name: format!("refs/heads/rrx/goal/{}", run.goal_id),
                    old_commit: run.base_commit,
                    new_commit: run.head_commit,
                    owner_epoch: self.owner.epoch(),
                    state: "pending".into(),
                    version: 0,
                    body: json!({}),
                };
                let result = self
                    .owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_release_begin(&self.owner, &cursor, &journal);
                if result
                    .as_ref()
                    .is_err_and(|error| error.is::<PipelineContextHold>())
                {
                    self.wake.notify_one();
                    return Ok(false);
                }
                result?;
                cursor.step_version += 1;
                journal.version = 1;
                journal
            }
        };

        let mut observed = git.direct_branch_oid(&journal.ref_name).await?;
        if observed.as_deref() == Some(journal.old_commit.as_str()) {
            match context.goal_state {
                GoalState::Running => {}
                GoalState::Cancelled => {
                    git.verify_ref_before_abort(&journal.ref_name, &journal.old_commit)
                        .await?;
                    self.settle_release(&cursor, &journal, observed.as_deref())?;
                    return Ok(false);
                }
                _ => return Ok(false),
            }
            let changes_ref = journal.old_commit != journal.new_commit;
            let authorize = || async {
                git.verify_project_repository(&context.project).await?;
                let hold_reason = if changes_ref {
                    match git
                        .is_ancestor(&journal.old_commit, &journal.new_commit)
                        .await
                    {
                        Ok(false) => Some("release_not_fast_forward"),
                        Err(_) => Some("release_ancestry_unverified"),
                        Ok(true) if git.branch_in_use(&journal.ref_name).await? => {
                            Some("release_ref_in_use")
                        }
                        Ok(true) => None,
                    }
                } else {
                    None
                };
                if let Some(reason) = hold_reason {
                    self.owner
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("state poisoned"))?
                        .pipeline_release_hold(&self.owner, &cursor, &journal, reason)?;
                    return Ok(false);
                }
                self.owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_release_recheck(&self.owner, &cursor, &journal)
            };
            if !changes_ref {
                if !authorize().await? {
                    self.wake.notify_one();
                    return Ok(false);
                }
                return self.settle_release(&cursor, &journal, observed.as_deref());
            }
            let update = git
                .update_goal_ref(
                    &journal.ref_name,
                    &journal.old_commit,
                    &journal.new_commit,
                    authorize,
                )
                .await;
            if matches!(update, Ok(false)) {
                self.wake.notify_one();
                return Ok(false);
            }
            // A failed or interrupted Git operation may have reached the ref update.
            git.verify_project_repository(&context.project).await?;
            observed = git.direct_branch_oid(&journal.ref_name).await?;
            if observed.as_deref() == Some(journal.old_commit.as_str()) {
                update?;
                anyhow::bail!("release ref update not retained");
            }
        }
        self.settle_release(&cursor, &journal, observed.as_deref())
    }

    fn settle_release(
        &self,
        cursor: &PipelineCursor,
        journal: &PipelineJournal,
        observed: Option<&str>,
    ) -> Result<bool> {
        let observed = observed.unwrap_or_default();
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_release_settle(&self.owner, cursor, &journal.id, journal.version, observed)?;
        self.wake.notify_one();
        Ok(observed == journal.new_commit)
    }
}
