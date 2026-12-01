use super::{
    process::{Candidates, DiscoveryError, Generation, select},
    scripts::{Invocation, Script, checked_call, valid_id},
};
use crate::cockpit::{
    assoc,
    limits::{
        COCKPIT_LIST_BYTES, COCKPIT_OVERVIEW_PAGE_BYTES, GHOSTTY_PROVEN_VERSIONS,
        GHOSTTY_SCRIPT_TIMEOUT,
    },
    projection::OverviewClient,
    server::{Refusal, TargetToken},
    tmux::{BoundedChild, ChildFailure},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, MutexGuard, TryLockError, atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use uuid::Uuid;

trait ProcessSource: Send + Sync {
    fn scan(&self) -> Result<Candidates, Refusal>;
    fn check_consent(&self, pid: u32) -> Result<(), Refusal>;
}

trait ScriptRunner: Send + Sync {
    fn run(&self, invocation: Invocation) -> Result<Vec<u8>, Refusal>;
}

struct System;

impl ProcessSource for System {
    #[cfg(target_os = "macos")]
    fn scan(&self) -> Result<Candidates, Refusal> {
        super::process::scan().map_err(|_| Refusal::Unobservable)
    }

    #[cfg(not(target_os = "macos"))]
    fn scan(&self) -> Result<Candidates, Refusal> {
        Err(Refusal::TerminalDisabled)
    }

    #[cfg(target_os = "macos")]
    fn check_consent(&self, pid: u32) -> Result<(), Refusal> {
        super::consent::check(pid)
    }

    #[cfg(not(target_os = "macos"))]
    fn check_consent(&self, _: u32) -> Result<(), Refusal> {
        Err(Refusal::TerminalDisabled)
    }
}

impl ScriptRunner for System {
    fn run(&self, invocation: Invocation) -> Result<Vec<u8>, Refusal> {
        let command = invocation.command().map_err(|_| Refusal::Unavailable)?;
        let deadline = Instant::now() + GHOSTTY_SCRIPT_TIMEOUT;
        let child = BoundedChild::piped(command).map_err(|_| Refusal::Unavailable)?;
        let output = child
            .collect(COCKPIT_LIST_BYTES, deadline, &AtomicBool::new(false))
            .map_err(|failure| match failure {
                ChildFailure::Unavailable => Refusal::Unavailable,
                ChildFailure::TooLarge => Refusal::TooLarge,
            })?;
        if !output.success {
            return Err(Refusal::Unavailable);
        }
        Ok(output.stdout)
    }
}

#[derive(Debug, Serialize)]
pub(in crate::cockpit) struct Discovery {
    terminals: Vec<Terminal>,
    /// One entry per worktree with several candidate Tasks.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    worktrees: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<Skipped>,
}

impl Discovery {
    /// Attach every terminal's association: a summary for each first, then
    /// the details that fit in `COCKPIT_OVERVIEW_PAGE_BYTES`. A poll that
    /// could not run gives each terminal its typed reason.
    pub(in crate::cockpit) async fn associate(&mut self, overview: &OverviewClient) {
        let targets = self
            .terminals
            .iter()
            .filter_map(|terminal| {
                let cwd = terminal.working_directory.as_deref()?;
                Some((terminal.identity, cwd.into()))
            })
            .collect();
        // The working directory is set by terminal output (OSC 7). The
        // association runs Git only for one inside a Registered Project root.
        let Some(associations) = overview.associate(targets).await else {
            return;
        };
        // Checked after the poll: a projection that changed meanwhile shows
        // none of its values.
        let current = overview.association_current().await;
        let lookups: Vec<_> = self
            .terminals
            .iter()
            .map(|terminal| {
                if terminal.working_directory.is_some() {
                    assoc::Lookup::of(&associations, &terminal.identity)
                } else {
                    assoc::Lookup::Missing("working_directory_unavailable")
                }
            })
            .collect();
        let mut budget = COCKPIT_OVERVIEW_PAGE_BYTES;
        for (terminal, lookup) in self.terminals.iter_mut().zip(&lookups) {
            let summary = assoc::summary(*lookup, &current);
            budget = budget.saturating_sub(summary.to_string().len());
            terminal.association = Some(summary);
        }
        let (upgrades, worktrees) = assoc::details(&lookups, &current, &mut budget);
        for (terminal, upgrade) in self.terminals.iter_mut().zip(upgrades) {
            if let Some(association) = upgrade {
                terminal.association = Some(association);
            }
        }
        self.worktrees = worktrees;
    }
}

#[derive(Debug, Serialize)]
pub(in crate::cockpit) struct DiscoverRefusal {
    pub(in crate::cockpit) error: Refusal,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<Skipped>,
}

impl From<Refusal> for DiscoverRefusal {
    fn from(error: Refusal) -> Self {
        Self {
            error,
            skipped: None,
        }
    }
}

#[derive(Debug, Serialize)]
struct Skipped {
    reason: Refusal,
    count: usize,
}

#[derive(Debug, Serialize)]
struct Terminal {
    #[serde(skip)]
    identity: TargetToken,
    target_token: TargetToken,
    title: Option<String>,
    working_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    association: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct ListedTerminal {
    id: String,
    title: Option<String>,
    cwd: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum ScriptReply {
    Ok {
        terminals: Option<Vec<ListedTerminal>>,
    },
    ConsentRequired,
    Ambiguous,
    Stale,
    ProcessGone,
    Unavailable,
    Invalid,
    ScriptError,
}

impl ScriptReply {
    fn success(self) -> Result<Option<Vec<ListedTerminal>>, Refusal> {
        match self {
            Self::Ok { terminals } => Ok(terminals),
            Self::ConsentRequired => Err(Refusal::ConsentRequired),
            Self::Ambiguous => Err(Refusal::AmbiguousTerminal),
            Self::Stale | Self::ProcessGone => Err(Refusal::TargetStale),
            Self::Unavailable | Self::Invalid | Self::ScriptError => Err(Refusal::Unavailable),
        }
    }
}

struct Listing {
    generation: Generation,
    seeds: HashMap<String, [u8; 32]>,
}

fn session_token(session: Uuid, seed: &[u8; 32]) -> TargetToken {
    // Each terminal generation has a private random seed. Hash the two
    // fixed-width fields to keep one inventory for all authenticated sessions.
    let mut hash = Sha256::new();
    hash.update(session.as_bytes());
    hash.update(seed);
    TargetToken(hash.finalize().into())
}

#[derive(Default)]
struct Inventory {
    listing: Option<Listing>,
    skipped: bool,
}

impl Inventory {
    fn focus_target(
        &self,
        session: Uuid,
        token: TargetToken,
    ) -> Result<Option<(&Generation, &str)>, Refusal> {
        if self.skipped {
            return Err(Refusal::UnreadableCandidate);
        }
        Ok(self.listing.as_ref().and_then(|known| {
            known
                .seeds
                .iter()
                .find(|(_, seed)| session_token(session, seed) == token)
                .map(|(id, _)| (&known.generation, id.as_str()))
        }))
    }
}

pub(crate) struct Adapter<'v> {
    processes: Arc<dyn ProcessSource>,
    scripts: Arc<dyn ScriptRunner>,
    proven_versions: &'v [&'v str],
    // Serialize the scripts without taking the server's Authority lock.
    inventory: Mutex<Inventory>,
    consent_slot: Arc<Semaphore>,
    consent_timeout: Duration,
}

impl Adapter<'static> {
    pub(crate) fn product() -> Arc<Self> {
        Arc::new(Self::system(GHOSTTY_PROVEN_VERSIONS))
    }
}

impl<'v> Adapter<'v> {
    fn system(proven_versions: &'v [&'v str]) -> Self {
        Self::new(Arc::new(System), Arc::new(System), proven_versions)
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(in crate::cockpit) fn qualification_fixture(proven_versions: &'v [&'v str]) -> Self {
        Self::system(proven_versions)
    }

    fn new(
        processes: Arc<dyn ProcessSource>,
        scripts: Arc<dyn ScriptRunner>,
        proven_versions: &'v [&'v str],
    ) -> Self {
        Self {
            processes,
            scripts,
            proven_versions,
            inventory: Mutex::default(),
            consent_slot: Arc::new(Semaphore::new(1)),
            consent_timeout: GHOSTTY_SCRIPT_TIMEOUT,
        }
    }

    fn enter(&self) -> Result<MutexGuard<'_, Inventory>, Refusal> {
        self.inventory.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Refusal::Busy,
            TryLockError::Poisoned(_) => Refusal::Unavailable,
        })
    }

    fn check_consent(&self, pid: u32) -> Result<(), Refusal> {
        // The native call cannot be canceled. Its worker holds the only
        // permit until the query returns, even if the waiter times out.
        let permit = Arc::clone(&self.consent_slot)
            .try_acquire_owned()
            .map_err(|_| Refusal::Unavailable)?;
        let (sender, receiver) = mpsc::channel();
        let processes = Arc::clone(&self.processes);
        let worker = thread::Builder::new()
            .spawn(move || {
                let result = processes.check_consent(pid);
                drop(permit);
                let _ = sender.send(result);
            })
            .map_err(|_| Refusal::Unavailable)?;
        drop(worker);
        receiver
            .recv_timeout(self.consent_timeout)
            .map_err(|_| Refusal::Unavailable)?
    }

    fn current(&self, skipped: &mut usize) -> Result<Generation, Refusal> {
        let scan = self.processes.scan()?;
        *skipped = (*skipped).max(scan.unreadable);
        select(scan.generations, self.proven_versions).map_err(|error| match error {
            DiscoveryError::NotRunning if scan.unreadable > 0 => Refusal::UnreadableCandidate,
            DiscoveryError::NotRunning => Refusal::NotRunning,
            DiscoveryError::UnsupportedVersion => Refusal::UnsupportedVersion,
            DiscoveryError::AmbiguousInstances => Refusal::AmbiguousInstances,
            #[cfg(target_os = "macos")]
            DiscoveryError::Unobservable => Refusal::Unobservable,
        })
    }

    /// Run `script` between two generation reads. `live` is asked after the
    /// first read, just before the child starts; when it says no, no child
    /// starts and the call is `unauthorized`.
    fn run_checked(
        &self,
        script: Script<'_>,
        expected: &Generation,
        skipped: &mut usize,
        live: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<ListedTerminal>>, Refusal> {
        let invocation = script
            .invocation(expected.pid)
            .ok_or(Refusal::TargetStale)?;
        let output = checked_call(
            expected,
            || self.current(skipped).ok(),
            || {
                if !live() {
                    return Err(Refusal::Unauthorized);
                }
                self.scripts.run(invocation)
            },
        )
        .map_err(|_| Refusal::TargetStale)??;
        let reply: ScriptReply =
            serde_json::from_slice(&output).map_err(|_| Refusal::Unavailable)?;
        reply.success()
    }

    pub(in crate::cockpit) fn discover(&self, session: Uuid) -> Result<Discovery, DiscoverRefusal> {
        let mut skipped = 0;
        let result = self.enter().and_then(|mut inventory| {
            let result = self.list(session, &mut inventory, &mut skipped);
            if result.is_ok() || skipped > 0 {
                inventory.skipped = skipped > 0;
            }
            result
        });
        let skipped = (skipped > 0).then_some(Skipped {
            reason: Refusal::UnreadableCandidate,
            count: skipped,
        });
        match result {
            Ok(terminals) => Ok(Discovery {
                terminals,
                worktrees: Vec::new(),
                skipped,
            }),
            Err(error) => Err(DiscoverRefusal { error, skipped }),
        }
    }

    fn list(
        &self,
        session: Uuid,
        inventory: &mut Inventory,
        skipped: &mut usize,
    ) -> Result<Vec<Terminal>, Refusal> {
        let generation = self.current(skipped)?;
        let listed = self
            .run_checked(Script::List, &generation, skipped, &|| true)?
            .ok_or(Refusal::Unavailable)?;
        let previous = inventory
            .listing
            .as_ref()
            .filter(|old| old.generation == generation);
        let mut seeds = HashMap::new();
        let mut terminals = Vec::new();
        for row in listed.into_iter().filter(|row| valid_id(&row.id)) {
            // A duplicated id yields one row. The focus script still verifies
            // that exactly one terminal currently has that id.
            let old_seed = previous.and_then(|old| old.seeds.get(&row.id));
            let Entry::Vacant(entry) = seeds.entry(row.id) else {
                continue;
            };
            let seed = if let Some(&seed) = old_seed {
                seed
            } else {
                let mut bytes = [0; 32];
                getrandom::fill(&mut bytes).map_err(|_| Refusal::Unavailable)?;
                bytes
            };
            entry.insert(seed);
            terminals.push(Terminal {
                identity: TargetToken(seed),
                target_token: session_token(session, &seed),
                title: row.title,
                working_directory: row.cwd,
                association: None,
            });
        }
        inventory.listing = Some(Listing { generation, seeds });
        Ok(terminals)
    }

    /// Focus the terminal of `token`. `live` is the caller's session check;
    /// it runs again just before the Focus child starts.
    pub(in crate::cockpit) fn focus(
        &self,
        session: Uuid,
        token: TargetToken,
        live: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        let mut skipped = 0;
        let current = {
            let inventory = self.enter()?;
            let target = inventory.focus_target(session, token)?;
            let current = self.current(&mut skipped);
            if target.is_some_and(|(expected, _)| current.as_ref().ok() != Some(expected)) {
                return Err(Refusal::TargetStale);
            }
            current?
        };
        // An unknown token can still report missing consent. No Focus script
        // can run without both a successful Discover and a fresh preflight.
        // Discover may refresh the inventory while the worker is running.
        self.check_consent(current.pid)?;
        let inventory = self.enter()?;
        let (expected, id) = inventory
            .focus_target(session, token)?
            .ok_or(Refusal::TargetStale)?;
        if expected != &current {
            return Err(Refusal::TargetStale);
        }
        match self.run_checked(Script::Focus(id), expected, &mut skipped, live)? {
            None => Ok(()),
            Some(_) => Err(Refusal::Unavailable),
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
