//! Process-local operator admissions and their in-flight command barrier.
use super::{
    Adapter, ProvenVersion, limits_digest,
    listing::Socket,
    spawn::{Executable, Request, Running},
    template::{Nonce, ServerGeneration, Template},
};
use crate::cockpit::{limits::COCKPIT_ADMISSIONS, server::Refusal};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::watch;
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct Admission {
    pub id: Uuid,
    pub socket: Socket,
    pub generation: ServerGeneration,
    pub restricted_input: bool,
    pub executable: Option<Executable>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct AdmissionInfo {
    pub socket_path: String,
    pub server_pid: String,
    pub start_time: String,
    pub version: String,
}

pub(crate) struct Pending {
    adapter: Arc<Adapter>,
    socket: Socket,
    id: Uuid,
    client: String,
    executable: Option<Executable>,
    confirmed: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        let end = if self.confirmed {
            End::AdmissionFailed
        } else {
            End::Inactive
        };
        self.adapter
            .registry
            .cancel_pending(&self.socket.name, self.id, end);
    }
}

/// Cancels a reservation that no ticket owns yet, when admission preparation
/// is dropped or fails before its ticket exists.
struct Reserved<'a> {
    registry: &'a Registry,
    name: &'a str,
    id: Uuid,
}

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        self.registry
            .cancel_pending(self.name, self.id, End::Inactive);
    }
}

enum Phase {
    Pending,
    Querying,
    Live(Arc<Admission>),
    Dead(End),
}

#[derive(Clone, Copy)]
pub(super) enum End {
    Inactive,
    Expired,
    AdmissionFailed,
}

impl End {
    pub(super) fn reason(self) -> Option<&'static str> {
        match self {
            Self::Inactive => None,
            Self::Expired => Some("expired"),
            Self::AdmissionFailed => Some("admission_failed"),
        }
    }
}

impl Phase {
    fn dead(&self) -> bool {
        matches!(self, Self::Dead(_))
    }
}

struct Slot {
    id: Uuid,
    phase: Phase,
    flights: Arc<watch::Sender<usize>>,
}

#[derive(Default)]
pub(super) struct Registry(Mutex<HashMap<String, Slot>>);

/// The worker owns this from the locked commit until its child exits.
pub(super) struct Flight(Arc<watch::Sender<usize>>);

impl Drop for Flight {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

pub(crate) struct Revocation {
    pub(crate) id: Uuid,
    pub(crate) had_admission: bool,
    flights: watch::Receiver<usize>,
}

impl Revocation {
    pub(crate) async fn complete(mut self) {
        // A closed channel also means no Flight is left: each Flight owns a
        // sender until the command finishes.
        let _ = self.flights.wait_for(|count| *count == 0).await;
    }
}

impl Slot {
    fn commit(&self) -> Flight {
        self.flights.send_modify(|count| *count += 1);
        Flight(self.flights.clone())
    }
}

impl Registry {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Slot>> {
        self.0.lock().expect("tmux admission mutex")
    }

    fn reserve(&self, name: &str) -> Result<Uuid, Refusal> {
        let mut entries = self.lock();
        if entries
            .get(name)
            .is_some_and(|slot| !slot.phase.dead() || *slot.flights.borrow() != 0)
        {
            return Err(Refusal::Busy);
        }
        if entries.len() >= COCKPIT_ADMISSIONS && !entries.contains_key(name) {
            let recyclable = entries.iter().find_map(|(name, slot)| {
                (slot.phase.dead() && *slot.flights.borrow() == 0).then(|| name.clone())
            });
            entries.remove(&recyclable.ok_or(Refusal::Busy)?);
        }
        let id = Uuid::new_v4();
        entries.insert(
            name.to_owned(),
            Slot {
                id,
                phase: Phase::Pending,
                flights: Arc::new(watch::channel(0).0),
            },
        );
        Ok(id)
    }

    fn cancel_pending(&self, name: &str, id: Uuid, end: End) {
        if let Some(slot) = self.lock().get_mut(name)
            && slot.id == id
            && matches!(slot.phase, Phase::Pending | Phase::Querying)
        {
            slot.phase = Phase::Dead(end);
        }
    }

    fn commit_first(&self, ticket: &Pending) -> Result<Flight, Refusal> {
        let mut entries = self.lock();
        let slot = entries
            .get_mut(&ticket.socket.name)
            .filter(|slot| slot.id == ticket.id && matches!(slot.phase, Phase::Pending))
            .ok_or(Refusal::AdmissionExpired)?;
        slot.phase = Phase::Querying;
        Ok(slot.commit())
    }

    fn register(&self, ticket: &Pending, admission: Admission) -> Result<(), Refusal> {
        let mut entries = self.lock();
        let slot = entries
            .get_mut(&ticket.socket.name)
            .filter(|slot| slot.id == ticket.id && matches!(slot.phase, Phase::Querying))
            .ok_or(Refusal::AdmissionExpired)?;
        slot.phase = Phase::Live(Arc::new(admission));
        Ok(())
    }

    pub(super) fn commit(&self, admission: &Admission) -> Result<Flight, Refusal> {
        self.lock()
            .get(&admission.socket.name)
            .filter(|slot| slot.id == admission.id && matches!(slot.phase, Phase::Live(_)))
            .map(Slot::commit)
            .ok_or(Refusal::TargetStale)
    }

    pub(super) fn live(&self) -> Vec<Arc<Admission>> {
        self.lock()
            .values()
            .filter_map(|slot| match &slot.phase {
                Phase::Live(admission) => Some(admission.clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn current(&self, id: Uuid) -> bool {
        self.lock()
            .values()
            .any(|slot| slot.id == id && matches!(slot.phase, Phase::Live(_)))
    }

    pub(super) fn expire(&self, name: &str, id: Uuid) {
        if let Some(slot) = self.lock().get_mut(name)
            && slot.id == id
            && matches!(slot.phase, Phase::Live(_))
        {
            slot.phase = Phase::Dead(End::Expired);
        }
    }

    pub(super) fn inactive_reasons(&self) -> BTreeMap<String, End> {
        self.lock()
            .iter()
            .filter_map(|(name, slot)| match slot.phase {
                Phase::Dead(end) if end.reason().is_some() => Some((name.clone(), end)),
                _ => None,
            })
            .collect()
    }

    pub(super) fn admitted(&self, socket: &Socket) -> bool {
        self.lock().get(&socket.name).is_some_and(
            |slot| matches!(&slot.phase, Phase::Live(admission) if admission.socket == *socket),
        )
    }

    fn revoke(&self, name: &str) -> Option<Revocation> {
        let mut entries = self.lock();
        let slot = entries.get_mut(name)?;
        let had_admission = match &slot.phase {
            Phase::Dead(end) => matches!(end, End::Expired),
            _ => {
                slot.phase = Phase::Dead(End::Inactive);
                true
            }
        };
        Some(Revocation {
            id: slot.id,
            had_admission,
            flights: slot.flights.subscribe(),
        })
    }
}

fn match_pin<'a>(
    pins: &'a [ProvenVersion],
    client: &str,
    server: Option<&str>,
) -> Option<&'a ProvenVersion> {
    pins.iter().find(|pin| {
        pin.client == client
            && server.is_none_or(|server| pin.server == server)
            && limits_digest(pin.restricted_input) == pin.limits_digest
    })
}

impl Adapter {
    pub(super) async fn client_version(&self) -> Result<String, Refusal> {
        let child = self
            .spawner
            .spawn(Request::Version)
            .map_err(|_| Refusal::ClientUnsupported)?;
        let output = Running::new(child, |output| output)
            .wait()
            .await
            .and_then(Result::ok)
            .filter(|output| output.success)
            .ok_or(Refusal::ClientUnsupported)?;
        let text = std::str::from_utf8(&output.stdout).map_err(|_| Refusal::ClientUnsupported)?;
        let version = text.strip_suffix('\n').unwrap_or(text);
        if version.starts_with("tmux ") && !version.chars().any(char::is_control) {
            Ok(version.to_owned())
        } else {
            Err(Refusal::ClientUnsupported)
        }
    }

    pub(crate) async fn prepare_admission(
        self: &Arc<Self>,
        name: &str,
    ) -> Result<Pending, Refusal> {
        if !super::valid_name(name) {
            return Err(Refusal::SocketUnavailable);
        }
        // Reserve before inspecting the filesystem or client. Unadmit can
        // cancel the whole attempt while either check is in progress.
        let id = self.registry.reserve(name)?;
        let reserved = Reserved {
            registry: &self.registry,
            name,
            id,
        };
        let socket = self.socket_blocking(name).await?;
        // The ticket owns the reservation from here; its drop cancels it.
        std::mem::forget(reserved);
        let mut ticket = Pending {
            adapter: self.clone(),
            socket,
            id,
            client: String::new(),
            executable: None,
            confirmed: false,
        };
        if self.pins.is_empty() {
            return Err(Refusal::ClientUnsupported);
        }
        ticket.executable = self
            .spawner
            .executable()
            .map_err(|_| Refusal::ClientUnsupported)?;
        ticket.client = self.client_version().await?;
        self.check_executable(ticket.executable)?;
        match_pin(self.pins, &ticket.client, None).ok_or(Refusal::ClientUnsupported)?;
        Ok(ticket)
    }

    pub(super) fn check_executable(&self, expected: Option<Executable>) -> Result<(), Refusal> {
        if self
            .spawner
            .executable()
            .is_ok_and(|actual| actual == expected)
        {
            Ok(())
        } else {
            Err(Refusal::ClientUnsupported)
        }
    }

    pub(crate) async fn confirm_admission(
        &self,
        mut ticket: Pending,
    ) -> Result<AdmissionInfo, Refusal> {
        // The confirmed attempt can finish even if its CLI peer goes away.
        // On failure the ticket leaves a reason on its own slot for the listing.
        ticket.confirmed = true;
        let invocation = Template::FirstContact(&ticket.socket.path)
            .build(&Nonce::random())
            .map_err(|_| Refusal::SocketUnavailable)?;
        if self
            .socket_blocking(&ticket.socket.name)
            .await
            .ok()
            .as_ref()
            != Some(&ticket.socket)
        {
            return Err(Refusal::AdmissionExpired);
        }
        self.check_executable(ticket.executable)?;
        self.first_contact(ticket, invocation).await
    }

    async fn first_contact(
        &self,
        ticket: Pending,
        invocation: super::template::Invocation,
    ) -> Result<AdmissionInfo, Refusal> {
        let flight = self.registry.commit_first(&ticket)?;
        // A launch error means no client ran: nothing is registered, and the
        // dropped ticket cancels the attempt. A launched client is owned by
        // its collector; the flight ends only after it has been waited for.
        let child = self
            .spawner
            .spawn(Request::Command(&invocation))
            .map_err(|_| Refusal::SocketUnavailable)?;
        let output = Running::new(child, move |output| {
            drop(flight);
            output
        })
        .wait()
        .await
        .ok_or(Refusal::SocketUnavailable)?;
        // Registration still requires the slot to be querying, so an unadmit
        // after the client ended prevents it.
        let adapter = ticket.adapter.clone();
        tokio::task::spawn_blocking(move || adapter.finish_contact(&ticket, output))
            .await
            .map_err(|_| Refusal::SocketUnavailable)?
    }

    /// The lstat and ACL check of one socket on a blocking thread: the ACL
    /// listing runs a bounded child process.
    pub(super) async fn socket_blocking(&self, name: &str) -> Result<Socket, Refusal> {
        let directory = self.directory.clone();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || directory.socket(&name))
            .await
            .unwrap_or(Err(Refusal::SocketUnavailable))
    }

    fn finish_contact(
        &self,
        ticket: &Pending,
        output: Result<super::spawn::Output, super::spawn::Failure>,
    ) -> Result<AdmissionInfo, Refusal> {
        let output = output
            .ok()
            .filter(|output| output.success)
            .ok_or(Refusal::SocketUnavailable)?;
        let text = std::str::from_utf8(&output.stdout).map_err(|_| Refusal::SocketUnavailable)?;
        if text.split('\t').next() != Some(ticket.socket.path.as_str()) {
            return Err(Refusal::ExcludedForeign);
        }
        let generation = ServerGeneration::parse(text, &ticket.socket.path)
            .map_err(|_| Refusal::SocketUnavailable)?;
        let pin = match_pin(self.pins, &ticket.client, Some(&generation.version))
            .ok_or(Refusal::UnsupportedVersion)?;
        // Runs on a blocking thread (see `first_contact`).
        if self.directory.socket(&ticket.socket.name).ok().as_ref() != Some(&ticket.socket) {
            return Err(Refusal::AdmissionExpired);
        }
        self.check_executable(ticket.executable)?;
        let info = AdmissionInfo {
            socket_path: generation.socket_path.clone(),
            server_pid: generation.server_pid.clone(),
            start_time: generation.start_time.clone(),
            version: generation.version.clone(),
        };
        self.registry.register(
            ticket,
            Admission {
                id: ticket.id,
                socket: ticket.socket.clone(),
                generation,
                restricted_input: pin.restricted_input,
                executable: ticket.executable,
            },
        )?;
        Ok(info)
    }

    pub(crate) fn revoke_admission(&self, name: &str) -> Result<Option<Revocation>, Refusal> {
        if !super::valid_name(name) {
            return Err(Refusal::SocketUnavailable);
        }
        Ok(self.registry.revoke(name))
    }

    pub(super) fn expire_admission(&self, admission: &Admission) {
        self.registry.expire(&admission.socket.name, admission.id);
        self.changes.notify_one();
    }
}
