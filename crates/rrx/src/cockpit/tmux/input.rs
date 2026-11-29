use super::{
    Adapter,
    guard::{Prepared, Reply},
    spawn::Running,
    template::Template,
};
use crate::cockpit::{
    limits::{COCKPIT_INPUT_FRAME_BYTES, TMUX_RESTRICTED_INPUT_BYTES},
    server::{BackendFuture, DeliveryClient, Outcome, Pane, Refusal, StartDelivery},
};
use std::sync::Arc;

impl Adapter {
    pub(in crate::cockpit) fn prepare_input(
        self: &Arc<Self>,
        pane: Pane,
        bytes: &[u8],
    ) -> Result<StartDelivery<'static>, Refusal> {
        let observed = self.observed(pane)?;
        if bytes.is_empty() || bytes.len() > COCKPIT_INPUT_FRAME_BYTES {
            return Err(Refusal::InvalidInput);
        }
        if observed.admission.restricted_input
            && bytes
                .iter()
                .any(|byte| !TMUX_RESTRICTED_INPUT_BYTES.contains(byte))
        {
            return Err(Refusal::InputBytesUnsupported);
        }
        let prepared = self.prepare(
            observed.admission.clone(),
            Template::Input(&observed.row.identity, bytes),
        )?;
        let adapter = self.clone();
        Ok(Box::new(move || adapter.start_input(prepared)))
    }

    fn start_input(
        self: &Arc<Self>,
        prepared: Prepared,
    ) -> Result<Box<dyn DeliveryClient>, Refusal> {
        Ok(Box::new(Delivery(self.start_guarded(prepared)?)))
    }
}

struct Delivery(Running<Reply>);

impl DeliveryClient for Delivery {
    fn wait(&mut self) -> BackendFuture<'_, Outcome> {
        Box::pin(async {
            match self.0.wait().await {
                Some(Reply::Proven(_)) => Outcome::AcceptedByTmux,
                Some(Reply::Refused) => Outcome::Refused(Refusal::TargetStale),
                _ => Outcome::Unknown,
            }
        })
    }

    fn stop(self: Box<Self>) -> BackendFuture<'static, ()> {
        Box::pin(self.0.stop())
    }
}
