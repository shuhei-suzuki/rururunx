//! Rule-G entry points; the scheduler selects steps, these methods perform one fenced action.
use super::PipelineAdmission;
use crate::execution::pipeline::{
    AdoptionChecker, LaunchResult, PipelineGit, SecretHit, StepInput, TaskWorkspace, adoption,
};
use crate::{
    runtime::Runtime,
    state::pipeline::{PipelineCursor, PipelineLaunch, PipelineRun, PipelineStep},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::path::{Path, PathBuf};

impl Runtime {
    fn executor_snapshot(&self, cursor: &PipelineCursor) -> Result<(PipelineRun, PipelineStep)> {
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_launch_snapshot(&self.owner, cursor)
    }
    pub(super) fn task_workspace(
        &self,
        run: &PipelineRun,
        step: &PipelineStep,
        project: &PipelineGit,
    ) -> Result<TaskWorkspace> {
        TaskWorkspace::for_project(
            project,
            &self
                .config
                .pipeline
                .as_ref()
                .context("pipeline config missing")?
                .work_root,
            Path::new(run.worktree.as_deref().context("Task worktree missing")?),
            run.branch.as_deref().context("Task branch missing")?,
            &step.step_base,
        )
    }

    pub(super) async fn task_materialization_absent(
        &self,
        git: &PipelineGit,
        run: &PipelineRun,
    ) -> Result<bool> {
        let path = Path::new(run.worktree.as_deref().context("Task worktree missing")?);
        let parent = path.parent().context("work parent missing")?;
        let branch = run.branch.as_deref().context("Task branch missing")?;
        let root = &self
            .config
            .pipeline
            .as_ref()
            .context("pipeline config missing")?
            .work_root;
        ensure!(
            path.starts_with(root) && path != root && parent.canonicalize()? == parent,
            "materialization_partial"
        );
        ensure!(
            branch.starts_with("rrx/")
                && branch.split('/').all(|part| !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))),
            "materialization_partial"
        );
        git.reject_tree_drivers(&run.base_commit).await?;
        let task_ref = format!("refs/heads/{branch}");
        git.require_direct_ref(&task_ref).await?;
        let task_commit = git.direct_branch_oid(&task_ref).await?;
        let registered = git.run(&["worktree", "list", "--porcelain", "-z"]).await?;
        let entry = format!("worktree {}", path.display());
        let present = registered
            .split(|byte| *byte == 0)
            .any(|field| field == entry.as_bytes());
        let missing = match std::fs::symlink_metadata(path) {
            Ok(_) => false,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => return Err(error.into()),
        };
        Ok(missing && task_commit.is_none() && !present)
    }
    fn executor_attempt(&self, step: &PipelineStep) -> Result<PathBuf> {
        ensure!(
            !step.run_id.is_empty()
                && step
                    .run_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "invalid run component"
        );
        let expected = self
            .config
            .pipeline
            .as_ref()
            .context("pipeline config missing")?
            .work_root
            .join("runs")
            .join(&step.run_id)
            .join(format!("{}-{}", step.seq, step.attempt));
        ensure!(
            step.body["intent"]["attempt_dir"].as_str() == expected.to_str(),
            "output_evidence_changed"
        );
        Ok(expected)
    }
    /// The Executor consumes operator text and policy scopes; no arbitrary executable or argv.
    pub async fn launch_pipeline_executor(
        &self,
        cursor: PipelineCursor,
        prompt: Vec<u8>,
    ) -> Result<LaunchResult> {
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(LaunchResult::Waiting);
        };
        self.launch_pipeline_executor_admitted(admission, cursor, prompt)
            .await
    }

    pub(super) async fn launch_pipeline_executor_admitted(
        &self,
        admission: PipelineAdmission,
        cursor: PipelineCursor,
        prompt: Vec<u8>,
    ) -> Result<LaunchResult> {
        let (run, step) = self.executor_snapshot(&cursor)?;
        ensure!(
            step.state == "planned" && matches!(step.kind.as_str(), "implement" | "fix"),
            "Executor launch state changed"
        );
        self.launch_pipeline_step_admitted(
            admission,
            cursor,
            StepInput {
                work: run.worktree.context("Task worktree missing")?.into(),
                prompt,
                schema: String::new(),
            },
        )
        .await
    }

    /// Records SHA/tree before ref-CAS; resumed committed steps use only that recorded identity.
    pub async fn adopt_pipeline_executor(&self, cursor: PipelineCursor) -> Result<bool> {
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(false);
        };
        self.adopt_pipeline_executor_admitted(&admission, cursor)
            .await
    }

    pub(super) async fn adopt_pipeline_executor_admitted(
        &self,
        _admission: &PipelineAdmission,
        mut cursor: PipelineCursor,
    ) -> Result<bool> {
        let (run, mut step) = self.executor_snapshot(&cursor)?;
        ensure!(
            matches!(step.kind.as_str(), "implement" | "fix")
                && matches!(step.state.as_str(), "exited" | "committed"),
            "Executor adoption state changed"
        );
        let result = async {
            let (project, scope, _) = self
                .owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_executor_context(&self.owner, &cursor)?;
            if step.state == "exited" && step.body["provider_outcome"] == "limit" {
                self.owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_record_limited(&self.owner, &cursor)
                    .context("pipeline_progress_write_failed")?;
                return Ok(false);
            }
            let git = PipelineGit::for_project(&project).await?;
            let work = self.task_workspace(&run, &step, &git)?;
            let attempt = self.executor_attempt(&step)?;
            adoption::evidence(&step, &attempt)?;
            if step.state == "exited" {
                let candidate = AdoptionChecker::build(&work, &step, &scope, &attempt).await?;
                self.owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_record_commit(
                        &self.owner,
                        &cursor,
                        &candidate.commit,
                        &candidate.tree,
                        &candidate.evidence,
                    )
                    .context("pipeline_progress_write_failed")?;
                cursor.step_version += 1;
                step = self
                    .executor_snapshot(&cursor)
                    .context("pipeline_progress_write_failed")?
                    .1;
            }
            adoption::diff_evidence(&step, &attempt)?;
            AdoptionChecker::finish(&work, &step).await?;
            // Re-read retained output even when resuming after the ref update.
            adoption::evidence(&step, &attempt)?;
            self.owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_adopt(
                    &self.owner,
                    &cursor,
                    &json!({"commit":step.result_commit,"tree":step.result_tree}),
                )
                .context("pipeline_progress_write_failed")?;
            Ok::<_, anyhow::Error>(true)
        }
        .await;
        match result {
            Ok(adopted) => {
                self.wake.notify_one();
                Ok(adopted)
            }
            Err(error) => {
                if error.to_string() == "pipeline_progress_write_failed" {
                    return Err(error);
                }
                let mut store = self
                    .owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?;
                store.pipeline_launch_snapshot(&self.owner, &cursor)?;
                if let Some(evidence) = secret_evidence(&error) {
                    store.pipeline_hold_secret(&self.owner, &cursor, &evidence)?;
                    return Ok(false);
                }
                // Never copy tool output or a matching secret into the database.
                let reason = error
                    .chain()
                    .map(ToString::to_string)
                    .find(|s| {
                        [
                            "agent_commit",
                            "scope_violation",
                            "protected_path",
                            "no_change",
                            "agent_failed",
                            "secret_detected",
                            "git_control_changed",
                            "git_driver_declared",
                            "ref_moved",
                            "output_evidence_changed",
                            "diff_too_large",
                            "task_scope_unresolved",
                        ]
                        .contains(&s.as_str())
                    })
                    .unwrap_or_else(|| "executor_validation_failed".into());
                if step.state == "exited"
                    && [
                        "agent_commit",
                        "scope_violation",
                        "protected_path",
                        "no_change",
                        "agent_failed",
                    ]
                    .contains(&reason.as_str())
                {
                    store.pipeline_reject(&self.owner, &cursor, &reason)?;
                } else {
                    store.pipeline_hold(&self.owner, &cursor, &reason, None)?;
                }
                Ok(false)
            }
        }
    }

    /// Resets only the bound worktree after certified death, then verifies the saved controls.
    pub async fn initialize_pipeline_executor(&self, cursor: &PipelineCursor) -> Result<bool> {
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(false);
        };
        self.initialize_pipeline_executor_admitted(&admission, cursor)
            .await
    }

    pub(super) async fn initialize_pipeline_executor_admitted(
        &self,
        _admission: &PipelineAdmission,
        cursor: &PipelineCursor,
    ) -> Result<bool> {
        let context = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_executor_initialization(&self.owner, cursor)?;
        let Some((run, step, project, controls)) = context else {
            self.wake.notify_one();
            return Ok(false);
        };
        let git = PipelineGit::for_project(&project).await?;
        let work = self.task_workspace(&run, &step, &git)?;
        let controls = serde_json::from_value(controls)?;
        work.initialize(&controls).await?;
        Ok(true)
    }

    /// Materializes a new prepare once; recovery accepts complete state and holds partial state.
    pub async fn prepare_pipeline_task(&self, cursor: PipelineCursor) -> Result<bool> {
        let Some(admission) = self.try_pipeline_admission()? else {
            return Ok(false);
        };
        self.prepare_pipeline_task_admitted(&admission, cursor)
            .await
    }

    pub(super) async fn prepare_pipeline_task_admitted(
        &self,
        _admission: &PipelineAdmission,
        mut cursor: PipelineCursor,
    ) -> Result<bool> {
        let (run, step) = self.executor_snapshot(&cursor)?;
        ensure!(
            step.kind == "prepare" && matches!(step.state.as_str(), "planned" | "running"),
            "prepare state changed"
        );
        let project = self
            .owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .project(run.project_id)?
            .context("Project missing")?;
        let work_path = Path::new(run.worktree.as_deref().context("Task worktree missing")?);
        let branch = run.branch.as_deref().context("Task branch missing")?;
        let fresh = step.state == "planned";
        if fresh {
            let started = self
                .owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_begin_launch(
                    &self.owner,
                    &cursor,
                    None,
                    None,
                    &json!({"worktree":work_path,"branch":branch}),
                )?;
            if started != PipelineLaunch::Started {
                return Ok(false);
            }
            cursor.step_version += 1;
        }
        let result = async {
            let git = PipelineGit::for_project(&project).await?;
            let journals = self
                .owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_goal_view(run.goal_id)?
                .journals;
            let create = journals
                .iter()
                .find(|j| j.kind == "goal_create")
                .context("Goal journal missing")?;
            let goal_ref = format!("refs/heads/rrx/goal/{}", run.goal_id);
            ensure!(
                create.ref_name == goal_ref && create.project_id == run.project_id,
                "Goal journal mismatch"
            );
            git.require_direct_ref(&goal_ref).await?;
            let observed = git.direct_branch_oid(&goal_ref).await?;
            let settle = |commit: &str| -> Result<()> {
                self.owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_release_settle(
                        &self.owner,
                        &cursor,
                        &create.id,
                        create.version,
                        commit,
                    )
                    .context("pipeline_progress_write_failed")
            };
            let needs_goal_ref = if create.state == "pending" {
                ensure!(
                    create.body["creator_run_id"] == run.id && create.new_commit == run.base_commit,
                    "Goal journal mismatch"
                );
                if let Some(commit) = observed.as_deref() {
                    ensure!(commit == create.new_commit, "ref_moved");
                    settle(commit)?;
                }
                observed.is_none()
            } else {
                ensure!(
                    create.state == "done" && observed.as_deref() == Some(&run.base_commit),
                    "ref_moved"
                );
                false
            };
            let absent = self.task_materialization_absent(&git, &run).await?;
            ensure!(!fresh || absent, "materialization_partial");
            if !fresh && absent {
                anyhow::bail!("prepare_absent");
            }
            if needs_goal_ref {
                ensure!(fresh, "materialization_partial");
                let update = git
                    .update_goal_ref(
                        &goal_ref,
                        &create.old_commit,
                        &create.new_commit,
                        || async {
                            git.verify_project_repository(&project).await?;
                            ensure!(!git.branch_in_use(&goal_ref).await?, "Goal branch in use");
                            self.owner
                                .store
                                .lock()
                                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                                .pipeline_goal_create_recheck(&self.owner, &cursor, create)?;
                            Ok(true)
                        },
                    )
                    .await;
                // A missing receipt does not prove that Git skipped the update.
                git.verify_project_repository(&project).await?;
                let observed = git.direct_branch_oid(&goal_ref).await?;
                if observed.as_deref() != Some(&create.new_commit) {
                    update?;
                    anyhow::bail!("ref_moved");
                }
                settle(&create.new_commit)?;
            }
            if absent {
                ensure!(fresh, "prepare_absent");
                git.run(&[
                    "worktree",
                    "add",
                    "--no-checkout",
                    "-b",
                    branch,
                    work_path.to_str().context("work path encoding")?,
                    &run.base_commit,
                ])
                .await?;
            }
            let work = self.task_workspace(&run, &step, &git)?;
            work.identity().await?;
            work.git.reject_drivers(&step.step_base).await?;
            if absent {
                ensure!(work.ref_value().await? == run.base_commit, "ref_moved");
                work.git
                    .run(&["read-tree", "--reset", "-u", &run.base_commit])
                    .await?;
            }
            work.clean_at(&run.base_commit).await?;
            let controls = work.controls().await?;
            self.owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_adopt(&self.owner, &cursor, &json!({"controls":controls}))
                .context("pipeline_progress_write_failed")?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(error) = result {
            if error.to_string() == "pipeline_progress_write_failed" {
                return Err(error);
            }
            if error.to_string() == "prepare_absent" {
                self.owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .pipeline_prepare_absent(&self.owner, &cursor)?;
                return Ok(false);
            }
            let reason = if error.to_string() == "git_driver_declared" {
                "git_driver_declared"
            } else {
                "materialization_partial"
            };
            self.owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_hold(&self.owner, &cursor, reason, None)?;
            return Ok(false);
        }
        self.wake.notify_one();
        Ok(true)
    }
}
fn secret_evidence(error: &anyhow::Error) -> Option<serde_json::Value> {
    let hit = error.downcast_ref::<SecretHit>()?;
    let file = error
        .chain()
        .map(ToString::to_string)
        .find(|s| {
            [
                "prompt.md",
                "diff.patch",
                "stdout.jsonl",
                "stderr.log",
                "last.md",
            ]
            .contains(&s.as_str())
        })
        .unwrap_or_else(|| "output".into());
    Some(json!({"pattern":hit.pattern,"file":file,"offset_sha256":hit.offset_sha256}))
}
