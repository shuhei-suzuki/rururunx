//! Evidence collection before a terminal attempt can be retried.
use super::{PipelineAdmission, Runtime};
use crate::{
    execution::pipeline::PipelineGit,
    state::pipeline::{PipelineCursor, retry::AutomaticRetryEvidence},
};
use anyhow::{Context, Result, ensure};

impl Runtime {
    pub(super) async fn retry_pipeline_step_admitted(
        &self,
        admission: &PipelineAdmission,
        cursor: PipelineCursor,
    ) -> Result<()> {
        let (run, step) = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_launch_snapshot(&self.owner, &cursor)?;
        ensure!(
            matches!(step.state.as_str(), "interrupted" | "limited") && step.attempt < 16,
            "pipeline retry source changed"
        );
        let workspace = match step.kind.as_str() {
            "implement" | "fix" => match self
                .initialize_pipeline_executor_admitted(admission, &cursor)
                .await
            {
                Ok(true) => Ok(None),
                Ok(false) => return Ok(()),
                Err(error) => Err(error),
            },
            "review" | "confirm" => {
                async {
                    let project = self
                        .owner
                        .store
                        .lock()
                        .map_err(|_| anyhow::anyhow!("state poisoned"))?
                        .project(run.project_id)?
                        .context("pipeline Project missing")?;
                    let git = PipelineGit::for_project(&project).await?;
                    Ok(Some(git.diff(&run.base_commit, &step.step_base).await?))
                }
                .await
            }
            // The next prepare rechecks materialization and each test has its own checkout.
            "prepare" | "test" => Ok(None),
            _ => anyhow::bail!("pipeline retry action invalid"),
        };
        let evidence = match &workspace {
            Ok(diff) => AutomaticRetryEvidence::Verified {
                agent_diff: diff.as_deref(),
            },
            Err(_) => AutomaticRetryEvidence::WorkspaceUnverified,
        };
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_plan_automatic_retry(&self.owner, &cursor, evidence)?;
        self.wake.notify_one();
        Ok(())
    }
}
