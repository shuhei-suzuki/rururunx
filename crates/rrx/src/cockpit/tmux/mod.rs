mod admission;
mod guard;
mod identity;
mod input;
mod listing;
mod observe;
mod snapshot;
mod spawn;
pub(crate) mod template;

#[cfg(test)]
mod outside;
#[cfg(test)]
mod tests;

use crate::cockpit::{limits::TMUX_PROVEN_VERSIONS, server::Refusal};
use admission::Registry;
use listing::Directory;
use observe::Inventory;
use spawn::{Spawner, System};
use std::sync::{Arc, Mutex};

use super::limits::limits_digest;
pub(crate) use admission::AdmissionInfo;
pub(crate) use listing::valid_name;
#[cfg(test)]
pub(in crate::cockpit) use spawn::TMUX;
pub(in crate::cockpit) use spawn::{Failure as ChildFailure, Owned as BoundedChild};
#[cfg(test)]
pub(in crate::cockpit) use tests::browser_binding_fixture;

pub(crate) struct ProvenVersion {
    pub client: &'static str,
    pub server: &'static str,
    pub restricted_input: bool,
    pub limits_digest: &'static str,
}

pub(crate) struct Adapter {
    directory: Directory,
    spawner: Arc<dyn Spawner>,
    pins: &'static [ProvenVersion],
    key: [u8; 32],
    registry: Registry,
    inventory: Mutex<Inventory>,
    tail_slots: tokio::sync::Semaphore,
    changes: tokio::sync::Notify,
}

impl Adapter {
    pub(crate) fn product() -> Result<Arc<Self>, Refusal> {
        Self::new(Directory::product(), Arc::new(System), TMUX_PROVEN_VERSIONS)
    }

    pub(crate) fn has_pins(&self) -> bool {
        !self.pins.is_empty()
    }

    pub(crate) async fn changed(&self) {
        self.changes.notified().await;
    }

    fn new(
        directory: Directory,
        spawner: Arc<dyn Spawner>,
        pins: &'static [ProvenVersion],
    ) -> Result<Arc<Self>, Refusal> {
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(|_| Refusal::Unavailable)?;
        Ok(Arc::new(Self {
            directory,
            spawner,
            pins,
            key,
            registry: Registry::default(),
            inventory: Mutex::default(),
            changes: tokio::sync::Notify::new(),
            tail_slots: tokio::sync::Semaphore::new(super::limits::COCKPIT_TAIL_PANES),
        }))
    }
}
