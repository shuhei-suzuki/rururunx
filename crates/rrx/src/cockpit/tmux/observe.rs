use super::{
    Adapter,
    admission::{Admission, End},
    identity::{self, Row},
    listing::Socket,
    template::Template,
};
use crate::cockpit::{
    assoc::{
        self,
        state::{InferredWait, PaneState, Source, agent},
    },
    binding::{Candidates, DisplayIndex},
    limits::*,
    projection::OverviewClient,
    server::{Pane, Refusal, TargetToken},
};
use crate::runtime::control::TerminalBindingTarget;
use futures_util::{StreamExt, future::join_all, stream};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::time::{self, Instant};
use uuid::Uuid;

pub(super) struct ObservedPane {
    pub admission: Arc<Admission>,
    pub row: Row,
    pub token: TargetToken,
    observed_at: Instant,
    observed_at_ms: i64,
    wait: Result<Option<InferredWait>, ()>,
}

#[derive(Default)]
pub(super) struct Inventory {
    sockets: Vec<(Socket, bool)>,
    servers: HashMap<Uuid, ServerObservation>,
    /// The latest association poll's result for each pane and the working
    /// directory it was computed for. A pane shows it only while it reports
    /// that cwd.
    associations: HashMap<TargetToken, (String, assoc::Observation)>,
    /// Why the latest association poll did not finish; `associations` is
    /// then empty.
    association_error: Option<&'static str>,
}

struct ServerObservation {
    /// The socket name of the admission.
    server: String,
    panes: HashMap<TargetToken, Arc<ObservedPane>>,
    failed: bool,
}

impl ObservedPane {
    fn fresh(&self, now: Instant) -> bool {
        now.duration_since(self.observed_at) < COCKPIT_OBSERVATION_TTL
    }

    pub(super) fn handle(&self) -> Pane {
        Pane {
            identity: self.token,
            admission: self.admission.id,
            restricted_input: self.admission.restricted_input,
        }
    }

    fn display(&self, now: Instant, failed: bool) -> Value {
        let fresh = !failed && self.fresh(now);
        let reason = if failed {
            "observation_unavailable"
        } else {
            "observation_stale"
        };
        let mut state = Source::unknown(reason);
        let mut elapsed = Source::unknown(reason);
        let mut agent_source = Source::unknown(reason);
        let mut last_activity = Source::unavailable(reason);
        if fresh {
            let now_s = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|t| t.as_secs());
            let pane = PaneState {
                dead: self.row.dead,
                dead_status: self.row.dead_status,
                last_output: self.row.last_output.filter(|_| {
                    TMUX_LAST_OUTPUT_PROVEN_VERSIONS
                        .contains(&self.row.identity.generation.version.as_str())
                }),
                session_created: self.row.session_created,
                wait: self.wait.as_ref().ok().and_then(Option::as_ref),
                observed_at_ms: self.observed_at_ms,
            };
            state = if self.wait.is_err() {
                Source::unknown("tail_unavailable")
            } else {
                pane.state(now_s)
            };
            elapsed = pane.elapsed(now_s);
            last_activity = pane.last_activity();
            agent_source = agent(&self.row.command)
                .map_or(Source::unknown("agent_command_unrecognized"), |agent| {
                    Source::inferred(agent, "pane_current_command")
                });
        }
        json!({
            "kind": "terminal", "server": self.admission.socket.name,
            "session": self.row.session, "window": self.row.window,
            "title": self.row.title, "cwd": self.row.cwd,
            "agent": agent_source, "state": state, "last_activity": last_activity,
            "elapsed_seconds": elapsed,
            "target_token": (!self.row.dead && fresh).then_some(self.token),
            // The page applies the same TTL while it redraws a kept page.
            "observed_at_ms": self.observed_at_ms,
            "observation_ttl_ms": observation_ttl_ms(),
        })
    }
}

fn observation_ttl_ms() -> u64 {
    u64::try_from(COCKPIT_OBSERVATION_TTL.as_millis()).unwrap_or(u64::MAX)
}

impl Adapter {
    pub(crate) async fn observe(self: Arc<Self>, overview: OverviewClient) {
        let listed = tokio::sync::Notify::new();
        tokio::join!(
            async {
                let mut interval = time::interval(COCKPIT_OBSERVE_INTERVAL);
                interval.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
                loop {
                    interval.tick().await;
                    self.refresh().await;
                    listed.notify_one();
                }
            },
            async {
                loop {
                    listed.notified().await;
                    self.associate(&overview).await;
                }
            },
        );
    }

    async fn associate(&self, overview: &OverviewClient) {
        let now = Instant::now();
        let panes: HashMap<_, _> = self
            .inventory
            .lock()
            .expect("tmux inventory mutex")
            .servers
            .iter()
            .filter(|(id, server)| !server.failed && self.registry.current(**id))
            .flat_map(|(_, server)| server.panes.values())
            .filter(|pane| pane.fresh(now))
            .map(|pane| (pane.token, Arc::clone(pane)))
            .collect();
        let cwds: HashMap<_, _> = panes
            .values()
            .map(|pane| (pane.token, pane.row.cwd.clone()))
            .collect();
        let targets = cwds
            .iter()
            .map(|(token, cwd)| (*token, cwd.as_str().into()))
            .collect();
        let Some(observed) = overview.associate(targets).await else {
            return;
        };
        self.record_associations(&cwds, observed);
    }

    /// Replace every association with one poll's result for the panes whose
    /// working directories were `cwds`. A poll that could not finish leaves
    /// none: its panes show the reason, never an older result.
    pub(super) fn record_associations(
        &self,
        cwds: &HashMap<TargetToken, String>,
        observed: Result<assoc::Observations, &'static str>,
    ) {
        let mut inventory = self.inventory.lock().expect("tmux inventory mutex");
        match observed {
            Ok(observed) => {
                inventory.associations = observed
                    .into_iter()
                    .filter_map(|(token, association)| {
                        Some((token, (cwds.get(&token)?.clone(), association)))
                    })
                    .collect();
                inventory.association_error = None;
            }
            Err(reason) => {
                inventory.associations.clear();
                inventory.association_error = Some(reason);
            }
        }
    }

    /// Record `association` for the pane `token` at its current cwd.
    #[cfg(test)]
    pub(super) fn set_association(&self, token: TargetToken, association: assoc::Observation) {
        let mut inventory = self.inventory.lock().expect("tmux inventory mutex");
        let cwd = inventory
            .servers
            .values()
            .find_map(|server| server.panes.get(&token))
            .map(|pane| pane.row.cwd.clone())
            .expect("observed pane");
        inventory.associations.insert(token, (cwd, association));
    }

    pub(super) async fn refresh(self: &Arc<Self>) {
        let admissions = self.registry.live();
        let directory = self.directory.clone();
        let sockets: Vec<_> = tokio::task::spawn_blocking(move || {
            directory
                .list()
                .into_iter()
                .map(|socket| {
                    let unconnectable = socket.unconnectable();
                    (socket, unconnectable)
                })
                .collect()
        })
        .await
        .unwrap_or_default();
        for admission in &admissions {
            if !sockets
                .iter()
                .any(|(socket, unconnectable)| !unconnectable && *socket == admission.socket)
            {
                self.expire_admission(admission);
            }
        }
        self.inventory.lock().expect("tmux inventory mutex").sockets = sockets;
        join_all(
            admissions
                .into_iter()
                .filter(|admission| self.registry.current(admission.id))
                .map(|admission| self.observe_server(admission)),
        )
        .await;
        self.inventory
            .lock()
            .expect("tmux inventory mutex")
            .servers
            .retain(|id, _| self.registry.current(*id));
    }

    async fn observe_server(self: &Arc<Self>, admission: Arc<Admission>) {
        let observed_at = Instant::now();
        let observed_at_ms = crate::domain::now_ms();
        let Ok(rows) = self.read_panes(&admission).await else {
            // Also the first listing of an admission: the server row then
            // says the observation is unavailable, not an empty server.
            let mut inventory = self.inventory.lock().expect("tmux inventory mutex");
            inventory
                .servers
                .entry(admission.id)
                .or_insert_with(|| ServerObservation {
                    server: admission.socket.name.clone(),
                    panes: HashMap::new(),
                    failed: true,
                })
                .failed = true;
            self.changes.notify_one();
            return;
        };

        let mut remaining = COCKPIT_TAIL_PANES;
        let observations = stream::iter(rows.into_iter().map(|row| {
            // A pane in a mode shows the mode screen, so its program's
            // screen is not what the operator sees: infer nothing from it.
            // The capture command reads the mode again with the screen.
            let do_tail = !row.dead
                && row.in_mode != Some(true)
                && agent(&row.command).is_some()
                && remaining > 0;
            remaining -= usize::from(do_tail);
            let admission = admission.clone();
            async move {
                let wait = if do_tail {
                    time::timeout_at(observed_at + COCKPIT_OBSERVE_INTERVAL, async {
                        let _permit = self
                            .tail_slots
                            .acquire()
                            .await
                            .expect("tail semaphore open");
                        let reply = self
                            .guarded(admission.clone(), Template::Tail(&row.identity))
                            .await
                            .map_err(|_| ())?;
                        Ok(visible_screen(&reply)?.and_then(|visible| {
                            InferredWait::from_screen(
                                &row.command,
                                visible,
                                crate::domain::now_ms(),
                            )
                        }))
                    })
                    .await
                    .unwrap_or(Err(()))
                } else {
                    Ok(None)
                };
                let token = identity::token(&self.key, &row.identity);
                (
                    token,
                    Arc::new(ObservedPane {
                        token,
                        admission,
                        row,
                        observed_at,
                        observed_at_ms,
                        wait,
                    }),
                )
            }
        }))
        .buffered(COCKPIT_TAIL_PANES)
        .collect()
        .await;
        self.inventory
            .lock()
            .expect("tmux inventory mutex")
            .servers
            .insert(
                admission.id,
                ServerObservation {
                    server: admission.socket.name.clone(),
                    panes: observations,
                    failed: false,
                },
            );
        self.changes.notify_one();
    }

    pub(super) async fn read_panes(
        self: &Arc<Self>,
        admission: &Arc<Admission>,
    ) -> Result<Vec<Row>, Refusal> {
        let list = self
            .guarded(admission.clone(), Template::List(&admission.generation))
            .await?;
        let Some(body) = list.strip_suffix(b"\n") else {
            return Ok(Vec::new());
        };
        // One malformed row makes the whole listing unavailable: the
        // previous observation is not kept, and the admission stays live.
        body.split(|byte| *byte == b'\n')
            .map(|line| Row::parse(&admission.generation, line))
            .collect::<Option<_>>()
            .ok_or(Refusal::TargetStale)
    }

    /// Re-observe using a current admission's own socket and generation.
    /// A persisted target is used exclusively to compare observations.
    pub(in crate::cockpit) async fn binding_observation(
        self: &Arc<Self>,
        target: &TerminalBindingTarget,
    ) -> Result<Option<(TerminalBindingTarget, Option<PathBuf>)>, Refusal> {
        let TerminalBindingTarget::Tmux { generation, .. } = target else {
            return Err(Refusal::TargetStale);
        };
        let admitted = self
            .registry
            .live()
            .into_iter()
            .find(|admission| admission.generation.socket_path == generation.socket_path);
        let Some(admission) = admitted else {
            let directory = self.directory.clone();
            let path = generation.socket_path.clone();
            let present =
                tokio::task::spawn_blocking(move || directory.binding_socket_present(&path))
                    .await
                    .map_err(|_| Refusal::Unavailable)??;
            return if present {
                Err(Refusal::NotAdmitted)
            } else {
                Ok(None)
            };
        };
        let rows = self.read_panes(&admission).await?;
        if !self.registry.current(admission.id) {
            return Err(Refusal::TargetStale);
        }
        let mut matches = rows.into_iter().filter_map(|row| {
            let current = row.identity.binding_target();
            (&current == target).then_some((current, row))
        });
        let observed = matches.next();
        if matches.next().is_some() {
            return Err(Refusal::AmbiguousTerminal);
        }
        Ok(observed
            .filter(|(_, row)| !row.dead)
            .map(|(current, row)| (current, Some(PathBuf::from(row.cwd)))))
    }

    pub(super) fn resolve(&self, token: TargetToken) -> Result<Arc<ObservedPane>, Refusal> {
        let inventory = self.inventory.lock().expect("tmux inventory mutex");
        let now = Instant::now();
        inventory
            .servers
            .values()
            .filter(|server| !server.failed)
            .filter_map(|server| server.panes.get(&token))
            .find(|pane| {
                !pane.row.dead && pane.fresh(now) && self.registry.current(pane.admission.id)
            })
            .cloned()
            .ok_or(Refusal::TargetStale)
    }

    pub(in crate::cockpit) fn resolve_pane(&self, token: TargetToken) -> Result<Pane, Refusal> {
        self.resolve(token).map(|observation| observation.handle())
    }

    pub(in crate::cockpit) fn pane_current(&self, pane: Pane) -> bool {
        self.resolve(pane.identity)
            .is_ok_and(|observation| observation.handle() == pane)
    }

    pub(super) fn observed(&self, pane: Pane) -> Result<Arc<ObservedPane>, Refusal> {
        self.resolve(pane.identity).and_then(|observation| {
            (observation.handle() == pane)
                .then_some(observation)
                .ok_or(Refusal::TargetStale)
        })
    }

    #[cfg(test)]
    pub(crate) fn overview(&self) -> Vec<Value> {
        self.overview_at(&assoc::Current::default())
    }

    /// The terminal entries of one overview. Associations computed from a
    /// projection epoch other than `current` show no value from it.
    #[cfg(test)]
    pub(in crate::cockpit) fn overview_at(&self, current: &assoc::Current) -> Vec<Value> {
        self.overview_with_bindings(current, None)
    }

    pub(in crate::cockpit) fn overview_with_bindings(
        &self,
        current: &assoc::Current,
        bindings: Option<(&DisplayIndex, &Candidates)>,
    ) -> Vec<Value> {
        let inventory = self.inventory.lock().expect("tmux inventory mutex");
        let now = Instant::now();
        // Reserve at least half the response budget for the rrxd projection,
        // and room for the marker that says the list is partial.
        let mut budget = (COCKPIT_OVERVIEW_PAGE_BYTES / 2).saturating_sub(partial(usize::MAX).1);
        let mut result = Vec::new();
        let mut omitted = 0;
        let mut inactive = self.registry.inactive_reasons();
        let mut append = |item: Value, budget: &mut usize| {
            let bytes = item.to_string().len() + 1;
            if let Some(left) = budget.checked_sub(bytes) {
                *budget = left;
                result.push(item);
                Some(result.len() - 1)
            } else {
                omitted += 1;
                None
            }
        };
        for (socket, unconnectable) in &inventory.sockets {
            let end = inactive.remove(&socket.name);
            let state = if *unconnectable {
                "unconnectable"
            } else if self.registry.admitted(socket) {
                "admitted"
            } else {
                "not_admitted"
            };
            let reason = if state == "admitted" {
                inventory
                    .servers
                    .iter()
                    .any(|(id, server)| {
                        server.failed && server.server == socket.name && self.registry.current(*id)
                    })
                    .then_some("observation_unavailable")
            } else {
                end.and_then(End::reason)
            };
            append(server_row(&socket.name, state, reason), &mut budget);
        }
        // A confirmed first contact can fail because the socket disappeared.
        // Keep its outcome visible for as long as the slot retains it.
        for (name, end) in inactive {
            if matches!(end, End::AdmissionFailed) {
                append(server_row(&name, "not_admitted", end.reason()), &mut budget);
            }
        }
        let mut panes: Vec<_> = inventory
            .servers
            .iter()
            .filter(|(id, _)| self.registry.current(**id))
            .flat_map(|(_, server)| server.panes.values().map(move |pane| (pane, server.failed)))
            .collect();
        panes.sort_unstable_by(|(a, _), (b, _)| {
            (&a.admission.socket.name, a.token.0).cmp(&(&b.admission.socket.name, b.token.0))
        });
        // Every pane row is reserved with its association summary and its
        // brief binding, then every closed pane's brief binding row, before
        // any candidate code, association detail, worktree row or binding
        // detail takes bytes.
        let mut shown = Vec::new();
        let mut binding_details = Vec::new();
        let mut seen_bindings = HashSet::new();
        let mut code_targets = Vec::new();
        for (pane, failed) in panes {
            let lookup = if failed {
                assoc::Lookup::Missing("observation_unavailable")
            } else if !pane.fresh(now) {
                assoc::Lookup::Missing("observation_stale")
            } else {
                match inventory.associations.get(&pane.token) {
                    Some((cwd, association)) if *cwd == pane.row.cwd => {
                        assoc::Lookup::Observed(association)
                    }
                    _ => assoc::Lookup::Missing(
                        inventory
                            .association_error
                            .unwrap_or(assoc::PROBE_UNAVAILABLE),
                    ),
                }
            };
            let mut item = pane.display(now, failed);
            let mut detail = None;
            let (lookup, candidate) = if let Some((index, _)) = bindings {
                let target = pane.row.identity.binding_target();
                let fresh = !failed && !pane.row.dead && pane.fresh(now);
                let (lookup, binding) = index.associate(&target, fresh, lookup, current);
                if let Some(view) = binding {
                    if let Some(id) = view.id {
                        seen_bindings.insert(id);
                    }
                    item["binding"] = view.brief;
                    detail = Some(view.full);
                }
                (lookup, (fresh && !lookup.confirmed()).then_some(target))
            } else {
                (lookup, None)
            };
            item["association"] = assoc::summary(lookup, current);
            if let Some(index) = append(item, &mut budget) {
                shown.push((index, lookup));
                binding_details.extend(detail.map(|detail| (index, detail)));
                code_targets.extend(candidate.map(|target| (index, target)));
            }
        }
        // A closed pane's binding row keeps its brief view here; it becomes
        // the full view at the end only if that fits.
        let mut unobserved = Vec::new();
        if let Some((index, _)) = bindings {
            for view in index.unobserved(&seen_bindings, true) {
                let brief = json!({ "kind": "terminal_binding", "binding": view.brief });
                match budget.checked_sub(brief.to_string().len() + 1) {
                    Some(left) => {
                        budget = left;
                        unobserved.push((brief, view.full));
                    }
                    None => omitted += 1,
                }
            }
        }
        // Candidate codes take only what every terminal row and confirmed
        // value left, so a code never displaces a row. A code is issued only
        // when it fits.
        if let Some((_, candidates)) = bindings {
            for (index, target) in code_targets {
                let Some(left) = budget.checked_sub(CANDIDATE_CODE_BYTES) else {
                    break;
                };
                if let Some(code) = candidates.issue(target) {
                    result[index]["candidate_code"] = json!(code);
                    budget = left;
                }
            }
        }
        let lookups: Vec<_> = shown.iter().map(|(_, lookup)| *lookup).collect();
        let (upgrades, worktrees) = assoc::details(&lookups, current, &mut budget);
        for ((index, _), upgrade) in shown.iter().zip(upgrades) {
            if let Some(association) = upgrade {
                result[*index]["association"] = association;
            }
        }
        // A binding's paths and keys replace its brief view only in what is
        // left after every terminal row and association detail.
        for (index, detail) in binding_details {
            let held = result[index]["binding"].to_string().len();
            if let Some(left) = (budget + held).checked_sub(detail.to_string().len()) {
                budget = left;
                result[index]["binding"] = detail;
            }
        }
        result.extend(worktrees);
        for (brief, full) in unobserved {
            let full = json!({ "kind": "terminal_binding", "binding": full });
            let held = brief.to_string().len();
            match (budget + held).checked_sub(full.to_string().len()) {
                Some(left) => {
                    budget = left;
                    result.push(full);
                }
                None => result.push(brief),
            }
        }
        if omitted > 0 {
            result.push(partial(omitted).0);
        }
        result
    }
}

/// The program's screen of a visible-screen reply, or `None` when the pane
/// was in a mode at the capture: the capture is then discarded. A mode line
/// that is not a number makes the reply unusable.
pub(super) fn visible_screen(reply: &[u8]) -> Result<Option<&[u8]>, ()> {
    let end = reply.iter().position(|byte| *byte == b'\n').ok_or(())?;
    let mode = std::str::from_utf8(&reply[..end]).map_err(|_| ())?;
    match identity::in_mode(mode) {
        Some(false) => Ok(Some(&reply[end + 1..])),
        Some(true) => Ok(None),
        None => Err(()),
    }
}

/// What a candidate code adds to a terminal row: the separator, the key and
/// an eight-character base32 value, which JSON never escapes.
const CANDIDATE_CODE_BYTES: usize = r#","candidate_code":"AAAAAAAA""#.len();

fn server_row(name: &str, state: &str, reason: Option<&str>) -> Value {
    json!({"kind": "tmux_server", "server": name, "state": state, "reason": reason})
}

/// The last terminal item when entries did not fit the budget, and its
/// encoded size with the separator.
fn partial(omitted: usize) -> (Value, usize) {
    let item = json!({"kind": "terminals_partial", "omitted": omitted});
    let bytes = item.to_string().len() + 1;
    (item, bytes)
}
