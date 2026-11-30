use super::{
    Adapter,
    admission::Admission,
    spawn::{Failure, Request, Running},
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

fn build(template: Template<'_>) -> Result<Invocation, Refusal> {
    template
        .build(&Nonce::random())
        .map_err(|_| Refusal::TargetStale)
}

impl Adapter {
    /// Builds the invocation and rechecks on the calling thread. The recheck
    /// runs the bounded ACL listing; async callers use `guarded`, which runs
    /// it on a blocking thread.
    pub(super) fn prepare(
        &self,
        admission: Arc<Admission>,
        template: Template<'_>,
    ) -> Result<Prepared, Refusal> {
        self.recheck(admission, build(template)?)
    }

    fn recheck(
        &self,
        admission: Arc<Admission>,
        invocation: Invocation,
    ) -> Result<Prepared, Refusal> {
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
        // A launch error means no client process ran, so nothing reached
        // tmux: it is a refusal and the flight ends here. A launched client
        // is owned by its collector, and the flight ends only after that
        // client has exited and been waited for.
        let child = self
            .spawner
            .spawn(Request::Command(&invocation))
            .map_err(|_| Refusal::Unavailable)?;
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
        let invocation = build(template)?;
        let adapter = self.clone();
        let prepared = tokio::task::spawn_blocking(move || adapter.recheck(admission, invocation))
            .await
            .map_err(|_| Refusal::Unavailable)??;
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
