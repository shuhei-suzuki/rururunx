//! Test-only access to the product `State` for the real-tmux P-T13 harness
//! (`cockpit::tmux::outside`). Every call is the product call a WebSocket
//! connection makes; nothing here is in the release build.
use super::{
    Outcome, Pane, Refusal, TargetToken,
    authority::{ConnectionEvents, Input, Record, View},
};
use crate::cockpit::tmux::Adapter;
use std::{sync::Arc, time::Duration};
use tokio::task::JoinHandle;
use uuid::Uuid;

pub(in crate::cockpit) use super::authority::State;

/// The product state with the tmux adapter wired (`with_terminals` without
/// Ghostty).
pub(in crate::cockpit) fn state(adapter: Arc<Adapter>) -> Arc<State> {
    State::with_tmux(adapter)
}

/// One new input-eligible session: a launch code issued and exchanged.
pub(in crate::cockpit) fn session(state: &State) -> Result<Uuid, Refusal> {
    let exchanged = state.exchange(&state.issue(true)?.code)?;
    state.authenticate(&exchanged.token)
}

/// One view of `session` on `pane`, a delivered frame captured through the
/// product backend, and a grant.
pub(in crate::cockpit) struct Viewer {
    state: Arc<State>,
    view: View,
    events: ConnectionEvents,
    grant: Uuid,
    frame: u64,
}

/// A committed delivery and the input it carries.
pub(in crate::cockpit) struct Committed {
    record: Arc<Record>,
    input: Option<Input>,
}

impl Viewer {
    pub(in crate::cockpit) async fn open(
        state: &Arc<State>,
        session: Uuid,
        pane: Pane,
        token: TargetToken,
    ) -> Result<Self, Refusal> {
        let (view, events) = state.open_view(session, token, pane)?;
        let capture = state.backend.capture(pane).await?;
        state.offer(view, capture, tokio::time::Instant::now())?;
        let (frame, mut mark) = state.begin_frame(view).ok_or(Refusal::FrameStale)?;
        mark.delivered();
        // The frame counts as seen when the write mark is dropped, as after
        // a frame written to a socket; only then can a grant follow.
        drop(mark);
        let grant = state.grant(view, token)?;
        Ok(Self {
            state: state.clone(),
            view,
            events,
            grant,
            frame: frame.frame_id,
        })
    }

    pub(in crate::cockpit) fn connection(&self) -> Uuid {
        self.view.id
    }

    /// The product `commit` with this view's grant and seen frame.
    pub(in crate::cockpit) fn commit(
        &self,
        delivery_id: u64,
        bytes: &[u8],
    ) -> Result<Committed, Refusal> {
        let input = Input {
            grant_id: self.grant,
            delivery_id,
            seen_frame_id: self.frame,
            bytes: bytes.to_vec(),
        };
        let record = self.state.commit(self.view, &input)?;
        Ok(Committed {
            record,
            input: Some(input),
        })
    }

    /// Hands a committed delivery to the product `deliver` on its own task.
    pub(in crate::cockpit) fn deliver(&self, committed: &mut Committed) -> JoinHandle<()> {
        let state = self.state.clone();
        let view = self.view;
        let record = committed.record.clone();
        let input = committed.input.take().expect("delivered once");
        tokio::spawn(async move { state.deliver(view, record, input).await })
    }

    /// Whether the view has been invalidated (the locked step has run).
    pub(in crate::cockpit) fn invalidated(&self) -> bool {
        self.events.invalidated.borrow().is_some()
    }

    pub(in crate::cockpit) async fn close(self) {
        self.state.close_view(self.view).await;
    }
}

impl Committed {
    /// The outcome if the delivery has one, `None` while it is in flight.
    pub(in crate::cockpit) async fn outcome(&self) -> Option<Outcome> {
        tokio::time::timeout(Duration::ZERO, self.record.result())
            .await
            .ok()
            .map(|result| result.outcome)
    }
}

/// The completion of a `revoke --all` and the instant the call returned.
pub(in crate::cockpit) struct Completion {
    pub entries: Vec<(Uuid, u64, Outcome)>,
    pub returned: std::time::Instant,
}

/// The product `revoke(None)` (`revoke --all`), its completion as
/// `(connection, delivery, outcome)` triples in the completion's order.
pub(in crate::cockpit) async fn revoke_all(state: Arc<State>) -> Completion {
    let result = state.revoke(None).await;
    let returned = std::time::Instant::now();
    let entries = result
        .expect("revoke --all is never refused")
        .into_iter()
        .map(|entry| (entry.connection_id, entry.delivery_id, entry.outcome))
        .collect();
    Completion { entries, returned }
}
