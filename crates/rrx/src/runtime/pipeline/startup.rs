//! Reconcile durable ownership before admitting any startup work.
use super::Runtime;
use crate::state::pipeline::{PipelineStep, startup::StartupProcessObservation};
use anyhow::{Context, Result, ensure};
use rrx_process_tracker::{Cookie, Launch, Limits, discover_launched};

impl Runtime {
    /// The caller holds control admission and has completed startup qualification.
    pub(in crate::runtime) async fn reconcile_pipeline_startup(&self) -> Result<()> {
        let snapshot = {
            let mut store = self
                .owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?;
            let inventory = store.pipeline_takeover_view()?;
            store.pipeline_take_over(&self.owner, &inventory)?;
            store.pipeline_takeover_view()?
        };
        for step in snapshot
            .steps
            .into_iter()
            .filter(|step| !matches!(step.kind.as_str(), "prepare" | "release"))
        {
            let observation = match step.state.as_str() {
                "launching" => StartupProcessObservation::LaunchUnknown,
                "running" => {
                    let saved = step.clone();
                    tokio::task::spawn_blocking(move || observe_process(&saved))
                        .await
                        .unwrap_or(StartupProcessObservation::Unobservable)
                }
                _ => continue,
            };
            self.owner
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?
                .pipeline_reconcile_startup_process(&self.owner, &step, observation)?;
        }
        self.owner
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("state poisoned"))?
            .pipeline_reconcile_limit_probe(&self.owner)?;
        Ok(())
    }
}

fn timestamp(value: &str) -> Result<(u64, u64)> {
    let (seconds, micros) = value
        .split_once(':')
        .context("pipeline timestamp missing separator")?;
    let seconds = seconds.parse()?;
    let micros = micros.parse()?;
    ensure!(
        seconds > 0 && micros < 1_000_000,
        "pipeline timestamp invalid"
    );
    Ok((seconds, micros))
}

pub(super) fn saved_launch(step: &PipelineStep) -> Result<(Cookie, Launch)> {
    let cookie = Cookie::new(step.cookie.as_deref().context("pipeline cookie missing")?)?;
    let wall = timestamp(
        step.body["launch"]["wall"]
            .as_str()
            .context("pipeline launch wall missing")?,
    )?;
    let boot = serde_json::from_value(step.body["launch"]["boot"].clone())?;
    let birth = step.birth.as_deref().map(timestamp).transpose()?;
    ensure!(
        step.pid.is_none() || birth.is_some(),
        "pipeline leader birth missing"
    );
    Ok((
        cookie,
        Launch {
            wall,
            boot,
            leader_birth: birth,
        },
    ))
}

fn observe_process(step: &PipelineStep) -> StartupProcessObservation {
    let Ok((cookie, launch)) = saved_launch(step) else {
        return StartupProcessObservation::Unobservable;
    };
    let Ok(discovery) = discover_launched(&cookie, Limits::default(), &launch) else {
        return StartupProcessObservation::Unobservable;
    };
    if let Some(pid) = discovery
        .processes
        .iter()
        .map(|process| process.identity().pid)
        .min()
    {
        StartupProcessObservation::Alive(pid)
    } else if discovery.coverage.limited() {
        StartupProcessObservation::Unobservable
    } else {
        StartupProcessObservation::CustodyLost
    }
}
