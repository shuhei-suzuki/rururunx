use super::{
    process::{Candidates, DiscoveryError, Generation, select},
    scripts::{Invocation, Script, checked_call, valid_id},
};
use crate::cockpit::{
    limits::{COCKPIT_LIST_BYTES, GHOSTTY_PROVEN_VERSIONS, GHOSTTY_SCRIPT_TIMEOUT},
    server::{Refusal, TargetToken},
    tmux::{BoundedChild, ChildFailure},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, MutexGuard, TryLockError, atomic::AtomicBool},
    time::Instant,
};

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
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<Skipped>,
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
    target_token: TargetToken,
    title: Option<String>,
    working_directory: Option<String>,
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

struct Inventory {
    generation: Generation,
    tokens: HashMap<String, TargetToken>,
}

pub(crate) struct Adapter<'v> {
    processes: Arc<dyn ProcessSource>,
    scripts: Arc<dyn ScriptRunner>,
    proven_versions: &'v [&'v str],
    // Serialize Discover and Focus without taking the server's Authority lock.
    inventory: Mutex<Option<Inventory>>,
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
        }
    }

    fn enter(&self) -> Result<MutexGuard<'_, Option<Inventory>>, Refusal> {
        self.inventory.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Refusal::Busy,
            TryLockError::Poisoned(_) => Refusal::Unavailable,
        })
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

    pub(in crate::cockpit) fn discover(&self) -> Result<Discovery, DiscoverRefusal> {
        let mut skipped = 0;
        let result = self.list(&mut skipped);
        let skipped = (skipped > 0).then_some(Skipped {
            reason: Refusal::UnreadableCandidate,
            count: skipped,
        });
        match result {
            Ok(terminals) => Ok(Discovery { terminals, skipped }),
            Err(error) => Err(DiscoverRefusal { error, skipped }),
        }
    }

    fn list(&self, skipped: &mut usize) -> Result<Vec<Terminal>, Refusal> {
        let mut inventory = self.enter()?;
        let generation = self.current(skipped)?;
        let listed = self
            .run_checked(Script::List, &generation, skipped, &|| true)?
            .ok_or(Refusal::Unavailable)?;
        let previous = inventory
            .as_ref()
            .filter(|old| old.generation == generation);
        let mut tokens = HashMap::new();
        let mut terminals = Vec::new();
        for row in listed.into_iter().filter(|row| valid_id(&row.id)) {
            // A duplicated id yields one row. The focus script still verifies
            // that exactly one terminal currently has that id.
            let old_token = previous.and_then(|old| old.tokens.get(&row.id));
            let Entry::Vacant(entry) = tokens.entry(row.id) else {
                continue;
            };
            let target_token = if let Some(&token) = old_token {
                token
            } else {
                let mut bytes = [0; 32];
                getrandom::fill(&mut bytes).map_err(|_| Refusal::Unavailable)?;
                TargetToken(bytes)
            };
            entry.insert(target_token);
            terminals.push(Terminal {
                target_token,
                title: row.title,
                working_directory: row.cwd,
            });
        }
        *inventory = Some(Inventory { generation, tokens });
        Ok(terminals)
    }

    /// Focus the terminal of `token`. `live` is the caller's session check;
    /// it runs again just before the Focus child starts.
    pub(in crate::cockpit) fn focus(
        &self,
        token: TargetToken,
        live: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        let inventory = self.enter()?;
        let mut skipped = 0;
        let current = self.current(&mut skipped);
        let target = inventory.as_ref().and_then(|known| {
            known
                .tokens
                .iter()
                .find(|(_, target)| **target == token)
                .map(|(id, _)| (&known.generation, id))
        });
        if target.is_some_and(|(expected, _)| current.as_ref().ok() != Some(expected)) {
            return Err(Refusal::TargetStale);
        }
        // An unknown token can still report missing consent. No Focus script
        // can run without both a successful Discover and a fresh preflight.
        self.processes.check_consent(current?.pid)?;
        let (expected, id) = target.ok_or(Refusal::TargetStale)?;
        match self.run_checked(Script::Focus(id), expected, &mut skipped, live)? {
            None => Ok(()),
            Some(_) => Err(Refusal::Unavailable),
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
