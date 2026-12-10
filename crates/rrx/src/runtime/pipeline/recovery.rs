//! Authenticated recovery of a single held pipeline attempt.
use super::{Runtime, startup::saved_launch};
use crate::{
    config::ExecutionMode,
    domain::{Project, ProjectId},
    execution::pipeline::{PipelineGit, PipelineTestRunner, review_snapshot},
    runtime::control::{ControlResponse, HumanIngress, PipelineRecoveryRefusal},
    state::{
        pipeline::{
            PipelineJournal, PipelineRecoveryEvidence, PipelineRecoveryJournal,
            PipelineRecoveryPreflight, PipelineRecoveryRequest, PipelineRun, PipelineStep,
            RecoveryWorkspace,
        },
        snapshot_changed,
    },
};
use anyhow::{Context, Result, ensure};
use rrx_process_tracker::{Limits, discover_launched};
use serde_json::json;
use std::path::Path;
use uuid::Uuid;

impl Runtime {
    pub(in crate::runtime) async fn recover_pipeline_control(
        &self,
        ingress: &HumanIngress,
        request: PipelineRecoveryRequest,
    ) -> Result<ControlResponse> {
        let id = request.request_id;
        if self.config.execution.mode != ExecutionMode::CliPipeline {
            return Ok(refusal(
                id,
                PipelineRecoveryRefusal::ExecutionModeMismatch,
                Vec::new(),
            ));
        }
        let store = || {
            self.owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))
        };
        if let Some(receipt) = store()?.pipeline_recovery_ack(&self.owner, ingress, &request)? {
            return Ok(ControlResponse::PipelineRecovered { receipt });
        }

        let _admission = self.control_admission.lock().await;
        let preflight = store()?.pipeline_recovery_preflight(&self.owner, ingress, &request);
        let (run, step, journal) = match preflight {
            Ok(PipelineRecoveryPreflight::Replayed(receipt)) => {
                return Ok(ControlResponse::PipelineRecovered { receipt });
            }
            Ok(PipelineRecoveryPreflight::Pending { run, step, journal }) => (run, step, journal),
            Err(error) => return Ok(precondition_refusal(id, &error)),
        };
        let retry = request.then_action == "retry";
        if !self.service_running() || (retry && self.check_pipeline_currency().is_err()) {
            return Ok(refusal(
                id,
                PipelineRecoveryRefusal::RuntimeUnavailable,
                Vec::new(),
            ));
        }
        if self.pipeline_custody_in_flight(run.goal_id).await {
            return Ok(refusal(
                id,
                PipelineRecoveryRefusal::DiscoveryIncomplete,
                Vec::new(),
            ));
        }
        if let Err((reason, pids)) = check_process(&step).await {
            return Ok(refusal(id, reason, pids));
        }

        let agent_diff = if retry {
            let workspace = match store()?.pipeline_recovery_workspace(&self.owner, &request) {
                Ok(workspace) => workspace,
                Err(error) => return Ok(precondition_refusal(id, &error)),
            };
            match self.verify_recovery_workspace(&run, &step, workspace).await {
                Ok(diff) => diff,
                Err(_) => {
                    return Ok(refusal(
                        id,
                        PipelineRecoveryRefusal::WorkspaceUnverified,
                        Vec::new(),
                    ));
                }
            }
        } else {
            None
        };
        let journal = match journal {
            Some(journal) => match self.observe_recovery_ref(&run, &journal).await {
                Ok(observed) => Some(observed),
                Err(_) => {
                    return Ok(refusal(
                        id,
                        PipelineRecoveryRefusal::RefUnverified,
                        Vec::new(),
                    ));
                }
            },
            None => None,
        };
        let evidence = PipelineRecoveryEvidence {
            discovery_complete: true,
            matching_processes: 0,
            workspace_verified: retry,
            journal,
            body: json!({"process": if step.cookie.is_some() { "cookie_discovery" } else { "no_launch" }}),
            agent_diff,
        };
        let receipt = match store()?.pipeline_recover(&self.owner, ingress, &request, &evidence) {
            Ok(receipt) => receipt,
            Err(error) => return Ok(precondition_refusal(id, &error)),
        };
        self.wake.notify_one();
        Ok(ControlResponse::PipelineRecovered { receipt })
    }

    fn recovery_project(&self, id: ProjectId) -> Result<Project> {
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .project(id)?
            .context("recovery Project missing")
    }

    async fn verify_recovery_workspace(
        &self,
        run: &PipelineRun,
        step: &PipelineStep,
        workspace: RecoveryWorkspace,
    ) -> Result<Option<Vec<u8>>> {
        if step.kind == "release" {
            return Ok(None);
        }
        let project = self.recovery_project(run.project_id)?;
        let git = PipelineGit::for_project(&project).await?;
        let config = self
            .config
            .pipeline
            .as_ref()
            .context("pipeline config missing")?;
        match workspace {
            RecoveryWorkspace::Executor(controls) => {
                self.task_workspace(run, step, &git)?
                    .initialize(&serde_json::from_value(controls)?)
                    .await?;
            }
            RecoveryWorkspace::Test(profile) => {
                // A recovery and the retained cleanup sweep must never rebuild/remove the same checkout concurrently.
                let _cleanup = self.pipeline_cleanup_sweep.try_lock()?;
                let checkout = PipelineTestRunner::checkout(config, step)?;
                if let Some(work) = run.worktree.as_deref().map(Path::new) {
                    let work = crate::config::resolve_protected_path(work)?;
                    ensure!(
                        !checkout.starts_with(&work) && !work.starts_with(&checkout),
                        "test checkout overlaps Task worktree"
                    );
                }
                PipelineTestRunner::remove_from_git(&git, config, step).await?;
                let mut probe = step.clone();
                probe.state = "planned".into();
                probe.cookie = None;
                PipelineTestRunner::prepare(&self.owner, config, run, &probe, *profile).await?;
            }
            RecoveryWorkspace::Other if step.kind == "prepare" => {
                ensure!(
                    self.task_materialization_absent(&git, run).await?,
                    "materialization_partial"
                );
            }
            RecoveryWorkspace::Other => {
                ensure!(
                    matches!(step.kind.as_str(), "review" | "confirm"),
                    "invalid recovery workspace"
                );
                let path = review_snapshot::snapshot_path(
                    &config.work_root,
                    &run.id,
                    step.seq,
                    step.attempt,
                )?;
                if let Some(work) = run.worktree.as_deref().map(Path::new) {
                    ensure!(
                        !path.starts_with(work) && !work.starts_with(&path),
                        "review_snapshot_changed"
                    );
                }
                let diff = git.diff(&run.base_commit, &step.step_base).await?;
                review_snapshot::rebuild(&git, &config.work_root, &path, &step.step_base).await?;
                return Ok(Some(diff));
            }
        }
        Ok(None)
    }

    async fn observe_recovery_ref(
        &self,
        run: &PipelineRun,
        journal: &PipelineJournal,
    ) -> Result<PipelineRecoveryJournal> {
        let git = PipelineGit::for_project(&self.recovery_project(run.project_id)?).await?;
        git.require_direct_ref(&journal.ref_name).await?;
        let observed = git.direct_branch_oid(&journal.ref_name).await?;
        let observed_commit = match observed {
            Some(oid) => oid,
            None if journal.kind == "goal_create" => journal.old_commit.clone(),
            None => anyhow::bail!("recovery release ref missing"),
        };
        ensure!(
            observed_commit == journal.old_commit || observed_commit == journal.new_commit,
            "recovery ref unexpected"
        );
        if observed_commit == journal.old_commit {
            git.verify_ref_before_abort(&journal.ref_name, &journal.old_commit)
                .await?;
        }
        Ok(PipelineRecoveryJournal {
            id: journal.id.clone(),
            version: journal.version,
            observed_commit,
        })
    }
}

async fn check_process(
    step: &PipelineStep,
) -> std::result::Result<(), (PipelineRecoveryRefusal, Vec<u32>)> {
    let incomplete = || (PipelineRecoveryRefusal::DiscoveryIncomplete, Vec::new());
    if step.cookie.is_none() {
        if step.pid.is_none()
            && step.birth.is_none()
            && (matches!(step.kind.as_str(), "prepare" | "release")
                || step.body["death_confirmed"] == true)
        {
            return Ok(());
        }
        return Err(incomplete());
    }
    let (cookie, launch) = saved_launch(step).map_err(|_| incomplete())?;
    let found =
        tokio::task::spawn_blocking(move || discover_launched(&cookie, Limits::default(), &launch))
            .await
            .map_err(|_| incomplete())?
            .map_err(|_| incomplete())?;
    if !found.processes.is_empty() {
        let pids = found
            .processes
            .iter()
            .map(|p| p.identity().pid)
            .take(16)
            .collect();
        Err((PipelineRecoveryRefusal::ProcessAlive, pids))
    } else if found.coverage.limited() {
        let pids = found.unconfirmed.iter().map(|p| p.pid).take(16).collect();
        Err((PipelineRecoveryRefusal::DiscoveryIncomplete, pids))
    } else {
        Ok(())
    }
}

fn refusal(request_id: Uuid, reason: PipelineRecoveryRefusal, pids: Vec<u32>) -> ControlResponse {
    ControlResponse::PipelineRecoveryRefused {
        request_id,
        reason,
        pids,
    }
}

fn precondition_refusal(id: Uuid, error: &anyhow::Error) -> ControlResponse {
    let reason = if snapshot_changed(error) {
        PipelineRecoveryRefusal::SnapshotChanged
    } else if error
        .chain()
        .any(|cause| cause.to_string() == "task_scope_unresolved")
    {
        PipelineRecoveryRefusal::TaskScopeUnresolved
    } else {
        PipelineRecoveryRefusal::Precondition
    };
    refusal(id, reason, Vec::new())
}
