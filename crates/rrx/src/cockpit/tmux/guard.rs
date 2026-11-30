use super::{
    Adapter,
    admission::Admission,
    spawn::{Client, Failure, Request, Running, Unowned},
    template::{GuardResult, Invocation, Nonce, Template},
};
use crate::cockpit::server::Refusal;
use std::sync::Arc;

pub(super) struct Prepared {
    admission: Arc<Admission>,
    invocation: Invocation,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reply {
    Proven(Vec<u8>),
    Refused,
    TooLarge,
    Unknown,
}

impl Adapter {
    pub(super) fn prepare(
        &self,
        admission: Arc<Admission>,
        template: Template<'_>,
    ) -> Result<Prepared, Refusal> {
        let invocation = template
            .build(&Nonce::random())
            .map_err(|_| Refusal::TargetStale)?;
        if self.directory.socket(&admission.socket.name).ok().as_ref() != Some(&admission.socket) {
            self.expire_admission(&admission);
            return Err(Refusal::TargetStale);
        }
        if self.check_executable(admission.executable).is_err() {
            self.expire_admission(&admission);
            return Err(Refusal::TargetStale);
        }
        Ok(Prepared {
            admission,
            invocation,
        })
    }

    pub(super) fn start_guarded(
        self: &Arc<Self>,
        prepared: Prepared,
    ) -> Result<Running<Reply>, Refusal> {
        let Prepared {
            admission,
            invocation,
        } = prepared;
        // A failure before this commit spawned nothing and is a refusal.
        let flight = self.registry.commit(&admission)?;
        // After the commit a spawn error is not a refusal: the client process
        // may have started before the error (for example when its pipes could
        // not be registered), so the command may have reached tmux. With no
        // handle to wait on, the reply is unknown and nothing is resent.
        let child = self
            .spawner
            .spawn(Request::Command(&invocation))
            .unwrap_or_else(|_| Box::new(Unowned) as Box<dyn Client>);
        let adapter = self.clone();
        Ok(Running::new(child, move |output| {
            let _flight = flight;
            match output {
                Ok(output) => match invocation.classify(output.success, &output.stdout) {
                    // One line without this call's row marker makes the
                    // whole listing unproven; it does not end the admission.
                    GuardResult::Proven(payload) if invocation.is_list() => invocation
                        .rows(payload)
                        .map_or(Reply::Unknown, |rows| Reply::Proven(lines(&rows))),
                    GuardResult::Proven(payload) => Reply::Proven(payload.to_vec()),
                    // Only the generation guard's refusal ends the admission.
                    GuardResult::RefusedGeneration => {
                        adapter.expire_admission(&admission);
                        Reply::Refused
                    }
                    GuardResult::RefusedPane => Reply::Refused,
                    GuardResult::Unknown => Reply::Unknown,
                },
                Err(Failure::TooLarge) => Reply::TooLarge,
                Err(Failure::Unavailable) => Reply::Unknown,
            }
        }))
    }

    /// Proven payload or rows; any other reply is a stale target for the
    /// caller. The list rows come back one per line without their marker.
    pub(super) async fn guarded(
        self: &Arc<Self>,
        admission: Arc<Admission>,
        template: Template<'_>,
    ) -> Result<Vec<u8>, Refusal> {
        let prepared = self.prepare(admission, template)?;
        match self.start_guarded(prepared)?.wait().await {
            Some(Reply::Proven(payload)) => Ok(payload),
            Some(Reply::TooLarge) => Err(Refusal::TooLarge),
            _ => Err(Refusal::TargetStale),
        }
    }
}

fn lines(rows: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for row in rows {
        out.extend_from_slice(row);
        out.push(b'\n');
    }
    out
}
