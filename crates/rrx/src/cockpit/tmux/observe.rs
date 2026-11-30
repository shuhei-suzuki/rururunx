use super::{
    Adapter,
    admission::{Admission, End},
    identity::{self, Row},
    listing::Socket,
    template::Template,
};
use crate::cockpit::{
    limits::*,
    sanitize,
    server::{Pane, Refusal, TargetToken},
};
use futures_util::{StreamExt, future::join_all, stream};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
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
    wait: Option<InferredWait>,
}

struct InferredWait {
    rule_id: &'static str,
    observed_at_ms: i64,
}

#[derive(Default)]
pub(super) struct Inventory {
    sockets: Vec<(Socket, bool)>,
    servers: HashMap<Uuid, ServerObservation>,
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
        let agent = agent(&self.row.command);
        let mut last_activity = json!("unavailable");
        let reason = if failed {
            "observation_unavailable"
        } else {
            "observation_stale"
        };
        let mut state = json!({"is": "unknown", "reason": reason});
        let mut elapsed = None;
        let fresh = !failed && self.fresh(now);
        if fresh {
            let now_s = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|t| t.as_secs());
            elapsed = now_s
                .and_then(|now| now.checked_sub(self.row.session_created))
                .map(|seconds| {
                    json!({"is": "inferred", "value": seconds, "rule_id": "session_created",
                    "observed_at_ms": self.observed_at_ms})
                });
            let last_output = self.row.last_output.filter(|_| {
                TMUX_LAST_OUTPUT_PROVEN_VERSIONS
                    .contains(&self.row.identity.generation.version.as_str())
            });
            if let Some(output) = last_output {
                last_activity = json!({"is": "inferred", "value": output, "rule_id": "pane_last_output_time",
                    "observed_at_ms": self.observed_at_ms});
            }
            let inferred = |state| {
                json!({
                    "is": "inferred", "value": state, "observed_at_ms": self.observed_at_ms,
                })
            };
            state = if self.row.dead {
                match self.row.dead_status {
                    Some(0) => inferred("stopped"),
                    Some(_) => inferred("failed"),
                    None => json!({"is": "unknown", "reason": "exit_status_unavailable"}),
                }
            } else if let Some(wait) = &self.wait {
                json!({"is": "inferred", "value": "waiting_for_human",
                    "rule_id": wait.rule_id, "observed_at_ms": wait.observed_at_ms})
            } else if last_output.zip(now_s).is_some_and(|(output, now)| {
                now.checked_sub(output)
                    .is_some_and(|age| age < COCKPIT_ACTIVE_WINDOW.as_secs())
            }) {
                inferred("active")
            } else {
                json!({"is": "unknown", "reason": "no_current_evidence"})
            };
        }
        json!({
            "kind": "terminal", "server": self.admission.socket.name,
            "session": self.row.session, "window": self.row.window,
            "title": self.row.title, "cwd": self.row.cwd,
            "agent": agent.map(|agent| json!({"is": "inferred", "value": agent, "rule_id": "pane_current_command"})),
            "state": state, "last_activity": last_activity, "elapsed_seconds": elapsed,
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

fn agent(command: &str) -> Option<&'static str> {
    match command {
        "codex" => Some("codex"),
        "claude" => Some("claude"),
        _ => None,
    }
}

pub(super) fn infer(command: &str, visible: &[u8]) -> Option<&'static str> {
    let (prompt, footers, id): (&str, &[&str], &str) = match agent(command)? {
        "codex" => (
            "Would you like to run the following command?",
            &["Press enter to confirm or esc to cancel"],
            "codex_command_confirmation",
        ),
        "claude" => (
            "Do you want to proceed?",
            &["Esc to cancel", "Esc to cancel · Tab to amend"],
            "claude_confirmation",
        ),
        _ => return None,
    };
    let visible = sanitize::plain(visible);
    let mut lines = visible
        .lines()
        .rev()
        .map(|line| line.trim().trim_matches('│').trim())
        .filter(|line| !line.is_empty())
        .take(COCKPIT_TAIL_LINES);
    let last = lines.next()?;
    (last == prompt || (footers.contains(&last) && lines.any(|line| line == prompt))).then_some(id)
}

impl Adapter {
    pub(crate) async fn observe(self: Arc<Self>) {
        let mut interval = time::interval(COCKPIT_OBSERVE_INTERVAL);
        interval.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            self.refresh().await;
        }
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
            let do_tail = !row.dead && agent(&row.command).is_some() && remaining > 0;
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
                        let visible = self
                            .guarded(admission.clone(), Template::Tail(&row.identity))
                            .await
                            .ok()?;
                        infer(&row.command, &visible).map(|rule_id| InferredWait {
                            rule_id,
                            observed_at_ms: crate::domain::now_ms(),
                        })
                    })
                    .await
                    .ok()
                    .flatten()
                } else {
                    None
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

    pub(crate) fn overview(&self) -> Vec<Value> {
        let inventory = self.inventory.lock().expect("tmux inventory mutex");
        let now = Instant::now();
        // Reserve at least half the response budget for the rrxd projection,
        // and room for the marker that says the list is partial.
        let mut budget = (COCKPIT_OVERVIEW_PAGE_BYTES / 2).saturating_sub(partial(usize::MAX).1);
        let mut result = Vec::new();
        let mut omitted = 0;
        let mut inactive = self.registry.inactive_reasons();
        let mut append = |item: Value| {
            let bytes = item.to_string().len() + 1;
            if let Some(left) = budget.checked_sub(bytes) {
                budget = left;
                result.push(item);
            } else {
                omitted += 1;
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
            append(server_row(&socket.name, state, reason));
        }
        // A confirmed first contact can fail because the socket disappeared.
        // Keep its outcome visible for as long as the slot retains it.
        for (name, end) in inactive {
            if matches!(end, End::AdmissionFailed) {
                append(server_row(&name, "not_admitted", end.reason()));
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
        for (pane, failed) in panes {
            append(pane.display(now, failed));
        }
        if omitted > 0 {
            result.push(partial(omitted).0);
        }
        result
    }
}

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
