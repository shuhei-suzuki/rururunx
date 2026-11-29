use super::{
    authority::{ConnectionEvents, Input, View},
    http::{self, CSP, HOST_REFUSED, Reply},
    limits::*,
    listener::{ConnectionBudget, loopback},
    *,
};
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request, StatusCode, body::Bytes, header};
use serde_json::{Value, json};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc, oneshot},
    task::JoinHandle,
    time::{self, Instant},
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        protocol::{
            Role,
            frame::{
                Frame as WireFrame,
                coding::{CloseCode, Data, OpCode},
            },
        },
    },
};

const HOST: &str = "127.0.0.1:34567";
const ORIGIN: &str = "http://127.0.0.1:34567";
const MARKER: &str = "synthetic terminal output 659649";

fn server(state: Arc<State>) -> Arc<Server> {
    let (overview, _) = OverviewClient::channel();
    Arc::new(Server {
        host: HOST.into(),
        origin: ORIGIN.into(),
        state,
        overview,
    })
}

fn budget() -> Arc<ConnectionBudget> {
    ConnectionBudget::reserve(
        &Arc::new(Semaphore::new(COCKPIT_CONNECTIONS)),
        &Arc::new(Semaphore::new(COCKPIT_PREAUTH_CONNECTIONS)),
    )
    .unwrap()
}

fn api(path: &str, body: Value) -> Request<Full<Bytes>> {
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-rrx-build", BUILD_ID)
        .header("sec-fetch-site", "same-origin")
        .body(Full::new(serde_json::to_vec(&body).unwrap().into()))
        .unwrap()
}

fn ws_request() -> Request<Full<Bytes>> {
    Request::builder()
        .uri("/ws/pane")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, ORIGIN)
        .header("sec-websocket-protocol", ws::subprotocol())
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .header("sec-websocket-version", "13")
        .header(header::UPGRADE, "websocket")
        .header(header::CONNECTION, "upgrade")
        .body(Full::default())
        .unwrap()
}

async fn dispatch(server: &Arc<Server>, request: Request<Full<Bytes>>) -> Reply {
    http::handle(server, request, &budget()).await.unwrap()
}

async fn body(reply: Reply) -> Bytes {
    reply.into_body().collect().await.unwrap().to_bytes()
}

// T-HOST mutation: accept a localhost alias or skip the exact port check.
#[tokio::test]
async fn t_host_only_canonical_address() {
    let server = server(State::disabled());
    for host in [
        None,
        Some("localhost:34567"),
        Some("127.0.0.1.evil:34567"),
        Some("127.0.0.1:1"),
        Some("[::1]:34567"),
    ] {
        let mut request = Request::builder()
            .uri("/")
            .body(Full::<Bytes>::default())
            .unwrap();
        if let Some(host) = host {
            request
                .headers_mut()
                .insert(header::HOST, host.parse().unwrap());
        }
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::MISDIRECTED_REQUEST);
        assert_eq!(body(reply).await.as_ref(), HOST_REFUSED);
    }
    let mut request = Request::builder()
        .uri("/")
        .header(header::HOST, HOST)
        .body(Full::<Bytes>::default())
        .unwrap();
    request
        .headers_mut()
        .append(header::HOST, HOST.parse().unwrap());
    assert_eq!(
        dispatch(&server, request).await.status(),
        StatusCode::MISDIRECTED_REQUEST
    );
    let request = Request::builder()
        .uri("/")
        .header(header::HOST, HOST)
        .body(Full::<Bytes>::default())
        .unwrap();
    assert_eq!(dispatch(&server, request).await.status(), StatusCode::OK);
}

// T-ORIGIN mutation: skip the API Origin check or WS build-specific subprotocol.
#[tokio::test]
async fn t_origin_checks_http_and_upgrade() {
    let server = server(State::disabled());
    for origin in [
        None,
        Some("null"),
        Some("https://example.invalid"),
        Some("http://127.0.0.1:1"),
    ] {
        let mut request = api("/api/session", json!({}));
        request.headers_mut().remove(header::ORIGIN);
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert(header::ORIGIN, origin.parse().unwrap());
        }
        assert_eq!(
            dispatch(&server, request).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    let mut request = api("/api/session", json!({}));
    *request.method_mut() = Method::GET;
    assert_eq!(
        dispatch(&server, request).await.status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    for (name, value, expected) in [
        (
            "content-type",
            "application/x-www-form-urlencoded",
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        ("sec-fetch-site", "cross-site", StatusCode::FORBIDDEN),
        ("x-rrx-build", "previous-build", StatusCode::CONFLICT),
    ] {
        let mut request = api("/api/session", json!({}));
        request.headers_mut().insert(name, value.parse().unwrap());
        assert_eq!(dispatch(&server, request).await.status(), expected);
    }
    let mut request = api("/api/session", json!({}));
    request.headers_mut().remove("x-rrx-build");
    assert_eq!(
        dispatch(&server, request).await.status(),
        StatusCode::CONFLICT
    );
    let mut request = ws_request();
    request
        .headers_mut()
        .insert(header::ORIGIN, "null".parse().unwrap());
    assert_eq!(
        dispatch(&server, request).await.status(),
        StatusCode::FORBIDDEN
    );
    let mut request = ws_request();
    request.headers_mut().insert(
        "sec-websocket-protocol",
        "rrx-cockpit.other".parse().unwrap(),
    );
    assert_eq!(
        dispatch(&server, request).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        dispatch(&server, ws_request()).await.status(),
        StatusCode::SWITCHING_PROTOCOLS
    );
}

// T-NOCRED mutation: add a Set-Cookie or any Access-Control header.
#[tokio::test]
async fn t_nocred_and_security_headers_on_success_and_refusal() {
    let server = server(State::disabled());
    let issued = server.state.issue(false).unwrap();
    for request in [
        Request::builder()
            .uri("/")
            .header(header::HOST, HOST)
            .body(Full::default())
            .unwrap(),
        Request::builder().uri("/").body(Full::default()).unwrap(),
        api("/api/session", json!({"code": issued.code})),
        api("/api/session", json!({"unknown": true})),
        api("/api/overview", json!({})),
        api("/api/control", json!({})),
        ws_request(),
    ] {
        let reply = dispatch(&server, request).await;
        let headers = reply.headers();
        assert!(!headers.contains_key(header::SET_COOKIE));
        assert!(
            headers
                .keys()
                .all(|name| !name.as_str().starts_with("access-control-"))
        );
        for (name, value) in [
            ("cache-control", "no-store"),
            ("content-security-policy", CSP),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("cross-origin-opener-policy", "same-origin"),
            ("cross-origin-resource-policy", "same-origin"),
        ] {
            assert_eq!(headers[name], value);
        }
    }
}

// T-AUTH mutation: consume the launch code in a second lock section, or omit expiry.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t_auth_one_atomic_exchange_and_process_local_token() {
    let state = State::disabled();
    let mut issued = state.issue(true).unwrap();
    let start = Arc::new(tokio::sync::Barrier::new(32));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..32 {
        let state = state.clone();
        let code = issued.code.clone();
        let start = start.clone();
        tasks.spawn(async move {
            start.wait().await;
            state.exchange(&code)
        });
    }
    let mut successes = Vec::new();
    while let Some(result) = tasks.join_next().await {
        match result.unwrap() {
            Ok(exchange) => successes.push(exchange),
            Err(reason) => assert_eq!(reason, Refusal::Unauthorized),
        }
    }
    assert_eq!(successes.len(), 1);
    let exchanged = successes.pop().unwrap();
    assert!(exchanged.input_eligible);
    let label = issued
        .exchanged
        .wait_for(Option::is_some)
        .await
        .unwrap()
        .clone();
    assert_eq!(label.as_deref(), Some(exchanged.label.as_str()));
    assert!(state.authenticate(&exchanged.token).is_ok());
    assert_eq!(
        State::disabled().authenticate(&exchanged.token),
        Err(Refusal::Unauthorized)
    );
}

// T-AUTH mutation: accept a code/session at its exact monotonic expiry.
#[tokio::test(start_paused = true)]
async fn t_auth_launch_idle_and_absolute_expiration() {
    let state = State::disabled();
    let expired = state.issue(false).unwrap();
    time::advance(LAUNCH_CODE_TTL).await;
    assert!(matches!(
        state.exchange(&expired.code),
        Err(Refusal::Unauthorized)
    ));
    let token = new_token(&state, false);
    time::advance(SESSION_IDLE).await;
    assert_eq!(state.authenticate(&token), Err(Refusal::Unauthorized));
    let token = new_token(&state, false);
    let deadline = Instant::now() + SESSION_ABSOLUTE;
    while Instant::now() < deadline {
        time::sleep_until((Instant::now() + SESSION_IDLE / 2).min(deadline)).await;
        if Instant::now() < deadline {
            assert!(state.authenticate(&token).is_ok());
        }
    }
    assert_eq!(state.authenticate(&token), Err(Refusal::Unauthorized));
}

fn new_token(state: &State, eligible: bool) -> String {
    state
        .exchange(&state.issue(eligible).unwrap().code)
        .unwrap()
        .token
}

struct Spawned {
    identity: Uuid,
    result: oneshot::Sender<Outcome>,
}

struct Fake {
    target: TargetToken,
    pane: Pane,
    spawned: mpsc::UnboundedSender<Spawned>,
    count: AtomicUsize,
    stops: Arc<AtomicUsize>,
}

impl TerminalBackend for Fake {
    fn resolve_pane(&self, token: TargetToken) -> Result<Pane, Refusal> {
        (token == self.target)
            .then_some(self.pane)
            .ok_or(Refusal::TargetStale)
    }

    fn capture(&self, pane: Pane) -> BackendFuture<'_, Result<Capture, Refusal>> {
        Box::pin(async move { Ok(capture(pane)) })
    }

    fn spawn_delivery(
        &self,
        pane: Pane,
        _bytes: &[u8],
    ) -> Result<Box<dyn DeliveryClient>, Refusal> {
        self.count.fetch_add(1, Ordering::SeqCst);
        let (result, receiver) = oneshot::channel();
        // The fake has handed off the command when this event is recorded.
        self.spawned
            .send(Spawned {
                identity: pane.identity,
                result,
            })
            .unwrap();
        Ok(Box::new(FakeClient {
            receiver,
            stops: self.stops.clone(),
        }))
    }

    fn ghostty_discover(&self) -> Result<(), Refusal> {
        Err(Refusal::TerminalDisabled)
    }
    fn ghostty_focus(&self, _: TargetToken) -> Result<(), Refusal> {
        Err(Refusal::TerminalDisabled)
    }
}

struct FakeClient {
    receiver: oneshot::Receiver<Outcome>,
    stops: Arc<AtomicUsize>,
}

impl DeliveryClient for FakeClient {
    fn wait(&mut self) -> BackendFuture<'_, Outcome> {
        Box::pin(async { (&mut self.receiver).await.unwrap_or(Outcome::Unknown) })
    }

    fn stop(self: Box<Self>) -> BackendFuture<'static, ()> {
        Box::pin(async move {
            self.stops.fetch_add(1, Ordering::SeqCst);
        })
    }
}

fn pane() -> Pane {
    Pane {
        identity: Uuid::new_v4(),
        admission: Uuid::new_v4(),
        restricted_input: false,
    }
}

fn fixture() -> (Arc<State>, Arc<Fake>, mpsc::UnboundedReceiver<Spawned>) {
    let (spawned, events) = mpsc::unbounded_channel();
    let fake = Arc::new(Fake {
        target: TargetToken([1; 32]),
        pane: pane(),
        spawned,
        count: AtomicUsize::new(0),
        stops: Arc::new(AtomicUsize::new(0)),
    });
    let state = State::new(fake.clone());
    state.admit_fixture(fake.pane);
    (state, fake, events)
}

fn capture(pane: Pane) -> Capture {
    Capture {
        pane,
        screen: Screen {
            width: 100,
            height: 30,
            cursor: Some([0, 0]),
            alternate_on: false,
            mode_on: false,
            cells: MARKER.repeat(64),
        },
    }
}

fn view(state: &State, pane: Pane, eligible: bool) -> (View, ConnectionEvents, String) {
    // Create independent sessions so --all crosses session boundaries.
    state.admit_fixture(pane);
    let exchanged = state
        .exchange(&state.issue(eligible).unwrap().code)
        .unwrap();
    let session = state.authenticate(&exchanged.token).unwrap();
    let (view, events) = state
        .open_view(session, TargetToken([2; 32]), pane)
        .unwrap();
    (view, events, exchanged.label)
}

fn show(state: &Arc<State>, view: View) -> u64 {
    state
        .offer(view, capture(view.pane), Instant::now())
        .unwrap();
    let (frame, mut mark) = state.begin_frame(view).unwrap();
    mark.delivered();
    frame.frame_id
}

fn input(grant_id: Uuid, delivery_id: u64, seen_frame_id: u64) -> Input {
    Input {
        grant_id,
        delivery_id,
        seen_frame_id,
        bytes: MARKER.as_bytes().to_vec(),
    }
}

// T-SEP mutation: use view authentication as sufficient authority for input or a ControlAction.
#[tokio::test]
async fn t_sep_view_only_cannot_grant_and_http_has_no_write_route() {
    let (state, fake, _) = fixture();
    let (read_only, _, _) = view(&state, fake.pane, false);
    let frame_id = show(&state, read_only);
    assert_eq!(
        state.grant(read_only, read_only.target_token),
        Err(Refusal::InputNotEligible)
    );
    assert!(matches!(
        state.commit(read_only, &input(Uuid::nil(), 1, frame_id)),
        Err(Refusal::InputNotEligible)
    ));
    let (eligible, _, _) = view(&state, fake.pane, true);
    let frame_id = show(&state, eligible);
    assert!(matches!(
        state.commit(eligible, &input(Uuid::nil(), 1, frame_id)),
        Err(Refusal::GrantRequired)
    ));
    let authorization = format!("Bearer {}", new_token(&state, true));
    let server = server(state);
    for route in ["/api/admit", "/api/bind", "/api/unbind", "/api/control"] {
        let mut request = api(route, json!({}));
        request
            .headers_mut()
            .insert(header::AUTHORIZATION, authorization.parse().unwrap());
        assert_eq!(
            dispatch(&server, request).await.status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(fake.count.load(Ordering::SeqCst), 0);
}

// T-NOAUTO mutation: let pane creation, observation or reconnection create a grant.
#[tokio::test]
async fn t_noauto_admission_capture_and_reconnect_never_grant() {
    let (state, fake, _) = fixture();
    let token = new_token(&state, true);
    let session = state.authenticate(&token).unwrap();
    let (view, _) = state.open_view(session, fake.target, fake.pane).unwrap();
    let frame = show(&state, view);
    let mut discover = api("/api/ghostty/discover", json!({}));
    discover.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    let reply = dispatch(&server(state.clone()), discover).await;
    assert_eq!(reply.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body(reply).await.as_ref(),
        br#"{"error":"terminal_disabled"}"#
    );
    assert!(matches!(
        state.commit(view, &input(Uuid::nil(), 1, frame)),
        Err(Refusal::GrantRequired)
    ));
    let grant = state.grant(view, fake.target).unwrap();
    state.close_view(view).await;
    let (view, _) = state.open_view(session, fake.target, fake.pane).unwrap();
    let frame = show(&state, view);
    assert!(matches!(
        state.commit(view, &input(grant, 1, frame)),
        Err(Refusal::GrantRequired)
    ));
    assert_eq!(fake.count.load(Ordering::SeqCst), 0);
}

// T-COMMIT mutation: return from revocation before the committed record resolves,
// or allow the old client spawn to start after the locked invalidation.
#[tokio::test]
async fn t_commit_record_precedes_spawn_and_revocation_waits() {
    for all in [false, true] {
        let (state, fake, _) = fixture();
        let (view, mut events, label) = view(&state, fake.pane, true);
        let frame = show(&state, view);
        let grant = state.grant(view, view.target_token).unwrap();
        let input = input(grant, 1, frame);
        let record = state.commit(view, &input).unwrap();
        let revoker = state.clone();
        let revoke = tokio::spawn(async move {
            revoker
                .revoke((!all).then_some(label.as_str()))
                .await
                .unwrap()
        });
        drop(events.invalidated.wait_for(Option::is_some).await.unwrap());
        assert!(!revoke.is_finished());
        assert!(matches!(state.commit(view, &input), Err(Refusal::Revoked)));
        state.deliver(view, record, input).await;
        let results = revoke.await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].connection_id, view.id);
        assert_eq!(results[0].delivery_id, 1);
        assert_eq!(results[0].outcome, Outcome::Refused(Refusal::Revoked));
        assert_eq!(fake.count.load(Ordering::SeqCst), 0);
    }
}

// T-COMMIT mutation: retry after a lost pipe, return acceptance on handoff alone,
// or acknowledge --all before the timeout has stopped its child.
#[tokio::test(start_paused = true)]
async fn t_commit_handed_then_lost_and_timeout_are_final_unknown() {
    let (state, fake, mut spawn) = fixture();
    let mut attempts = Vec::new();
    for pane in [fake.pane, pane()] {
        let (view, events, _) = view(&state, pane, true);
        let grant = state.grant(view, view.target_token);
        assert_eq!(grant, Err(Refusal::FrameStale));
        let frame = show(&state, view);
        let grant = state.grant(view, view.target_token).unwrap();
        let input = input(grant, 1, frame);
        let record = state.commit(view, &input).unwrap();
        let worker = state.clone();
        let pending = record.clone();
        tokio::spawn(async move { worker.deliver(view, pending, input).await });
        let sent = spawn.recv().await.unwrap();
        assert_eq!(sent.identity, pane.identity);
        attempts.push((view, record, sent, events, grant, frame));
    }
    let revoker = state.clone();
    let revoke = tokio::spawn(async move { revoker.revoke(None).await.unwrap() });
    for (_, _, _, events, _, _) in &mut attempts {
        drop(events.invalidated.wait_for(Option::is_some).await.unwrap());
    }
    let (_, _, lost, _, _, _) = attempts.swap_remove(0);
    drop(lost);
    assert!(!revoke.is_finished());
    time::advance(TMUX_COMMAND_TIMEOUT).await;
    let results = revoke.await.unwrap();
    assert_eq!(results.len(), 2);
    assert_ne!(results[0].connection_id, results[1].connection_id);
    assert!(
        results
            .iter()
            .all(|result| result.delivery_id == 1 && result.outcome == Outcome::Unknown)
    );
    let (view, record, _, _, grant, frame) = attempts.pop().unwrap();
    assert_eq!(record.result().await.outcome, Outcome::Unknown);
    assert!(matches!(
        state.commit(view, &input(grant, 2, frame)),
        Err(Refusal::Revoked)
    ));
    assert_eq!(fake.count.load(Ordering::SeqCst), 2);
    assert_eq!(fake.stops.load(Ordering::SeqCst), 1);
}

// T-COMMIT mutation: refresh an expired frame or let a non-increasing ID commit.
#[tokio::test(start_paused = true)]
async fn t_commit_freshness_busy_and_sequence() {
    let (state, fake, _) = fixture();
    let (view, _, _) = view(&state, fake.pane, true);
    let frame = show(&state, view);
    let grant = state.grant(view, view.target_token).unwrap();
    time::advance(COCKPIT_INPUT_FRAME_MAX_AGE).await;
    let record = state.commit(view, &input(grant, 4, frame)).unwrap();
    assert!(matches!(
        state.commit(view, &input(grant, 5, frame)),
        Err(Refusal::Busy)
    ));
    state.finish_delivery(&record, Outcome::AcceptedByTmux);
    assert!(matches!(
        state.commit(view, &input(grant, 4, frame)),
        Err(Refusal::Replayed)
    ));
    time::advance(std::time::Duration::from_millis(1)).await;
    assert!(matches!(
        state.commit(view, &input(grant, 5, frame)),
        Err(Refusal::FrameStale)
    ));
    time::advance(GRANT_IDLE / 2).await;
    assert_eq!(
        state.grant(view, TargetToken([0; 32])),
        Err(Refusal::TargetStale)
    );
    time::advance(GRANT_IDLE / 2).await;
    let frame = show(&state, view);
    assert!(matches!(
        state.commit(view, &input(grant, 5, frame)),
        Err(Refusal::GrantRequired)
    ));
}

// T-GRANT-RACE mutations: allow a regrant in flight, look up the record by
// delivery ID, or overwrite the first outcome on a duplicate callback.
#[tokio::test]
async fn t_grant_race_replacement_and_late_outcome_are_connection_scoped() {
    let (state, fake, mut spawned) = fixture();
    let (old, _, _) = view(&state, fake.pane, true);
    let a_frame = show(&state, old);
    let a = state.grant(old, old.target_token).unwrap();
    let first = state.commit(old, &input(a, 1, a_frame)).unwrap();
    assert_eq!(state.grant(old, old.target_token), Err(Refusal::Busy));
    state.finish_delivery(&first, Outcome::AcceptedByTmux);
    let replaced = state.grant(old, old.target_token).unwrap();
    assert!(matches!(
        state.commit(old, &input(a, 5, a_frame)),
        Err(Refusal::GrantRequired)
    ));
    state.finish_delivery(&first, Outcome::Unknown);
    let old_input = input(replaced, 5, a_frame);
    let old_record = state.commit(old, &old_input).unwrap();
    let worker = state.clone();
    let running = old_record.clone();
    let delivery = tokio::spawn(async move { worker.deliver(old, running, old_input).await });
    let old_child = spawned.recv().await.unwrap();
    let (other, _, _) = view(&state, pane(), true);
    let b_frame = show(&state, other);
    let b = state.grant(other, other.target_token).unwrap();
    let other_record = state.commit(other, &input(b, 5, b_frame)).unwrap();
    state.close_view(old).await;
    delivery.await.unwrap();
    assert_eq!(old_record.result().await.outcome, Outcome::Unknown);
    assert!(old_child.result.send(Outcome::AcceptedByTmux).is_err());
    state.finish_delivery(&old_record, Outcome::AcceptedByTmux);
    assert_eq!(state.grant(other, other.target_token), Err(Refusal::Busy));
    state.finish_delivery(&other_record, Outcome::AcceptedByTmux);
    assert_eq!(other_record.result().await.outcome, Outcome::AcceptedByTmux);
    assert!(state.commit(other, &input(b, 6, b_frame)).is_ok());
    let ring: Vec<Value> = serde_json::from_str(&state.ring_fixture()).unwrap();
    assert_eq!(ring.len(), 3);
}

// T-FRAME-REVOKE mutation: skip the mark, report completion while it is held,
// or write a slot after the view epoch is invalidated.
#[tokio::test]
async fn t_frame_revoke_aborts_the_marked_write_and_rejects_old_capture() {
    for reason in [Refusal::Revoked, Refusal::TargetStale] {
        let (state, fake, _) = fixture();
        let (view, mut events, label) = view(&state, fake.pane, true);
        let before = Instant::now();
        state.offer(view, capture(view.pane), before).unwrap();
        let (_, mark) = state.begin_frame(view).unwrap();
        state.offer(view, capture(view.pane), before).unwrap();
        if reason == Refusal::Revoked {
            let revoker = state.clone();
            tokio::spawn(async move { revoker.revoke(Some(&label)).await.unwrap() });
        } else {
            state.invalidate_view(view, reason).await;
        }
        let invalidation = events
            .invalidated
            .wait_for(Option::is_some)
            .await
            .unwrap()
            .clone()
            .unwrap();
        let completion = invalidation.complete();
        tokio::pin!(completion);
        assert!(futures_util::poll!(&mut completion).is_pending());
        assert_eq!(
            state.offer(view, capture(view.pane), before),
            Err(Refusal::Revoked)
        );
        assert!(state.begin_frame(view).is_none());
        drop(mark);
        assert!(completion.await.is_empty());
    }
}

// T-RETAIN mutation: store the delivered bytes or screen text in the ring or errors.
#[tokio::test]
async fn t_retain_ring_and_http_errors_do_not_carry_terminal_data_or_secrets() {
    let (state, fake, _) = fixture();
    let (view, _, _) = view(&state, fake.pane, true);
    let frame = show(&state, view);
    let grant = state.grant(view, view.target_token).unwrap();
    let record = state.commit(view, &input(grant, 1, frame)).unwrap();
    state.finish_delivery(&record, Outcome::Unknown);
    state.close_view(view).await;
    let code = state.issue(false).unwrap().code;
    let token = state.exchange(&code).unwrap().token;
    let ring = state.ring_fixture();
    for marker in [MARKER, &code, &token] {
        assert!(!ring.contains(marker));
    }
    let server = server(state);
    let errors = body(
        dispatch(
            &server,
            api("/api/session", json!({"code": code, "extra": MARKER})),
        )
        .await,
    )
    .await;
    let errors = std::str::from_utf8(&errors).unwrap();
    for marker in [MARKER, &code, &token] {
        assert!(!errors.contains(marker));
    }
}

// T-BIND-NET mutation: permit unspecified interfaces, IPv6 or another address in 127/8.
#[test]
fn t_bind_net_exact_loopback_address_and_rrxd_unix_endpoint() {
    for ip in ["0.0.0.0", "127.0.0.2", "::", "::1"] {
        assert!(loopback(SocketAddr::new(ip.parse().unwrap(), 0)).is_err());
    }
    assert!(loopback(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).is_ok());
    let rrxd_endpoint = include_str!("../../cli/endpoint.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    let rrxd_service = include_str!("../../cli/service.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    assert!(rrxd_endpoint.contains("UnixListener"));
    for source in [rrxd_endpoint, rrxd_service] {
        assert!(!source.contains("TcpListener") && !source.contains("AF_INET"));
    }
}

async fn yield_turns(turns: usize) {
    for _ in 0..turns {
        tokio::task::yield_now().await;
    }
}

// T-GRANT-RACE mutation: allow a send after the revocation boundary or lose
// one connection's outcome when two records have the same delivery ID.
#[tokio::test]
async fn t_grant_race_ten_thousand_interleavings() {
    let mut random = 0xa67e_9d1b_3c27_145fu64;
    let mut delay = || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random & 7) as usize
    };
    for _ in 0..10_000 {
        let (state, fake, mut spawned) = fixture();
        let (left, mut left_events, _) = view(&state, fake.pane, true);
        let (right, _, _) = view(&state, pane(), true);
        let left_frame = show(&state, left);
        let left_input = input(state.grant(left, left.target_token).unwrap(), 1, left_frame);
        let right_frame = show(&state, right);
        let right_input = input(
            state.grant(right, right.target_token).unwrap(),
            1,
            right_frame,
        );
        let left_delays = (delay(), delay());
        let right_delays = (delay(), delay());
        let revoke_delay = delay();
        let attempt = |view, input, (before_commit, before_start)| {
            let state = state.clone();
            async move {
                yield_turns(before_commit).await;
                let Ok(record) = state.commit(view, &input) else {
                    return None;
                };
                yield_turns(before_start).await;
                state.deliver(view, record.clone(), input).await;
                Some(record.result().await)
            }
        };
        let revoke = async {
            yield_turns(revoke_delay).await;
            state.revoke(None).await.unwrap()
        };
        let observe_boundary = async {
            drop(
                left_events
                    .invalidated
                    .wait_for(Option::is_some)
                    .await
                    .unwrap(),
            );
            while let Ok(child) = spawned.try_recv() {
                let outcome = if child.identity == left.pane.identity {
                    Outcome::AcceptedByTmux
                } else {
                    Outcome::Unknown
                };
                child.result.send(outcome).unwrap();
            }
        };
        let (left_result, right_result, completion, ()) = tokio::join!(
            attempt(left, left_input, left_delays),
            attempt(right, right_input, right_delays),
            revoke,
            observe_boundary,
        );
        let mut expected: Vec<_> = left_result.into_iter().chain(right_result).collect();
        expected.sort_unstable_by_key(|result| result.connection_id);
        assert_eq!(expected, completion);
        assert_eq!(
            fake.count.load(Ordering::SeqCst),
            completion
                .iter()
                .filter(|result| !matches!(result.outcome, Outcome::Refused(_)))
                .count()
        );
    }
}

type Client = WebSocketStream<TcpStream>;

struct LiveServer {
    address: SocketAddr,
    host: String,
    origin: String,
    task: JoinHandle<io::Result<()>>,
}

impl LiveServer {
    async fn start(state: Arc<State>) -> Self {
        let listener = Listener::bind(0).await.unwrap();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, listener.port().unwrap()));
        let (overview, _) = OverviewClient::channel();
        let task = tokio::spawn(listener.run(state, overview));
        Self {
            address,
            host: address.to_string(),
            origin: format!("http://{address}"),
            task,
        }
    }

    async fn raw(&self, request: String) -> Vec<u8> {
        let mut client = TcpStream::connect(self.address).await.unwrap();
        client.write_all(request.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        let _ = time::timeout(COCKPIT_HEADER_TIMEOUT * 2, client.read_to_end(&mut bytes))
            .await
            .unwrap();
        bytes
    }

    async fn websocket(
        &self,
        query: &str,
        origin: &str,
        protocol: &str,
    ) -> Result<Client, tokio_tungstenite::tungstenite::Error> {
        let mut request = format!("ws://{}/ws/pane{query}", self.host)
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert(header::ORIGIN, origin.parse().unwrap());
        request
            .headers_mut()
            .insert("sec-websocket-protocol", protocol.parse().unwrap());
        client_async(request, TcpStream::connect(self.address).await.unwrap())
            .await
            .map(|(client, _)| client)
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// T-HOST/T-ORIGIN/T-BIND-NET mutations: accept an alias or an incorrect
// WebSocket Origin after starting the production listener.
#[tokio::test]
async fn t_host_origin_and_bind_net_over_tcp() {
    assert!(
        Listener::bind_at("0.0.0.0:0".parse().unwrap())
            .await
            .is_err()
    );
    assert!(Listener::bind_at("[::1]:0".parse().unwrap()).await.is_err());
    let live = LiveServer::start(State::disabled()).await;
    for header in [
        String::new(),
        format!("Host: localhost:{}\r\n", live.address.port()),
    ] {
        let response = live
            .raw(format!(
                "GET / HTTP/1.1\r\n{header}Connection: close\r\n\r\n"
            ))
            .await;
        assert!(response.starts_with(b"HTTP/1.1 421"));
        assert!(response.ends_with(HOST_REFUSED));
    }
    let request = format!(
        "POST /api/session HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nOrigin: null\r\nContent-Type: application/json\r\nX-Rrx-Build: {BUILD_ID}\r\nContent-Length: 2\r\n\r\n{{}}",
        live.host,
    );
    assert!(live.raw(request).await.starts_with(b"HTTP/1.1 403"));
    let error = live
        .websocket("", "http://localhost:1", &ws::subprotocol())
        .await
        .unwrap_err();
    assert!(
        matches!(error, tokio_tungstenite::tungstenite::Error::Http(reply) if reply.status() == 403)
    );
    let error = live
        .websocket("", &live.origin, "rrx-cockpit.old")
        .await
        .unwrap_err();
    assert!(
        matches!(error, tokio_tungstenite::tungstenite::Error::Http(reply) if reply.status() == 409)
    );
}

async fn next_ws<S: AsyncRead + AsyncWrite + Unpin>(socket: &mut WebSocketStream<S>) -> Message {
    time::timeout(COCKPIT_HEADER_TIMEOUT, socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

fn assert_close(message: Message, expected: CloseCode) {
    assert!(matches!(message, Message::Close(Some(frame)) if frame.code == expected));
}

// T-AUTH mutation: authenticate a token in the URL instead of the first message.
#[tokio::test]
async fn t_auth_query_ignored_over_tcp() {
    let (state, fake, _) = fixture();
    let token = new_token(&state, true);
    let live = LiveServer::start(state).await;
    let query = format!("?target_token={}&token={token}", fake.target);
    let mut client = live
        .websocket(&query, &live.origin, &ws::subprotocol())
        .await
        .unwrap();
    client
        .send(Message::Text(r#"{"type":"revoke"}"#.into()))
        .await
        .unwrap();
    assert_close(next_ws(&mut client).await, CloseCode::Policy);
}

// T-AUTH mutation: remove the timeout and hold an unauthenticated upgraded connection.
#[tokio::test(start_paused = true)]
async fn t_auth_websocket_first_message_deadline() {
    let state = State::disabled();
    let permit = budget();
    let (client, server) = tokio::io::duplex(COCKPIT_WS_MESSAGE_BYTES);
    let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    let server = WebSocketStream::from_raw_socket(server, Role::Server, Some(ws::config())).await;
    let start = Instant::now();
    let (_, response) = tokio::join!(ws::run(server, &state, &permit, None), client.next());
    assert_close(response.unwrap().unwrap(), CloseCode::Policy);
    let elapsed = Instant::now() - start;
    assert!(
        elapsed >= WS_AUTH_TIMEOUT
            && elapsed <= WS_AUTH_TIMEOUT + std::time::Duration::from_millis(1)
    );
}

// T-LIMITS mutation: remove the preauth permit, header limits or assembled-message limit.
#[tokio::test]
async fn t_limits_tcp_preauth_headers_body_and_fragmented_websocket() {
    let (state, fake, _) = fixture();
    let token = new_token(&state, false);
    let live = LiveServer::start(state).await;
    let mut active = live
        .websocket(
            &format!("?target_token={}", fake.target),
            &live.origin,
            &ws::subprotocol(),
        )
        .await
        .unwrap();
    active
        .send(Message::Text(
            json!({ "type": "auth", "token": token }).to_string().into(),
        ))
        .await
        .unwrap();
    assert!(
        next_ws(&mut active)
            .await
            .into_text()
            .unwrap()
            .contains(r#""type":"ready""#)
    );
    let request = format!(
        "POST /api/ghostty/discover HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nContent-Type: application/json\r\nX-Rrx-Build: {BUILD_ID}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}",
        live.host, live.origin,
    );
    let mut authenticated_http = BufReader::new(TcpStream::connect(live.address).await.unwrap());
    assert_terminal_disabled(&mut authenticated_http, &request).await;
    let mut unauthenticated = Vec::new();
    for _ in 0..COCKPIT_PREAUTH_CONNECTIONS {
        unauthenticated.push(
            live.websocket("", &live.origin, &ws::subprotocol())
                .await
                .unwrap(),
        );
    }
    assert!(
        live.websocket("", &live.origin, &ws::subprotocol())
            .await
            .is_err()
    );
    let chunked_request = request.replace(
        "Content-Length: 2\r\n\r\n{}",
        "Transfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
    );
    assert_terminal_disabled(&mut authenticated_http, &chunked_request).await;
    assert_terminal_disabled(&mut authenticated_http, &request).await;
    assert!(
        next_ws(&mut active)
            .await
            .into_text()
            .unwrap()
            .contains(MARKER)
    );
    drop(unauthenticated);
    // Split text across two legal frames whose sum is one byte too large.
    active
        .send(Message::Frame(WireFrame::message(
            vec![b' '; COCKPIT_WS_MESSAGE_BYTES],
            OpCode::Data(Data::Text),
            false,
        )))
        .await
        .unwrap();
    active
        .send(Message::Frame(WireFrame::message(
            vec![b' '],
            OpCode::Data(Data::Continue),
            true,
        )))
        .await
        .unwrap();
    loop {
        match next_ws(&mut active).await {
            Message::Close(frame) => {
                assert_close(Message::Close(frame), CloseCode::Size);
                break;
            }
            Message::Text(frame) => assert!(frame.contains(MARKER)),
            other => panic!("unexpected message: {other:?}"),
        }
    }
    drop(active);
    let prefix = format!(
        "GET / HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nX-Large: ",
        live.host
    );
    let suffix = "\r\n\r\n";
    let padding = COCKPIT_HEADER_BYTES - prefix.len() - suffix.len();
    let head = |padding| format!("{prefix}{}{suffix}", "x".repeat(padding));
    let bytes = live.raw(head(padding)).await;
    assert!(bytes.starts_with(b"HTTP/1.1 200"));
    let bytes = live.raw(head(padding + 1)).await;
    assert!(!bytes.starts_with(b"HTTP/1.1 200"));
    if !bytes.is_empty() {
        assert!(bytes.ends_with(b"\r\n\r\n"));
    }
    let bytes = live.raw(format!(
        "POST /api/session HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nContent-Type: application/json\r\nX-Rrx-Build: {BUILD_ID}\r\nContent-Length: {}\r\n\r\n",
        live.host, live.origin, COCKPIT_API_BODY_BYTES + 1,
    )).await;
    assert!(bytes.starts_with(b"HTTP/1.1 413"));
    let mut slow = TcpStream::connect(live.address).await.unwrap();
    slow.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
    let mut bytes = Vec::new();
    time::timeout(COCKPIT_HEADER_TIMEOUT * 2, slow.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    assert!(bytes.is_empty() || bytes.ends_with(b"\r\n\r\n"));
}

async fn assert_terminal_disabled(client: &mut BufReader<TcpStream>, request: &str) {
    time::timeout(COCKPIT_HEADER_TIMEOUT, async {
        client.write_all(request.as_bytes()).await.unwrap();
        let mut line = String::new();
        client.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("HTTP/1.1 503"));
        let mut length = None;
        loop {
            line.clear();
            assert_ne!(client.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.strip_prefix("content-length: ") {
                length = Some(value.trim_end().parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; length.unwrap()];
        client.read_exact(&mut body).await.unwrap();
        assert_eq!(body.as_slice(), br#"{"error":"terminal_disabled"}"#);
    })
    .await
    .unwrap();
}

struct HeldWrite {
    socket: TcpStream,
    reached: Option<oneshot::Sender<()>>,
    partial: bool,
}

impl AsyncRead for HeldWrite {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(cx, buf)
    }
}

impl AsyncWrite for HeldWrite {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.reached.is_none() {
            return Poll::Pending;
        }
        if !buf
            .windows(MARKER.len())
            .any(|window| window == MARKER.as_bytes())
        {
            return Pin::new(&mut self.socket).poll_write(cx, buf);
        }
        if self.partial {
            let result =
                std::task::ready!(Pin::new(&mut self.socket).poll_write(cx, &buf[..buf.len() / 2]));
            self.reached.take().unwrap().send(()).unwrap();
            Poll::Ready(result)
        } else {
            self.reached.take().unwrap().send(()).unwrap();
            Poll::Pending
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

// T-FRAME-REVOKE mutation: permit a marked but unstarted or partial write
// to finish after session revocation or a change of pane identity.
#[tokio::test]
async fn t_frame_revoke_tcp_discards_the_incomplete_websocket_message() {
    for partial in [false, true] {
        for reason in [Refusal::Revoked, Refusal::TargetStale] {
            let (state, fake, _) = fixture();
            let token = new_token(&state, true);
            let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
                .await
                .unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (socket, _) = listener.accept().await.unwrap();
            let (reached, paused) = oneshot::channel();
            let transport = HeldWrite {
                socket,
                reached: Some(reached),
                partial,
            };
            let state_for_server = state.clone();
            let target = fake.target;
            let worker = tokio::spawn(async move {
                let server =
                    WebSocketStream::from_raw_socket(transport, Role::Server, Some(ws::config()))
                        .await;
                ws::run(server, &state_for_server, &budget(), Some(target)).await;
            });
            let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
            client
                .send(Message::Text(
                    json!({ "type": "auth", "token": token }).to_string().into(),
                ))
                .await
                .unwrap();
            let ready: Value =
                serde_json::from_str(next_ws(&mut client).await.into_text().unwrap().as_str())
                    .unwrap();
            assert_eq!(ready["type"], "ready");
            let id = serde_json::from_value(ready["connection_id"].clone()).unwrap();
            let view = state.live_fixture_view(id);
            time::timeout(COCKPIT_HEADER_TIMEOUT, paused)
                .await
                .unwrap()
                .unwrap();
            if reason == Refusal::Revoked {
                assert!(state.revoke(None).await.unwrap().is_empty());
            } else {
                state.invalidate_view(view, reason).await;
            }
            worker.await.unwrap();
            let received = time::timeout(COCKPIT_HEADER_TIMEOUT, client.next())
                .await
                .unwrap();
            assert!(!matches!(received, Some(Ok(_))));
        }
    }
}

// T-RETAIN mutation: persist the temporary launch, session or screen data in
// the cockpit state directory, or leave a socket serving after shutdown.
#[tokio::test]
async fn t_retain_local_socket_round_trip_leaves_no_session_data_on_disk() {
    use crate::cockpit::local_socket::{self, LocalSocket, Reply, Request};

    let root = tempfile::Builder::new()
        .prefix("c")
        .rand_bytes(3)
        .tempdir()
        .unwrap();
    let store = root.path().join("r");
    let (state, fake, mut spawn) = fixture();
    let live = LiveServer::start(state.clone()).await;
    let port = live.address.port();
    let socket = LocalSocket::bind(&store).await.unwrap();
    assert!(LocalSocket::bind(&store).await.is_err());
    let serve = tokio::spawn({
        let state = state.clone();
        async move { socket.run(port, &state).await }
    });
    let mut peer = local_socket::connect(&store, &Request::Open { allow_input: true })
        .await
        .unwrap();
    let Reply::Launch {
        port: announced,
        code,
    } = local_socket::receive(&mut peer).await.unwrap()
    else {
        panic!("launch response expected")
    };
    assert_eq!(port, announced);
    let exchange = state.exchange(&code).unwrap();
    let state_id = state.authenticate(&exchange.token).unwrap();
    let Reply::Exchanged { label } = local_socket::receive(&mut peer).await.unwrap() else {
        panic!("exchange result expected")
    };
    assert_eq!(label, exchange.label);
    let mut ws = live
        .websocket(
            &format!("?target_token={}", fake.target),
            &live.origin,
            &ws::subprotocol(),
        )
        .await
        .unwrap();
    ws.send(Message::Text(
        json!({ "type": "auth", "token": exchange.token })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ready = ws_json(&mut ws).await;
    assert_eq!(ready["type"], "ready");
    let frame = ws_json(&mut ws).await;
    assert_eq!(frame["type"], "frame");
    assert!(frame["cells"].as_str().unwrap().contains(MARKER));
    let public_frame = frame.to_string();
    for private in [
        exchange.token.as_str(),
        code.as_str(),
        fake.pane.identity.to_string().as_str(),
        fake.pane.admission.to_string().as_str(),
    ] {
        assert!(!public_frame.contains(private));
    }
    let mut peer = local_socket::connect(&store, &Request::Sessions)
        .await
        .unwrap();
    let Reply::Sessions { sessions } = local_socket::receive(&mut peer).await.unwrap() else {
        panic!("sessions expected")
    };
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].input_eligible);
    send_ws_json(
        &mut ws,
        json!({ "type": "grant_request", "target_token": fake.target }),
    )
    .await;
    let grant = loop {
        let event = ws_json(&mut ws).await;
        match event["type"].as_str() {
            Some("grant") => break event,
            Some("frame") => {}
            _ => panic!("unexpected reply type"),
        }
    };
    send_ws_json(
        &mut ws,
        json!({
            "type": "input", "grant_id": grant["grant_id"], "delivery_id": 1,
            "seen_frame_id": frame["frame_id"], "bytes": MARKER.as_bytes(),
        }),
    )
    .await;
    let child = time::timeout(COCKPIT_HEADER_TIMEOUT, spawn.recv())
        .await
        .unwrap()
        .unwrap();
    // The CLI completion must include the outstanding delivery. Wait for
    // its locked step before losing the already handed-off command's pipe.
    let mut peer = local_socket::connect(
        &store,
        &Request::Revoke {
            session: Some(label),
        },
    )
    .await
    .unwrap();
    time::timeout(COCKPIT_HEADER_TIMEOUT, async {
        while state.session_live(state_id) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    drop(child);
    let Reply::Revoked { deliveries } = local_socket::receive(&mut peer).await.unwrap() else {
        panic!("revocation expected")
    };
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].outcome, Outcome::Unknown);
    assert_eq!(
        deliveries[0].connection_id,
        serde_json::from_value::<Uuid>(ready["connection_id"].clone()).unwrap()
    );
    loop {
        let message = ws_json(&mut ws).await;
        match message["type"].as_str() {
            Some("revoked") => {
                assert_eq!(message["deliveries"][0]["outcome"], "unknown");
                break;
            }
            Some("delivery") => assert_eq!(message["outcome"], "unknown"),
            Some("frame") => {}
            _ => panic!("unexpected reply type"),
        }
    }
    assert_close(next_ws(&mut ws).await, CloseCode::Normal);
    assert_eq!(fake.count.load(Ordering::SeqCst), 1);
    serve.abort();
    assert!(serve.await.unwrap_err().is_cancelled());
    assert!(!store.exists());
    for entry in root.path().join("r.cockpit").read_dir().unwrap() {
        let entry = entry.unwrap();
        assert!(entry.file_type().unwrap().is_file());
        let contents = std::fs::read_to_string(entry.path()).unwrap();
        for marker in [MARKER, &code, &exchange.token, &exchange.label] {
            assert!(!contents.contains(marker));
        }
    }
}

async fn ws_json(ws: &mut Client) -> Value {
    let text = next_ws(ws).await.into_text().unwrap();
    serde_json::from_str(text.as_str()).unwrap()
}

async fn send_ws_json(ws: &mut Client, value: Value) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}
