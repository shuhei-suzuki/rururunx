use super::{
    super::tmux::Adapter,
    Capture, DeliveryClient, IssuedCode, Outcome, Pane, Refusal, Screen, SessionInfo, TargetToken,
    TerminalBackend, Terminals,
    auth::{self, Exchange, SessionSecrets, Sessions},
    limits::*,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::{
    sync::{Notify, Semaphore, watch},
    time::{self, Instant},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct View {
    pub id: Uuid,
    pub target_token: TargetToken,
    pub pane: Pane,
    epoch: u64,
}

pub(super) struct ConnectionEvents {
    pub invalidated: watch::Receiver<Option<Invalidation>>,
    pub frames: Arc<Notify>,
}

struct Connection {
    session: Uuid,
    view: View,
    invalidated: watch::Sender<Option<Invalidation>>,
    disconnected: watch::Sender<bool>,
    frames: Arc<Notify>,
    grant: Option<Grant>,
    in_flight: Option<Arc<Record>>,
    last_delivery: Option<u64>,
    outbound: Option<Frame>,
    writing: Option<watch::Sender<bool>>,
    seen: VecDeque<SeenFrame>,
}

impl Connection {
    fn live(&self) -> bool {
        self.invalidated.borrow().is_none()
    }
}

struct Grant {
    id: Uuid,
    created: Instant,
    last_used: Instant,
    recent_input: VecDeque<Instant>,
}

impl Grant {
    fn live(&self, now: Instant) -> bool {
        now.duration_since(self.created) < GRANT_ABSOLUTE
            && now.duration_since(self.last_used) < GRANT_IDLE
    }
}

#[derive(Clone, Copy)]
struct SeenFrame {
    id: u64,
    captured_at: Instant,
}

impl SeenFrame {
    fn fresh(self, now: Instant) -> bool {
        now.duration_since(self.captured_at) <= COCKPIT_INPUT_FRAME_MAX_AGE
    }
}

#[derive(Serialize)]
pub(super) struct Frame {
    pub(super) frame_id: u64,
    target_token: TargetToken,
    #[serde(flatten)]
    screen: Screen,
    #[serde(skip)]
    captured_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeliveryResult {
    pub(super) connection_id: Uuid,
    pub(super) delivery_id: u64,
    #[serde(flatten)]
    pub(super) outcome: Outcome,
}

#[derive(Serialize)]
struct DeliveryRecord {
    time_ms: i64,
    session_label: String,
    grant_id: Uuid,
    byte_count: usize,
    #[serde(flatten)]
    result: DeliveryResult,
}

pub(super) struct Record {
    connection_id: Uuid,
    delivery_id: u64,
    grant_id: Uuid,
    session_label: String,
    byte_count: usize,
    result: watch::Sender<Option<Outcome>>,
}

impl Record {
    pub(super) async fn result(&self) -> DeliveryResult {
        let mut result = self.result.subscribe();
        let outcome = *result
            .wait_for(Option::is_some)
            .await
            .expect("record owns the sender");
        DeliveryResult {
            connection_id: self.connection_id,
            delivery_id: self.delivery_id,
            outcome: outcome.expect("outcome is set"),
        }
    }
}

pub(super) struct Input {
    pub grant_id: Uuid,
    pub delivery_id: u64,
    pub seen_frame_id: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone)]
pub(super) struct Invalidation {
    records: Vec<Arc<Record>>,
    writes: Vec<watch::Receiver<bool>>,
    pub reason: Refusal,
}

impl Invalidation {
    fn new(reason: Refusal) -> Self {
        Self {
            records: Vec::new(),
            writes: Vec::new(),
            reason,
        }
    }

    pub(super) async fn complete(self) -> Vec<DeliveryResult> {
        for mut write in self.writes {
            // The writer sends true or drops its mark when unwinding.
            let _ = write.wait_for(|done| *done).await;
        }
        let mut results = Vec::with_capacity(self.records.len());
        for record in self.records {
            results.push(record.result().await);
        }
        results.sort_unstable_by_key(|entry| (entry.connection_id, entry.delivery_id));
        results
    }
}

#[derive(Default)]
struct Authority {
    sessions: Sessions,
    connections: HashMap<Uuid, Connection>,
    admissions: HashSet<Uuid>,
    deliveries: VecDeque<DeliveryRecord>,
    next_frame: u64,
}

impl Authority {
    fn live_view(&self, view: View, now: Instant) -> Result<&Connection, Refusal> {
        let connection = self
            .connections
            .get(&view.id)
            .filter(|connection| connection.live() && connection.view == view)
            .ok_or(Refusal::Revoked)?;
        if !self
            .sessions
            .active
            .get(&connection.session)
            .is_some_and(|session| session.live(now))
        {
            return Err(Refusal::Unauthorized);
        }
        Ok(connection)
    }

    fn invalidate_view(
        &mut self,
        id: Uuid,
        reason: Refusal,
        disconnected: bool,
        total: &mut Invalidation,
    ) {
        let Some(connection) = self.connections.get_mut(&id) else {
            return;
        };
        if disconnected {
            connection.disconnected.send_replace(true);
        }
        let mut wait = Invalidation::new(reason);
        wait.records.extend(connection.in_flight.iter().cloned());
        wait.writes
            .extend(connection.writing.iter().map(watch::Sender::subscribe));
        total.records.extend(wait.records.iter().cloned());
        total.writes.extend(wait.writes.iter().cloned());
        if connection.live() {
            connection.view.epoch += 1;
            connection.grant = None;
            connection.outbound = None;
            connection.seen.clear();
            connection.invalidated.send_replace(Some(wait));
        }
    }

    fn invalidate_sessions(&mut self, ids: &[Uuid], reason: Refusal) -> Invalidation {
        for id in ids {
            self.sessions.remove(*id);
        }
        let views: Vec<_> = self
            .connections
            .iter()
            .filter_map(|(id, connection)| ids.contains(&connection.session).then_some(*id))
            .collect();
        let mut invalidation = Invalidation::new(reason);
        for view in views {
            self.invalidate_view(view, reason, false, &mut invalidation);
        }
        invalidation
    }
}

pub(crate) struct State {
    authority: Mutex<Authority>,
    // Orders the synchronous spawn against invalidation. It carries no
    // authority state and is never held while waiting for a child to exit.
    start_gate: Semaphore,
    pub(super) backend: Arc<dyn TerminalBackend>,
    pub(crate) tmux: Option<Arc<Adapter>>,
    pub(in crate::cockpit) ghostty: Option<Arc<super::ghostty::Adapter<'static>>>,
    pub(in crate::cockpit) candidates: super::super::binding::Candidates,
    pub(in crate::cockpit) bindings: super::super::binding::Display,
    #[cfg(test)]
    frame_hook: Mutex<Option<FrameHook>>,
}

/// Pauses the writer once, just after its locked frame re-check.
#[cfg(test)]
pub(super) struct FrameHook {
    pub reached: tokio::sync::oneshot::Sender<()>,
    pub resume: tokio::sync::oneshot::Receiver<()>,
}

impl State {
    #[cfg(test)]
    pub(crate) fn disabled() -> Arc<Self> {
        Self::new(Arc::new(super::Disabled))
    }

    #[cfg(test)]
    pub(crate) fn with_tmux(adapter: Arc<Adapter>) -> Arc<Self> {
        Self::assemble(adapter, None)
    }

    /// The state `serve` runs: both terminal adapters, Ghostty always wired.
    pub(crate) fn with_terminals(
        adapter: Arc<Adapter>,
        ghostty: Arc<super::ghostty::Adapter<'static>>,
    ) -> Arc<Self> {
        Self::assemble(adapter, Some(ghostty))
    }

    fn assemble(
        adapter: Arc<Adapter>,
        ghostty: Option<Arc<super::ghostty::Adapter<'static>>>,
    ) -> Arc<Self> {
        let backend = Arc::new(Terminals {
            tmux: adapter.has_pins().then(|| adapter.clone()),
            ghostty: ghostty.clone(),
        });
        Arc::new(Self::build(backend, Some(adapter), ghostty))
    }

    #[cfg(test)]
    pub(super) fn new(backend: Arc<dyn TerminalBackend>) -> Arc<Self> {
        Arc::new(Self::build(backend, None, None))
    }

    fn build(
        backend: Arc<dyn TerminalBackend>,
        tmux: Option<Arc<Adapter>>,
        ghostty: Option<Arc<super::ghostty::Adapter<'static>>>,
    ) -> Self {
        Self {
            authority: Mutex::new(Authority::default()),
            start_gate: Semaphore::new(1),
            backend,
            tmux,
            ghostty,
            candidates: Default::default(),
            bindings: Default::default(),
            #[cfg(test)]
            frame_hook: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Authority> {
        self.authority.lock().expect("cockpit authority mutex")
    }

    async fn order_start(&self) -> tokio::sync::SemaphorePermit<'_> {
        self.start_gate
            .acquire()
            .await
            .expect("gate is never closed")
    }

    fn pane_current(&self, authority: &Authority, pane: Pane) -> bool {
        self.tmux.as_ref().map_or_else(
            || authority.admissions.contains(&pane.admission),
            |adapter| adapter.pane_current(pane),
        )
    }

    fn live_view<'a>(
        &self,
        authority: &'a Authority,
        view: View,
        now: Instant,
    ) -> Result<&'a Connection, Refusal> {
        let connection = authority.live_view(view, now)?;
        if !self.pane_current(authority, view.pane) {
            return Err(Refusal::TargetStale);
        }
        Ok(connection)
    }

    pub(crate) async fn unadmit(&self, name: &str) -> Result<Vec<DeliveryResult>, Refusal> {
        let adapter = self.tmux.as_ref().ok_or(Refusal::TerminalDisabled)?;
        let (revocation, invalidation) = {
            let _gate = self.order_start().await;
            let revocation = adapter
                .revoke_admission(name)?
                .ok_or(Refusal::NotAdmitted)?;
            let mut authority = self.lock();
            let reason = Refusal::TargetStale;
            let views: Vec<_> = authority
                .connections
                .values()
                .filter_map(|connection| {
                    (connection.view.pane.admission == revocation.id).then_some(connection.view.id)
                })
                .collect();
            let mut invalidation = Invalidation::new(reason);
            for view in views {
                authority.invalidate_view(view, reason, false, &mut invalidation);
            }
            (revocation, invalidation)
        };
        let had_admission = revocation.had_admission;
        revocation.complete().await;
        let deliveries = invalidation.complete().await;
        if had_admission {
            Ok(deliveries)
        } else {
            Err(Refusal::NotAdmitted)
        }
    }

    pub(crate) fn issue(&self, input_eligible: bool) -> Result<IssuedCode, Refusal> {
        let code = auth::launch_code()?;
        self.lock()
            .sessions
            .issue(code, input_eligible, Instant::now())
    }

    pub(super) fn exchange(&self, code: &str) -> Result<Exchange, Refusal> {
        let secrets = SessionSecrets::generate()?;
        self.lock().sessions.exchange(code, secrets, Instant::now())
    }

    /// Authentication without a connection budget, for tests only: every
    /// production request authenticates through `authenticate_admitted`.
    #[cfg(test)]
    pub(super) fn authenticate(&self, token: &str) -> Result<Uuid, Refusal> {
        self.lock().sessions.authenticate(token, Instant::now())
    }

    /// Authenticate a request of a connection that may still hold a
    /// pre-authentication slot. `admit` leaves the slot (see
    /// `ConnectionBudget::authenticated`); only when it succeeds does the
    /// session's idle clock move. The pool lock taken by `admit` never takes
    /// the authority lock, so the nesting cannot deadlock.
    pub(super) fn authenticate_admitted(
        &self,
        token: &str,
        admit: impl FnOnce() -> bool,
    ) -> Result<Uuid, Refusal> {
        self.lock()
            .sessions
            .authenticate_if(token, Instant::now(), admit)
    }

    pub(super) fn permit_ghostty_request(&self, session: Uuid) -> Result<(), Refusal> {
        self.lock()
            .sessions
            .permit_ghostty_request(session, Instant::now())
    }

    pub(super) fn session_live(&self, id: Uuid) -> bool {
        let authority = self.lock();
        authority
            .sessions
            .active
            .get(&id)
            .is_some_and(|session| session.live(Instant::now()))
    }

    pub(crate) fn sessions(&self) -> Vec<SessionInfo> {
        let authority = self.lock();
        let now = Instant::now();
        let mut sessions: Vec<_> = authority
            .sessions
            .active
            .values()
            .filter(|session| session.live(now))
            .map(|session| session.info.clone())
            .collect();
        sessions.sort_unstable_by_key(|session| (session.created_at_ms, session.label.clone()));
        sessions
    }

    pub(crate) async fn revoke(&self, label: Option<&str>) -> Result<Vec<DeliveryResult>, Refusal> {
        let invalidation = {
            let _gate = self.order_start().await;
            let mut authority = self.lock();
            let mut ids: Vec<_> = authority
                .sessions
                .active
                .iter()
                .filter_map(|(id, session)| {
                    label
                        .is_none_or(|label| label == session.info.label)
                        .then_some(*id)
                })
                .collect();
            if label.is_none() {
                authority.sessions.revoke_launches();
                // Include views from another revocation already waiting for completion.
                ids.extend(
                    authority
                        .connections
                        .values()
                        .map(|connection| connection.session),
                );
            } else if ids.is_empty() {
                return Err(Refusal::Unauthorized);
            }
            authority.invalidate_sessions(&ids, Refusal::Revoked)
        };
        Ok(invalidation.complete().await)
    }

    pub(super) async fn end_session(&self, session: Uuid) -> Vec<DeliveryResult> {
        let invalidation = {
            let _gate = self.order_start().await;
            self.lock()
                .invalidate_sessions(&[session], Refusal::Revoked)
        };
        invalidation.complete().await
    }

    pub(crate) async fn expire(&self) {
        let _gate = self.order_start().await;
        let mut authority = self.lock();
        let now = Instant::now();
        authority.sessions.forget_expired_launches(now);
        let expired: Vec<_> = authority
            .sessions
            .active
            .iter()
            .filter_map(|(id, session)| (!session.live(now)).then_some(*id))
            .collect();
        authority.invalidate_sessions(&expired, Refusal::Revoked);
        let stale: Vec<_> = authority
            .connections
            .values()
            .filter_map(|connection| {
                (connection.live() && !self.pane_current(&authority, connection.view.pane))
                    .then_some(connection.view.id)
            })
            .collect();
        let reason = Refusal::TargetStale;
        for view in stale {
            authority.invalidate_view(view, reason, false, &mut Invalidation::new(reason));
        }
        for connection in authority.connections.values_mut() {
            if connection
                .grant
                .as_ref()
                .is_some_and(|grant| !grant.live(now))
            {
                connection.grant = None;
            }
        }
    }

    pub(super) fn open_view(
        &self,
        session: Uuid,
        token: TargetToken,
        pane: Pane,
    ) -> Result<(View, ConnectionEvents), Refusal> {
        let id = Uuid::new_v4();
        let mut authority = self.lock();
        authority.sessions.touch(session, Instant::now())?;
        if !self.pane_current(&authority, pane) {
            return Err(Refusal::TargetStale);
        }
        if authority.connections.len() >= COCKPIT_MAX_VIEWS
            || authority.connections.contains_key(&id)
        {
            return Err(Refusal::Busy);
        }
        let view = View {
            id,
            target_token: token,
            pane,
            epoch: 0,
        };
        let (invalidated, invalidation) = watch::channel(None);
        let (disconnected, _) = watch::channel(false);
        let frames = Arc::new(Notify::new());
        authority.connections.insert(
            id,
            Connection {
                session,
                view,
                invalidated,
                disconnected,
                frames: frames.clone(),
                grant: None,
                in_flight: None,
                last_delivery: None,
                outbound: None,
                writing: None,
                seen: VecDeque::new(),
            },
        );
        Ok((
            view,
            ConnectionEvents {
                invalidated: invalidation,
                frames,
            },
        ))
    }

    pub(super) async fn invalidate_view(&self, view: View, reason: Refusal) {
        let _gate = self.order_start().await;
        self.lock()
            .invalidate_view(view.id, reason, false, &mut Invalidation::new(reason));
    }

    /// Record that the transport of a view has ended. It takes only the
    /// authority lock: a start waiting at the gate then refuses, and a
    /// started delivery stops and resolves `unknown`. A delivery is started
    /// once its final check under the start gate passes, so a disconnect
    /// after that check does not cancel the spawn and nothing is resent.
    pub(super) fn disconnect(&self, view: View) {
        if let Some(connection) = self.lock().connections.get(&view.id) {
            connection.disconnected.send_replace(true);
        }
    }

    pub(super) async fn close_view(&self, view: View) {
        let invalidation = {
            let _gate = self.order_start().await;
            let mut invalidation = Invalidation::new(Refusal::Revoked);
            self.lock()
                .invalidate_view(view.id, Refusal::Revoked, true, &mut invalidation);
            invalidation
        };
        invalidation.complete().await;
        self.lock().connections.remove(&view.id);
    }

    pub(super) fn grant(&self, view: View, token: TargetToken) -> Result<Uuid, Refusal> {
        let id = Uuid::new_v4();
        let mut authority = self.lock();
        let now = Instant::now();
        let session = self.live_view(&authority, view, now)?.session;
        if !authority.sessions.touch(session, now)?.info.input_eligible {
            return Err(Refusal::InputNotEligible);
        }
        let connection = authority.connections.get_mut(&view.id).expect("live view");
        if connection.in_flight.is_some() {
            return Err(Refusal::Busy);
        }
        if token != view.target_token {
            return Err(Refusal::TargetStale);
        }
        if !connection.seen.back().is_some_and(|frame| frame.fresh(now)) {
            return Err(Refusal::FrameStale);
        }
        connection.grant = Some(Grant {
            id,
            created: now,
            last_used: now,
            recent_input: VecDeque::new(),
        });
        Ok(id)
    }

    pub(super) fn commit(&self, view: View, input: &Input) -> Result<Arc<Record>, Refusal> {
        let mut authority = self.lock();
        let now = Instant::now();
        let session = self.live_view(&authority, view, now)?.session;
        let session = authority.sessions.touch(session, now)?;
        if !session.info.input_eligible {
            return Err(Refusal::InputNotEligible);
        }
        let session_label = session.info.label.clone();
        let connection = authority.connections.get_mut(&view.id).expect("live view");
        if connection.in_flight.is_some() {
            return Err(Refusal::Busy);
        }
        let grant = connection
            .grant
            .as_mut()
            .filter(|grant| grant.id == input.grant_id && grant.live(now))
            .ok_or(Refusal::GrantRequired)?;
        if !connection
            .seen
            .iter()
            .any(|frame| frame.id == input.seen_frame_id && frame.fresh(now))
        {
            return Err(Refusal::FrameStale);
        }
        if connection
            .last_delivery
            .is_some_and(|last| input.delivery_id <= last)
        {
            return Err(Refusal::Replayed);
        }
        if input.bytes.is_empty() || input.bytes.len() > COCKPIT_INPUT_FRAME_BYTES {
            return Err(Refusal::InvalidInput);
        }
        if view.pane.restricted_input
            && !input
                .bytes
                .iter()
                .all(|byte| TMUX_RESTRICTED_INPUT_BYTES.contains(byte))
        {
            return Err(Refusal::InputBytesUnsupported);
        }
        while grant
            .recent_input
            .front()
            .is_some_and(|sent| now.duration_since(*sent) >= std::time::Duration::from_secs(1))
        {
            grant.recent_input.pop_front();
        }
        if grant.recent_input.len() >= COCKPIT_INPUT_FRAMES_PER_SECOND {
            return Err(Refusal::RateLimited);
        }
        let record = Arc::new(Record {
            connection_id: view.id,
            delivery_id: input.delivery_id,
            grant_id: grant.id,
            session_label,
            byte_count: input.bytes.len(),
            result: watch::channel(None).0,
        });
        connection.last_delivery = Some(input.delivery_id);
        connection.in_flight = Some(record.clone());
        grant.last_used = now;
        grant.recent_input.push_back(now);
        Ok(record)
    }

    async fn start(
        &self,
        view: View,
        record: &Record,
        bytes: &[u8],
    ) -> Result<(Box<dyn DeliveryClient>, watch::Receiver<bool>), Outcome> {
        let prepared = self
            .backend
            .prepare_delivery(view.pane, bytes)
            .map_err(Outcome::Refused)?;
        let _gate = self.order_start().await;
        let disconnected = {
            let authority = self.lock();
            let connection = authority
                .connections
                .get(&view.id)
                .ok_or(Outcome::Unknown)?;
            if *connection.disconnected.borrow() {
                return Err(Outcome::Unknown);
            }
            let now = Instant::now();
            self.live_view(&authority, view, now)
                .map_err(Outcome::Refused)?;
            let still_current = connection
                .in_flight
                .as_ref()
                .is_some_and(|pending| std::ptr::eq(pending.as_ref(), record));
            if !still_current
                || !connection
                    .grant
                    .as_ref()
                    .is_some_and(|grant| grant.id == record.grant_id && grant.live(now))
            {
                return Err(Outcome::Refused(Refusal::Revoked));
            }
            connection.disconnected.subscribe()
        };
        let child = prepared().map_err(Outcome::Refused)?;
        Ok((child, disconnected))
    }

    pub(super) async fn deliver(&self, view: View, record: Arc<Record>, input: Input) {
        let outcome = match self.start(view, &record, &input.bytes).await {
            Err(outcome) => outcome,
            Ok((mut child, mut disconnected)) => {
                let finished = tokio::select! {
                    biased;
                    _ = disconnected.wait_for(|gone| *gone) => None,
                    result = time::timeout(TMUX_COMMAND_TIMEOUT, child.wait()) => result.ok(),
                };
                match finished {
                    Some(outcome) => outcome,
                    None => {
                        child.stop().await;
                        Outcome::Unknown
                    }
                }
            }
        };
        self.finish_delivery(&record, outcome);
    }

    pub(super) fn finish_delivery(&self, record: &Record, outcome: Outcome) {
        let time_ms = crate::domain::now_ms();
        let mut authority = self.lock();
        if record.result.borrow().is_some() {
            return;
        }
        let mut outcome = outcome;
        if let Some(connection) = authority.connections.get_mut(&record.connection_id) {
            if *connection.disconnected.borrow() {
                outcome = Outcome::Unknown;
            }
            if outcome != Outcome::AcceptedByTmux
                && connection
                    .grant
                    .as_ref()
                    .is_some_and(|grant| grant.id == record.grant_id)
            {
                connection.grant = None;
                connection.seen.clear();
            }
            if connection
                .in_flight
                .as_ref()
                .is_some_and(|pending| std::ptr::eq(pending.as_ref(), record))
            {
                connection.in_flight = None;
            }
        }
        if authority.deliveries.len() >= DELIVERY_RING {
            authority.deliveries.pop_front();
        }
        authority.deliveries.push_back(DeliveryRecord {
            time_ms,
            session_label: record.session_label.clone(),
            grant_id: record.grant_id,
            byte_count: record.byte_count,
            result: DeliveryResult {
                connection_id: record.connection_id,
                delivery_id: record.delivery_id,
                outcome,
            },
        });
        record.result.send_replace(Some(outcome));
    }

    pub(super) fn offer(
        &self,
        view: View,
        capture: Capture,
        captured_at: Instant,
    ) -> Result<(), Refusal> {
        if capture.pane.identity != view.pane.identity
            || capture.pane.admission != view.pane.admission
            || capture.pane.restricted_input != view.pane.restricted_input
        {
            return Err(Refusal::TargetStale);
        }
        if capture.screen.cells.len() > COCKPIT_FRAME_BYTES {
            return Err(Refusal::TooLarge);
        }
        let mut authority = self.lock();
        self.live_view(&authority, view, Instant::now())?;
        authority.next_frame += 1;
        let frame_id = authority.next_frame;
        let connection = authority.connections.get_mut(&view.id).expect("live view");
        connection.outbound = Some(Frame {
            frame_id,
            target_token: view.target_token,
            screen: capture.screen,
            captured_at,
        });
        connection.frames.notify_one();
        Ok(())
    }

    pub(super) fn begin_frame(self: &Arc<Self>, view: View) -> Option<(Frame, FrameWrite)> {
        let mut authority = self.lock();
        self.live_view(&authority, view, Instant::now()).ok()?;
        let connection = authority.connections.get_mut(&view.id)?;
        if connection.writing.is_some() {
            return None;
        }
        let frame = connection.outbound.take()?;
        connection.writing = Some(watch::channel(false).0);
        let mark = FrameWrite {
            state: self.clone(),
            view,
            seen: SeenFrame {
                id: frame.frame_id,
                captured_at: frame.captured_at,
            },
            delivered: false,
        };
        Some((frame, mark))
    }
}

#[cfg(test)]
impl State {
    pub(super) fn admit_fixture(&self, pane: Pane) {
        self.lock().admissions.insert(pane.admission);
    }

    pub(super) fn ring_fixture(&self) -> String {
        serde_json::to_string(&self.lock().deliveries).unwrap()
    }

    pub(super) fn live_fixture_view(&self, id: Uuid) -> View {
        self.lock().connections[&id].view
    }

    pub(super) fn disconnected_fixture(&self, id: Uuid) -> bool {
        self.lock()
            .connections
            .get(&id)
            .is_some_and(|connection| *connection.disconnected.borrow())
    }

    pub(super) fn invalidated_fixture(&self, id: Uuid) -> bool {
        self.lock()
            .connections
            .get(&id)
            .is_none_or(|connection| !connection.live())
    }

    pub(super) fn in_flight_fixture(&self, id: Uuid) -> bool {
        self.lock()
            .connections
            .get(&id)
            .is_some_and(|connection| connection.in_flight.is_some())
    }

    pub(super) async fn start_gate_fixture(&self) -> tokio::sync::SemaphorePermit<'_> {
        self.order_start().await
    }

    /// Install a newer grant while a record of the old grant is unresolved,
    /// which the public transitions refuse as busy.
    pub(super) fn replace_grant_fixture(&self, view: View) -> Uuid {
        let id = Uuid::new_v4();
        let now = Instant::now();
        let mut authority = self.lock();
        authority.connections.get_mut(&view.id).unwrap().grant = Some(Grant {
            id,
            created: now,
            last_used: now,
            recent_input: VecDeque::new(),
        });
        id
    }

    pub(super) fn pause_frame_fixture(&self, hook: FrameHook) {
        *self.frame_hook.lock().unwrap() = Some(hook);
    }

    pub(super) async fn frame_marked_fixture(&self) {
        let hook = self.frame_hook.lock().unwrap().take();
        if let Some(FrameHook { reached, resume }) = hook {
            let _ = reached.send(());
            let _ = resume.await;
        }
    }
}

pub(super) struct FrameWrite {
    state: Arc<State>,
    view: View,
    seen: SeenFrame,
    delivered: bool,
}

impl FrameWrite {
    pub(super) fn delivered(&mut self) {
        self.delivered = true;
    }
}

impl Drop for FrameWrite {
    fn drop(&mut self) {
        let mut authority = self.state.lock();
        if let Some(connection) = authority.connections.get_mut(&self.view.id) {
            if self.delivered && connection.live() {
                if connection.seen.len() >= COCKPIT_FRAME_IDS {
                    connection.seen.pop_front();
                }
                connection.seen.push_back(self.seen);
            }
            if let Some(mark) = connection.writing.take() {
                mark.send_replace(true);
            }
        }
    }
}
