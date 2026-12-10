//! Pipeline entry points share the control service's actual admission boundary.
mod executor;
mod publication;
mod recovery;
mod release;
mod retry;
mod review;
mod rounds;
mod schedule;
mod startup;
mod tests;
mod tick;
use super::Runtime;
use crate::{
    config::ExecutionMode,
    execution::pipeline::{LaunchResult, StepInput, StepLauncher},
    state::pipeline::PipelineCursor,
};
use anyhow::{Context, Result, ensure};
use std::sync::atomic::Ordering;
pub(super) use tick::{PipelineTick, RetainedPipelineStep};
use tokio::sync::OwnedMutexGuard;

struct PipelineAdmission(OwnedMutexGuard<()>);

impl Runtime {
    fn require_pipeline_mode(&self) -> Result<()> {
        ensure!(
            self.config.execution.mode == ExecutionMode::CliPipeline,
            "ExecutionModeMismatch"
        );
        Ok(())
    }

    fn try_pipeline_admission(&self) -> Result<Option<PipelineAdmission>> {
        let Ok(boundary) = self.control_admission.clone().try_lock_owned() else {
            return Ok(None);
        };
        self.require_pipeline_mode()?;
        Ok(self
            .service_running()
            .then_some(PipelineAdmission(boundary)))
    }

    /// One launch attempt; scheduling and process cancellation policy live upstream.
    pub async fn launch_pipeline_step(
        &self,
        cursor: PipelineCursor,
        input: StepInput,
    ) -> Result<LaunchResult> {
        self.require_pipeline_mode()?;
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(LaunchResult::Waiting);
        };
        self.launch_pipeline_step_admitted(admission, cursor, input)
            .await
    }

    async fn launch_pipeline_step_admitted(
        &self,
        admission: PipelineAdmission,
        cursor: PipelineCursor,
        input: StepInput,
    ) -> Result<LaunchResult> {
        StepLauncher::new(
            self.owner.clone(),
            self.config
                .pipeline
                .clone()
                .context("pipeline config missing")?,
            self.wake.clone(),
        )
        .launch(admission.0, cursor, input)
        .await
    }

    /// Rule G: progress is serialized with controls and revalidated in the Store tx.
    pub async fn record_pipeline_limit(&self, cursor: &PipelineCursor) -> Result<bool> {
        let Ok(_boundary) = self.control_admission.try_lock() else {
            return Ok(false);
        };
        if !self.service_running() || self.stopping.load(Ordering::SeqCst) {
            return Ok(false);
        }
        ensure!(
            self.config.execution.mode == ExecutionMode::CliPipeline,
            "ExecutionModeMismatch"
        );
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_record_limited(&self.owner, cursor)?;
        Ok(true)
    }
}
