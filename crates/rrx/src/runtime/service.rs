//! Retained control-service event loop. It publishes routing/readiness attention,
//! never a native phase, prepared owner, success or reconstructed Driver.
use super::{
    Runtime,
    pipeline::PipelineTick,
    stop::{ShutdownPending, ShutdownSite},
};
use anyhow::{Result, ensure};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
struct Running(Arc<AtomicBool>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Runtime {
    pub(super) fn check_pipeline_currency(&self) -> Result<()> {
        let result = crate::execution::pipeline::CliQualifier::current(
            &self.owner,
            self.config
                .pipeline
                .as_ref()
                .expect("validated pipeline config"),
        );
        if result.is_err() {
            *self
                .pipeline_qualification_error
                .lock()
                .map_err(|_| anyhow::anyhow!("pipeline status poisoned"))? =
                Some("pipeline_qualification_stale".into());
        }
        result
    }
    pub(super) fn observe_task_drivers(&self) -> Result<usize> {
        #[cfg(test)]
        {
            let hook = self
                .before_service_reconcile
                .lock()
                .expect("test service seam")
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        let pending = self._drivers.observe_finished()?;
        for plan in self._drivers.pending_preparations()? {
            // Held advances do not detach jobs, release capacity or authorize a
            // retry. Stop/panic/uncertain rows keep the SAME plan in slot custody.
            self.owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .reconcile_driver_preparation(&plan)?;
        }
        for exit in self._drivers.pending_exits()? {
            let publication = self
                .owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .record_driver_exit(&exit)?;
            self._drivers.acknowledge_exit(&exit, &publication)?;
        }
        Ok(pending + self._drivers.retained_preparations()?)
    }
    /// Start exactly once on the existing owner. Missing native binding stays a
    /// named durable hold; the service does not instantiate another owner epoch.
    pub async fn start(self: &Arc<Self>) -> Result<()> {
        self.qualify_pipeline_startup().await?;
        self.start_qualified_service().await
    }

    pub(crate) async fn qualify_pipeline_startup(&self) -> Result<()> {
        if self.config.execution.mode == crate::config::ExecutionMode::CliPipeline {
            ensure!(
                !self.started.load(Ordering::SeqCst),
                "Runtime already started"
            );
            crate::execution::pipeline::CliQualifier::qualify(
                &self.owner,
                self.config
                    .pipeline
                    .as_ref()
                    .expect("validated pipeline config"),
            )
            .await?;
        }
        Ok(())
    }

    /// Starts the service only after current-epoch qualification has completed.
    pub(crate) async fn start_qualified_service(self: &Arc<Self>) -> Result<()> {
        self.start_service(true).await
    }

    // The component fixtures advance their own exact cursors through the public entry points.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) async fn start_pipeline_fixture(self: &Arc<Self>) -> Result<()> {
        self.start_service(false).await
    }

    async fn start_service(self: &Arc<Self>, dispatch_pipeline: bool) -> Result<()> {
        if self.config.execution.mode == crate::config::ExecutionMode::CliPipeline {
            self.check_pipeline_currency()?;
        }
        let _admission = self.control_admission.lock().await;
        ensure!(
            !self.stopping.load(Ordering::SeqCst),
            "Runtime already stopping"
        );
        let mut slot = self.supervisor.lock().await;
        ensure!(
            slot.is_none() && !self.started.load(Ordering::SeqCst),
            "Runtime already started"
        );
        if self.config.execution.mode == crate::config::ExecutionMode::CliPipeline {
            if dispatch_pipeline {
                self.reconcile_pipeline_startup().await?;
            }
            self.owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_take_over_test_cleanup(&self.owner)?;
        }
        self.started.store(true, Ordering::SeqCst);
        self.pipeline_dispatch_enabled
            .store(dispatch_pipeline, Ordering::SeqCst);
        let retained = Arc::downgrade(self);
        let running = self.running.clone();
        running.store(true, Ordering::SeqCst);
        *slot = Some(tokio::spawn(async move {
            let _running = Running(running);
            let mut sequence = 0;
            let mut backoff = 0;
            let mut pipeline_tick = PipelineTick::default();
            loop {
                let Some(runtime) = retained.upgrade() else {
                    return Ok(());
                };
                #[cfg(test)]
                super::stop::park::wait(runtime.owner.state_path());
                if runtime.stopping.load(Ordering::SeqCst) {
                    return Ok(());
                }
                if runtime.config.execution.mode == crate::config::ExecutionMode::CliPipeline {
                    if let Err(error) = runtime.check_pipeline_currency() {
                        runtime.request_pipeline_stop(None).await;
                        return Err(error);
                    }
                    if runtime.sweep_pipeline_test_cleanup().await.is_err() {
                        eprintln!("test cleanup sweep failed: class=cleanup_sweep");
                    }
                    if dispatch_pipeline && runtime.pipeline_tick(&mut pipeline_tick).await.is_err()
                    {
                        eprintln!("pipeline sweep failed: class=pipeline_tick");
                    }
                    let wake = runtime.wake.clone();
                    drop(runtime);
                    tokio::select! { () = wake.notified() => {}, () = tokio::time::sleep(Duration::from_millis(250)) => {} }
                    continue;
                }
                let (next, more) = runtime
                    .owner
                    .store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("state poisoned"))?
                    .reconcile_runtime_attention(
                        runtime.owner.instance_id(),
                        runtime.owner.epoch(),
                        sequence,
                    )?;
                sequence = next;
                let pending = runtime.phases.reconcile_pending()?;
                let nonsuccess_pending = runtime.phase_dispatcher.reconcile_nonsuccess()?;
                let (success_actions, success_releases, mut success_pending) =
                    runtime.phase_dispatcher.reconcile_success()?.into_actions();
                for release in success_releases {
                    if runtime.release_success(release).is_err() {
                        success_pending = true;
                    }
                }
                // Each admitted action under its own non-blocking admission;
                // a busy admission keeps the action for a later turn. No await.
                for action in success_actions {
                    #[cfg(test)]
                    super::phase_jobs::pause_at(action.task(), super::phase_jobs::ROOT_ADMISSION);
                    match super::Runtime::try_admit_root_success(&retained) {
                        Ok(Some(admitted)) => {
                            action.run(&admitted)?;
                            drop(admitted);
                        }
                        Ok(None) | Err(_) => {
                            #[cfg(test)]
                            super::phase_jobs::count(action.task(), "root admission refused");
                            success_pending = true;
                            break;
                        }
                    }
                }
                let preparations = runtime.phase_dispatcher.reconcile_preparations()?;
                let driver_pending = runtime.observe_task_drivers()?;
                // A refusal after reservation ends only this saved-cursor
                // sweep. Its retained claim/closure owns the outcome.
                let claims = if more {
                    0
                } else {
                    runtime.admit_ready_tasks().unwrap_or_default()
                };
                let delay = super::phase_supervisor::PhaseSupervisor::delay(
                    pending
                        || nonsuccess_pending
                        || success_pending
                        || driver_pending > 0
                        || claims > 0,
                    &mut backoff,
                );
                let wake = runtime.wake.clone();
                drop(runtime);
                // Only the selected custody Arcs remain: one admission try and
                // at most one confirmation transaction each, never awaiting
                // the control admission that a shutdown may hold.
                #[cfg(test)]
                super::phase_jobs::park_selected_preparations(&preparations).await;
                for preparation in preparations {
                    preparation.confirm()?;
                }
                if more {
                    tokio::task::yield_now().await;
                    continue;
                }
                // A wake is only a hint. Every sweep reloads durable rows; full,
                // lost or duplicated hints cannot ratify a launch or claim.
                tokio::select! {
                    ()=wake.notified()=>{},
                    ()=tokio::time::sleep(delay)=>{},
                }
                sequence = 0;
            }
        }));
        Ok(())
    }
    /// Cooperative shutdown retains the JoinHandle on timeout/caller Drop.
    /// Marked Native jobs remain held until their genuine terminal/handoff;
    /// this initial stop path cannot report their completion.
    pub async fn shutdown(&self) -> Result<()> {
        let _admission =
            tokio::time::timeout(Duration::from_secs(5), self.control_admission.lock())
                .await
                .map_err(|_| ShutdownPending::at(ShutdownSite::Admission))?;
        self.stopping.store(true, Ordering::SeqCst);
        self._drivers.stop_all();
        self.phases.close_unmarked();
        self.wake.notify_one();
        let mut slot = self.supervisor.lock().await;
        let supervisor_result = if let Some(handle) = slot.as_mut() {
            let completed = tokio::time::timeout(Duration::from_secs(5), handle)
                .await
                .map_err(|_| ShutdownPending::at(ShutdownSite::SupervisorJoin))?;
            // Completion (including Err/panic) consumes the JoinHandle result.
            // Take it before propagating that error; polling it again is invalid.
            // Timeout/caller Drop still leaves the pending handle in its owner.
            slot.take();
            completed
                .map_err(anyhow::Error::from)
                .and_then(|result| result)
        } else {
            Ok(())
        };
        self.join_pipeline_custody().await?;
        supervisor_result?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while self.observe_task_drivers()? > 0 {
            ensure!(
                tokio::time::Instant::now() < deadline,
                ShutdownPending::at(ShutdownSite::DriverPoll)
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.phases.ensure_accepted_shutdown_complete()?;
        self.phase_jobs.ensure_shutdown_complete()?;
        self.phase_handoffs.ensure_shutdown_complete()?;
        Ok(())
    }
}
