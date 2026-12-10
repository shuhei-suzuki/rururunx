//! Recovery mutations for a qualified daemon before its first sweep.
use super::*;

pub(crate) enum StartupProcessObservation {
    LaunchUnknown,
    Alive(u32),
    CustodyLost,
    Unobservable,
}

impl Store {
    pub(crate) fn pipeline_reconcile_startup_process(
        &mut self,
        owner: &RuntimeOwner,
        expected: &PipelineStep,
        observation: StartupProcessObservation,
    ) -> Result<()> {
        let run = read_run(&self.connection, &expected.run_id)?;
        let step = read_step(&self.connection, &run.id, expected.seq, expected.attempt)?;
        require_last_step(&self.connection, &step)?;
        ensure!(
            step == *expected
                && run.state == "running"
                && step.owner_epoch == owner.epoch
                && !matches!(step.kind.as_str(), "prepare" | "release"),
            "pipeline startup process changed"
        );
        let (state, reason, detail) = match observation {
            StartupProcessObservation::LaunchUnknown if step.state == "launching" => {
                ("unknown", "launch_unknown", None)
            }
            StartupProcessObservation::Alive(pid) if step.state == "running" && pid > 1 => (
                "held",
                "alive_orphan",
                Some(PipelineStopDetail::OrphanPid(pid)),
            ),
            StartupProcessObservation::CustodyLost if step.state == "running" => {
                ("held", "custody_lost", None)
            }
            StartupProcessObservation::Unobservable if step.state == "running" => {
                ("held", "custody_unobservable", None)
            }
            _ => bail!("pipeline startup process observation invalid"),
        };
        let cursor = PipelineCursor {
            run_id: run.id,
            run_version: run.version,
            seq: step.seq,
            attempt: step.attempt,
            step_version: step.version,
            wait_version: read_wait(&self.connection)?.map(|wait| wait.version),
        };
        self.pipeline_observe_stop_detail(owner, &cursor, state, reason, None, detail)
    }

    /// A quiet probe can be settled once even when its custody callback did not run.
    pub(crate) fn pipeline_reconcile_limit_probe(&mut self, owner: &RuntimeOwner) -> Result<bool> {
        let Some(wait) = read_wait(&self.connection)?.filter(|wait| wait.state == "probing") else {
            return Ok(false);
        };
        let probe = read_step(
            &self.connection,
            wait.probe_run.as_deref().context("probe run missing")?,
            wait.probe_seq.context("probe seq missing")?,
            wait.probe_attempt.context("probe attempt missing")?,
        )?;
        if matches!(probe.state.as_str(), "planned" | "launching" | "running") {
            return Ok(false);
        }
        self.pipeline_settle_limit_wait(owner, wait.version)?;
        Ok(true)
    }
}
