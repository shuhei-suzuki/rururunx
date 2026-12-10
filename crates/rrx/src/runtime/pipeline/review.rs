//! Rule-G review entry points. Neither a Task checkout nor caller-provided argv is trusted.
use super::super::Runtime;
use super::PipelineAdmission;
use crate::{
    config::ExecutionMode,
    execution::pipeline::{
        LaunchResult, PipelineGit, SecretHit, StepInput, VerdictDecoder,
        review::{self, REVIEW_SCHEMA},
        review_snapshot,
    },
    state::pipeline::{PipelineCursor, PipelineRun, PipelineStep, staged_body, step_body_fits},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::sync::atomic::Ordering;

impl Runtime {
    fn reviewer_ready(&self) -> Result<bool> {
        ensure!(
            self.config.execution.mode == ExecutionMode::CliPipeline,
            "ExecutionModeMismatch"
        );
        Ok(self.service_running() && !self.stopping.load(Ordering::SeqCst))
    }
    fn review_snapshot(&self, cursor: &PipelineCursor) -> Result<(PipelineRun, PipelineStep)> {
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_launch_snapshot(&self.owner, cursor)
    }
    async fn prepare_review(&self, cursor: &PipelineCursor) -> Result<(StepInput, String)> {
        let (run, step) = self.review_snapshot(cursor)?;
        ensure!(
            step.kind == "review" && step.state == "planned",
            "review_prepare_state"
        );
        let (project, task, _) = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_review_context(&self.owner, cursor)?;
        let config = self
            .config
            .pipeline
            .as_ref()
            .context("pipeline config missing")?;
        let git = PipelineGit::new(&project.root)?;
        let diff = git.diff(&run.base_commit, &step.step_base).await?;
        let nonce = step.body["review_nonce"]
            .as_str()
            .context("review_nonce_invalid")?;
        let prompt = review::review_prompt(nonce, &task, &diff)?;
        ensure!(
            crate::execution::verification::hash(&prompt) == step.input_sha256,
            "review_input_changed"
        );
        let path =
            review_snapshot::snapshot_path(&config.work_root, &run.id, step.seq, step.attempt)?;
        if let Some(work) = &run.worktree {
            let work = std::path::Path::new(work);
            ensure!(
                !path.starts_with(work) && !work.starts_with(&path),
                "review_snapshot_changed"
            );
        }
        let tree =
            review_snapshot::rebuild(&git, &config.work_root, &path, &step.step_base).await?;
        Ok((
            StepInput {
                work: path,
                prompt,
                schema: REVIEW_SCHEMA.into(),
            },
            tree,
        ))
    }

    /// Materialize from the selected commit; retries delete and rebuild this private snapshot.
    pub async fn prepare_pipeline_review(
        &self,
        cursor: PipelineCursor,
    ) -> Result<Option<StepInput>> {
        let Ok(_boundary) = self.control_admission.try_lock() else {
            return Ok(None);
        };
        if !self.reviewer_ready()? {
            return Ok(None);
        }
        self.review_snapshot(&cursor)?;
        match self.prepare_review(&cursor).await {
            Ok((input, tree)) => {
                let recorded = self
                    .owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_review_preflight(&self.owner, &cursor, &tree);
                if let Err(error) = recorded {
                    self.review_failure(&cursor, &error, false)?;
                    return Ok(None);
                }
                Ok(Some(input))
            }
            Err(e) => {
                self.review_failure(&cursor, &e, false)?;
                Ok(None)
            }
        }
    }
    /// Launch with the fixed Reviewer schema/argv and the Agent's matching-cookie custody.
    pub async fn launch_pipeline_review(&self, cursor: PipelineCursor) -> Result<LaunchResult> {
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(LaunchResult::Waiting);
        };
        self.launch_pipeline_review_admitted(admission, cursor)
            .await
    }

    pub(super) async fn launch_pipeline_review_admitted(
        &self,
        admission: PipelineAdmission,
        mut cursor: PipelineCursor,
    ) -> Result<LaunchResult> {
        self.review_snapshot(&cursor)?;
        let (input, tree) = match self.prepare_review(&cursor).await {
            Ok(prepared) => prepared,
            Err(e) => {
                self.review_failure(&cursor, &e, false)?;
                return Ok(LaunchResult::Held);
            }
        };
        let recorded = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_review_preflight(&self.owner, &cursor, &tree);
        if let Err(e) = recorded {
            self.review_failure(&cursor, &e, false)?;
            return Ok(LaunchResult::Held);
        }
        cursor.step_version += 1;
        self.launch_pipeline_step_admitted(admission, cursor, input)
            .await
    }

    /// Decode only retained, scan-checked output after death and a second target-tree check.
    /// Reviews exist only in Task rounds, so the step stays exited until the round decision
    /// atomically adopts or holds it.
    pub async fn adopt_pipeline_round_review(&self, cursor: PipelineCursor) -> Result<bool> {
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(false);
        };
        self.adopt_pipeline_round_review_admitted(&admission, cursor)
            .await
    }

    pub(super) async fn adopt_pipeline_round_review_admitted(
        &self,
        _admission: &PipelineAdmission,
        cursor: PipelineCursor,
    ) -> Result<bool> {
        let (run, step) = self.review_snapshot(&cursor)?;
        ensure!(
            step.kind == "review" && step.state == "exited",
            "review_adoption_state"
        );
        let checked = async {
            let (project, _, threshold) = self
                .owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_review_context(&self.owner, &cursor)?;
            let config = self
                .config
                .pipeline
                .as_ref()
                .context("pipeline config missing")?;
            let path =
                review_snapshot::snapshot_path(&config.work_root, &run.id, step.seq, step.attempt)?;
            ensure!(
                step.body["death_confirmed"] == true,
                "review_exit_uncertified"
            );
            let tree = review_snapshot::verify(
                &PipelineGit::new(&project.root)?,
                &config.work_root,
                &path,
                &step.step_base,
            )
            .await
            .context("review_snapshot_changed")?;
            ensure!(
                step.body["snapshot_tree"] == tree,
                "review_snapshot_changed"
            );
            let attempt = config
                .work_root
                .join("runs")
                .join(&run.id)
                .join(format!("{}-{}", step.seq, step.attempt));
            ensure!(
                step.body["intent"]["attempt_dir"].as_str() == attempt.to_str(),
                "review_output_changed"
            );
            let bytes = review::output(&step, &attempt)?;
            if step.body["provider_outcome"] == "limit" {
                return Ok(None);
            }
            ensure!(step.body["exit"]["code"] == 0, "review_agent_failed");
            let mut decoded = VerdictDecoder::decode(&bytes, &config.clis.claude.model, threshold)?;
            ensure!(
                step.body["provider_outcome"] == "success",
                "review_agent_failed"
            );
            decoded["snapshot_tree"] = json!(tree);
            ensure!(
                step_body_fits(&staged_body(&step.body, &decoded))?,
                "review_storage_limit"
            );
            Ok::<_, anyhow::Error>(Some(decoded))
        }
        .await;
        match checked {
            Ok(Some(evidence)) => {
                let staged = self
                    .owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_stage_round_result(&self.owner, &cursor, &evidence);
                match staged {
                    Ok(()) => {
                        self.wake.notify_one();
                        Ok(true)
                    }
                    // A Store-side size refusal takes the same named hold, never a bare error.
                    Err(error) if error.to_string() == "review_storage_limit" => {
                        self.review_failure(&cursor, &error, true)?;
                        Ok(false)
                    }
                    Err(error) => Err(error),
                }
            }
            Ok(None) => {
                self.owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_record_limited(&self.owner, &cursor)?;
                self.wake.notify_one();
                Ok(false)
            }
            Err(e) => {
                self.review_failure(&cursor, &e, true)?;
                Ok(false)
            }
        }
    }
    fn review_failure(
        &self,
        cursor: &PipelineCursor,
        error: &anyhow::Error,
        exited: bool,
    ) -> Result<()> {
        let mut store = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?;
        // Lifecycle, retired-owner and CAS failures must never become review failures.
        store.pipeline_launch_snapshot(&self.owner, cursor)?;
        if let Some(hit) = error.downcast_ref::<SecretHit>() {
            store.pipeline_hold_secret(
                &self.owner,
                cursor,
                &json!({"pattern":hit.pattern,"offset_sha256":hit.offset_sha256}),
            )?;
        } else {
            let reason = review_failure_reason(error);
            if exited && matches!(reason, "verdict_schema" | "review_agent_failed") {
                store.pipeline_reject(&self.owner, cursor, reason)?;
            } else {
                store.pipeline_hold(&self.owner, cursor, reason, None)?;
            }
        }
        self.wake.notify_one();
        Ok(())
    }
}

fn review_failure_reason(error: &anyhow::Error) -> &'static str {
    if error
        .chain()
        .any(|cause| cause.to_string() == "review_snapshot_limit")
    {
        return "review_snapshot_limit";
    }
    let reasons = [
        "task_scope_unresolved",
        "verdict_schema",
        "review_envelope_mismatch",
        "review_model_mismatch",
        "review_snapshot_changed",
        "review_agent_failed",
        "review_output_changed",
        "diff_too_large",
        "review_storage_limit",
        "review_nonce_invalid",
        "review_nonce_collision",
        "review_nonce_reused",
        "review_input_changed",
        "review_snapshot_unsupported",
        "review_snapshot_limit",
        "review_prompt_too_large",
    ];
    error
        .chain()
        .find_map(|cause| reasons.iter().copied().find(|r| cause.to_string() == *r))
        .unwrap_or("review_validation_failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review budget failures retain their named reason through error context.
    #[test]
    fn b7_review_budget_reasons() {
        for reason in ["review_snapshot_limit", "review_prompt_too_large"] {
            let error = anyhow::anyhow!(reason).context("preflight context");
            assert_eq!(review_failure_reason(&error), reason);
        }
        let error = anyhow::anyhow!("review_snapshot_limit")
            .context("review_snapshot_changed")
            .context("preflight context");
        assert_eq!(review_failure_reason(&error), "review_snapshot_limit");
        assert_eq!(
            review_failure_reason(&anyhow::anyhow!("untrusted detail")),
            "review_validation_failed"
        );
    }
}
