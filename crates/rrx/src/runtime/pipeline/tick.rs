//! Select and execute at most one persisted change per pipeline sweep.
use super::{PipelineAdmission, Runtime};
use crate::{
    domain::{GoalId, GoalState},
    execution::pipeline::{LaunchResult, PipelineGit, StepCustody},
    runtime::stop::{ShutdownPending, ShutdownSite},
    state::pipeline::{PipelineCursor, schedule::PipelineSelectedStep},
};
use anyhow::{Result, bail};
use std::time::Duration;

#[derive(Default)]
pub(in crate::runtime) struct PipelineTick {
    after_goal: Option<GoalId>,
    after_run: Option<String>,
}

pub(in crate::runtime) struct RetainedPipelineStep {
    goal: GoalId,
    custody: StepCustody,
}

impl Runtime {
    pub(in crate::runtime) async fn pipeline_tick(&self, tick: &mut PipelineTick) -> Result<()> {
        self.reap_pipeline_custody().await?;
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(());
        };
        if self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_reconcile_limit_probe(&self.owner)?
        {
            return Ok(());
        }
        let selected = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_next_step(&self.owner, tick.after_run.as_deref())?;
        tick.after_run = selected.as_ref().map(|next| next.cursor.run_id.clone());
        if let Some(selected) = selected {
            return self.dispatch_pipeline_step(admission, selected).await;
        }
        self.claim_next_pipeline_run_admitted(&admission, &mut tick.after_goal)
            .await?;
        Ok(())
    }

    async fn dispatch_pipeline_step(
        &self,
        admission: PipelineAdmission,
        selected: PipelineSelectedStep,
    ) -> Result<()> {
        let PipelineSelectedStep {
            cursor,
            goal,
            goal_state,
            run_kind,
            step,
        } = selected;
        if goal_state == GoalState::Cancelled {
            if let Some(retained) = self
                .pipeline_custody
                .lock()
                .await
                .as_ref()
                .filter(|step| step.goal == goal)
            {
                retained.custody.request_stop();
                return Ok(());
            }
            if step.state == "running" {
                match step.kind.as_str() {
                    "release" => {
                        self.release_pipeline_task_admitted(&admission, cursor)
                            .await?;
                        return Ok(());
                    }
                    "prepare" if self.settle_cancelled_creation(&cursor).await? => {
                        return Ok(());
                    }
                    _ => {}
                }
            }
            self.owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_cancel_run(&self.owner, &cursor, None)?;
            self.wake.notify_one();
            return Ok(());
        }
        match (step.state.as_str(), step.kind.as_str()) {
            ("interrupted" | "limited", _) => {
                self.retry_pipeline_step_admitted(&admission, cursor)
                    .await?;
            }
            ("planned" | "running", "prepare") => {
                self.prepare_pipeline_task_admitted(&admission, cursor)
                    .await?;
            }
            ("planned" | "running", "release") => {
                self.release_pipeline_task_admitted(&admission, cursor)
                    .await?;
            }
            ("adopted", "prepare") => {
                self.owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_plan_implementation(&self.owner, &cursor)?;
                self.wake.notify_one();
            }
            ("adopted", "implement" | "fix") => {
                self.plan_pipeline_round_test_admitted(&admission, cursor)?;
                self.wake.notify_one();
            }
            ("exited" | "committed", "implement" | "fix") => {
                self.adopt_pipeline_executor_admitted(&admission, cursor)
                    .await?;
            }
            ("exited", "test" | "review" | "confirm")
                if step.body["round_result_validated"] == true =>
            {
                self.decide_pipeline_round_admitted(&admission, cursor)
                    .await?;
            }
            ("exited", "test") => {
                self.adopt_test_result_admitted(&admission, cursor, run_kind == "task")
                    .await?;
            }
            ("exited", "review") => {
                self.adopt_pipeline_round_review_admitted(&admission, cursor)
                    .await?;
            }
            ("exited", "confirm") => {
                self.adopt_pipeline_confirm_admitted(&admission, cursor)
                    .await?;
            }
            ("planned", kind) => {
                let mut retained = self.pipeline_custody.lock().await;
                if retained.is_some() {
                    return Ok(());
                }
                let result = match kind {
                    "implement" => {
                        let prompt = self
                            .owner
                            .store
                            .lock()
                            .map_err(|_| anyhow::anyhow!("state poisoned"))?
                            .pipeline_implementation_prompt(&self.owner, &cursor)?;
                        let Some(prompt) = prompt else {
                            return Ok(());
                        };
                        self.launch_pipeline_executor_admitted(admission, cursor, prompt)
                            .await?
                    }
                    "fix" => self.launch_pipeline_fix_admitted(admission, cursor).await?,
                    "test" => {
                        self.launch_pipeline_test_admitted(admission, cursor)
                            .await?
                    }
                    "review" => {
                        self.launch_pipeline_review_admitted(admission, cursor)
                            .await?
                    }
                    "confirm" => {
                        self.launch_pipeline_confirm_admitted(admission, cursor)
                            .await?
                    }
                    _ => bail!("pipeline launch action invalid"),
                };
                if let LaunchResult::Started(custody) = result {
                    *retained = Some(RetainedPipelineStep { goal, custody });
                }
            }
            _ => bail!("pipeline step action invalid"),
        }
        Ok(())
    }

    /// Observe a prepare that might already have created the Goal ref.
    async fn settle_cancelled_creation(&self, cursor: &PipelineCursor) -> Result<bool> {
        let context = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_cancelled_creation(&self.owner, cursor)?;
        let Some((project, journal)) = context else {
            return Ok(false);
        };
        let git = PipelineGit::for_project(&project).await?;
        git.require_direct_ref(&journal.ref_name).await?;
        let observed = git.direct_branch_oid(&journal.ref_name).await?;
        if observed.is_none() {
            git.verify_ref_before_abort(&journal.ref_name, &journal.old_commit)
                .await?;
        }
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_release_settle(
                &self.owner,
                cursor,
                &journal.id,
                journal.version,
                observed.as_deref().unwrap_or(&journal.old_commit),
            )?;
        self.wake.notify_one();
        Ok(true)
    }

    async fn reap_pipeline_custody(&self) -> Result<()> {
        let mut retained = self.pipeline_custody.lock().await;
        if retained
            .as_ref()
            .is_some_and(|step| step.custody.is_finished())
        {
            retained
                .take()
                .expect("finished custody")
                .custody
                .wait()
                .await?;
        }
        Ok(())
    }

    pub(super) async fn pipeline_custody_in_flight(&self, goal: GoalId) -> bool {
        self.pipeline_custody
            .lock()
            .await
            .as_ref()
            .is_some_and(|retained| retained.goal == goal && !retained.custody.is_finished())
    }

    // The launch path retains this mutex until the monitor has been registered,
    // including the handoff after StepLauncher releases control admission.
    pub(in crate::runtime) async fn request_pipeline_stop(&self, goal: Option<GoalId>) {
        let retained = self.pipeline_custody.lock().await;
        if let Some(step) = retained
            .as_ref()
            .filter(|step| goal.is_none_or(|goal| goal == step.goal))
        {
            step.custody.request_stop();
        }
    }

    pub(in crate::runtime) async fn join_pipeline_custody(&self) -> Result<()> {
        let mut retained = self.pipeline_custody.lock().await;
        let Some(step) = retained.as_mut() else {
            return Ok(());
        };
        step.custody.request_stop();
        let result = tokio::time::timeout(Duration::from_secs(5), step.custody.join())
            .await
            .map_err(|_| ShutdownPending::at(ShutdownSite::PipelineSteps))?;
        retained.take();
        result
    }
}
