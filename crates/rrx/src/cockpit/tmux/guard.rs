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
        let flight = self.registry.commit(&admission)?;
        let child = self
            .spawner
            .spawn(Request::Command(&invocation))
            .map_err(|_| Refusal::Unavailable)?;
        let adapter = self.clone();
        Ok(Running::new(child, move |output| {
            let _flight = flight;
            match output {
                Ok(output) => match invocation.classify(output.success, &output.stdout) {
                    GuardResult::Proven(payload) => Reply::Proven(payload.to_vec()),
                    GuardResult::Refused => {
                        adapter.expire_admission(&admission);
                        Reply::Refused
                    }
                    GuardResult::Unknown => Reply::Unknown,
                },
                Err(Failure::TooLarge) => Reply::TooLarge,
                Err(Failure::Unavailable) => Reply::Unknown,
            }
        }))
    }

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
