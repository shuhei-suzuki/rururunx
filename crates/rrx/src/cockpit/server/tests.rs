use super::{
    authority::{ConnectionEvents, FrameHook, Input, View},
    http::{self, HOST_REFUSED, Reply},
    limits::*,
    listener::{ConnectionBudget, PreauthPool, loopback},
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
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{
        AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
        DuplexStream, ReadBuf,
    },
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

mod browser;

const HOST: &str = "127.0.0.1:34567";
const ORIGIN: &str = "http://127.0.0.1:34567";
const MARKER: &str = "synthetic terminal output 659649";

/// The response policy of §9.1, written independently of the implementation.
const POLICY: [(&str, &str); 6] = [
    ("cache-control", "no-store"),
    (
        "content-security-policy",
        "default-src 'self'; connect-src 'self'; script-src 'self'; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
    ),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
];

/// Every policy header appears in the head of a response read from the wire.
fn assert_policy_on_wire(response: &[u8]) {
    let response = std::str::from_utf8(response).unwrap();
    let head = response.split("\r\n\r\n").next().unwrap();
    for (name, value) in POLICY {
        let line = format!("{name}: {value}");
        assert!(head.split("\r\n").any(|header| header == line), "{name}");
    }
}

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
        &Arc::new(PreauthPool::default()),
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
    http::handle(server, request, &budget()).await
}

async fn body(reply: Reply) -> Bytes {
    reply.into_body().collect().await.unwrap().to_bytes()
}

// T-HOST mutations: accept an alias or wrong port, or add X-Rrx-Build to a 421.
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
        assert!(!reply.headers().contains_key("x-rrx-build"));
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
    let reply = dispatch(&server, request).await;
    assert_eq!(reply.status(), StatusCode::MISDIRECTED_REQUEST);
    assert!(!reply.headers().contains_key("x-rrx-build"));
    let request = Request::builder()
        .uri("/")
        .header(header::HOST, HOST)
        .body(Full::<Bytes>::default())
        .unwrap();
    let reply = dispatch(&server, request).await;
    assert_eq!(reply.status(), StatusCode::OK);
    assert_eq!(reply.headers()["x-rrx-build"], BUILD_ID);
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

// T-NOCRED mutation: add a Set-Cookie or any Access-Control header, or relax
// a policy header (the expected values are independent of the implementation).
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
        for (name, value) in POLICY {
            assert_eq!(headers[name], value);
        }
    }
}

// T-AUTH mutation: decode the session body from an array, or ignore an
// unknown field, so a refused body could consume the launch code.
#[tokio::test]
async fn t_auth_session_body_is_an_exact_json_object() {
    let server = server(State::disabled());
    let issued = server.state.issue(false).unwrap();
    for body in [
        json!([issued.code]),
        json!([{ "code": issued.code }]),
        json!({ "code": issued.code, "extra": true }),
    ] {
        let reply = dispatch(&server, api("/api/session", body)).await;
        assert_eq!(reply.status(), StatusCode::BAD_REQUEST);
    }
    // The refused bodies left the code unused.
    let body = json!({ "code": issued.code });
    let reply = dispatch(&server, api("/api/session", body)).await;
    assert_eq!(reply.status(), StatusCode::OK);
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

// Mutations: move the idle clock before the admission (authenticate, then
// check the pre-authentication slot), or ignore the admission result.
#[tokio::test(start_paused = true)]
async fn t_auth_refused_admission_does_not_extend_the_session() {
    let state = State::disabled();
    let token = new_token(&state, false);
    time::advance(SESSION_IDLE - Duration::from_secs(1)).await;
    // A request refused by its connection's deadline or eviction.
    assert_eq!(
        state.authenticate_admitted(&token, || false),
        Err(Refusal::Unauthorized)
    );
    time::advance(Duration::from_secs(1)).await;
    // The refused request did not move the idle clock: the session expired.
    assert_eq!(
        state.authenticate_admitted(&token, || true),
        Err(Refusal::Unauthorized)
    );
    // Positive control: an admitted request does move it.
    let token = new_token(&state, false);
    time::advance(SESSION_IDLE - Duration::from_secs(1)).await;
    assert!(state.authenticate_admitted(&token, || true).is_ok());
    time::advance(Duration::from_secs(1)).await;
    assert!(state.authenticate(&token).is_ok());
}

fn new_token(state: &State, eligible: bool) -> String {
    state
        .exchange(&state.issue(eligible).unwrap().code)
        .unwrap()
        .token
}

/// A started client. The test decides separately when it hands its bytes to
/// the terminal (`submit`) and which outcome it then observes (`result`).
struct Spawned {
    identity: TargetToken,
    submit: oneshot::Sender<()>,
    result: oneshot::Sender<Outcome>,
}

impl Spawned {
    fn finish(self, outcome: Outcome) {
        let _ = self.submit.send(());
        let _ = self.result.send(outcome);
    }
}

type SpawnHook = Box<dyn FnOnce() + Send>;

struct Fake {
    target: TargetToken,
    pane: Pane,
    spawned: mpsc::UnboundedSender<Spawned>,
    /// Started clients and the exact bytes each start received.
    count: AtomicUsize,
    received: Mutex<Vec<Vec<u8>>>,
    ghostty_calls: AtomicUsize,
    /// Clients that handed their bytes to the terminal.
    submitted: Arc<AtomicUsize>,
    stops: Arc<AtomicUsize>,
    /// Runs inside the synchronous start, after the final check.
    before_spawn: Mutex<Option<SpawnHook>>,
    /// Captures report another pane identity, as after the pane was replaced.
    replaced: AtomicBool,
    /// Calls of `resolve_pane`, whatever their result.
    resolves: AtomicUsize,
    /// Another target that also resolves to the pane.
    also: Option<TargetToken>,
}

impl Fake {
    fn received(&self) -> Vec<Vec<u8>> {
        self.received.lock().unwrap().clone()
    }
}

fn fake_identity() -> TargetToken {
    let mut token = [0; 32];
    getrandom::fill(&mut token).unwrap();
    TargetToken(token)
}

impl Fake {
    fn spawn_delivery(&self, pane: Pane, bytes: &[u8]) -> Result<Box<dyn DeliveryClient>, Refusal> {
        let hook = self.before_spawn.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        self.count.fetch_add(1, Ordering::SeqCst);
        self.received.lock().unwrap().push(bytes.to_vec());
        let (submit, submitted) = oneshot::channel();
        let (result, receiver) = oneshot::channel();
        let _ = self.spawned.send(Spawned {
            identity: pane.identity,
            submit,
            result,
        });
        Ok(Box::new(FakeClient {
            submit: Some(submitted),
            receiver,
            submitted: self.submitted.clone(),
            stops: self.stops.clone(),
        }))
    }
}

impl TerminalBackend for Fake {
    fn resolve_pane(&self, token: TargetToken) -> Result<Pane, Refusal> {
        self.resolves.fetch_add(1, Ordering::SeqCst);
        (token == self.target || Some(token) == self.also)
            .then_some(self.pane)
            .ok_or(Refusal::TargetStale)
    }

    fn capture(&self, mut pane: Pane) -> BackendFuture<'_, Result<Capture, Refusal>> {
        if self.replaced.load(Ordering::SeqCst) {
            pane.identity = fake_identity();
        }
        Box::pin(async move { Ok(capture(pane)) })
    }

    fn prepare_delivery<'a>(
        &'a self,
        pane: Pane,
        bytes: &'a [u8],
    ) -> Result<StartDelivery<'a>, Refusal> {
        Ok(Box::new(move || self.spawn_delivery(pane, bytes)))
    }

    fn ghostty_discover(&self, _: Uuid) -> Result<Discovery, DiscoverRefusal> {
        self.ghostty_calls.fetch_add(1, Ordering::SeqCst);
        Err(Refusal::TerminalDisabled.into())
    }
    fn ghostty_focus(&self, _: Uuid, _: TargetToken, _: &dyn Fn() -> bool) -> Result<(), Refusal> {
        self.ghostty_calls.fetch_add(1, Ordering::SeqCst);
        Err(Refusal::TerminalDisabled)
    }
}

struct FakeClient {
    submit: Option<oneshot::Receiver<()>>,
    receiver: oneshot::Receiver<Outcome>,
    submitted: Arc<AtomicUsize>,
    stops: Arc<AtomicUsize>,
}

impl DeliveryClient for FakeClient {
    fn wait(&mut self) -> BackendFuture<'_, Outcome> {
        Box::pin(async {
            if let Some(submit) = self.submit.take() {
                // A client that never handed over its bytes has no outcome.
                if submit.await.is_err() {
                    return Outcome::Unknown;
                }
                self.submitted.fetch_add(1, Ordering::SeqCst);
            }
            (&mut self.receiver).await.unwrap_or(Outcome::Unknown)
        })
    }

    fn stop(self: Box<Self>) -> BackendFuture<'static, ()> {
        Box::pin(async move {
            self.stops.fetch_add(1, Ordering::SeqCst);
        })
    }
}

fn pane() -> Pane {
    Pane {
        identity: fake_identity(),
        admission: Uuid::new_v4(),
        restricted_input: false,
    }
}

fn fixture() -> (Arc<State>, Arc<Fake>, mpsc::UnboundedReceiver<Spawned>) {
    fixture_with_target(TargetToken([1; 32]), None)
}

fn fixture_with_target(
    target: TargetToken,
    also: Option<TargetToken>,
) -> (Arc<State>, Arc<Fake>, mpsc::UnboundedReceiver<Spawned>) {
    let (spawned, events) = mpsc::unbounded_channel();
    let fake = Arc::new(Fake {
        target,
        pane: pane(),
        spawned,
        count: AtomicUsize::new(0),
        received: Mutex::default(),
        ghostty_calls: AtomicUsize::new(0),
        submitted: Arc::default(),
        stops: Arc::new(AtomicUsize::new(0)),
        before_spawn: Mutex::default(),
        replaced: AtomicBool::new(false),
        resolves: AtomicUsize::new(0),
        also,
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

// L4 mutations: bypass the gate in either route, call the backend before the
// gate, track the interval globally or per route, or restart it on refusal.
#[tokio::test(start_paused = true)]
async fn t_ghostty_discover_and_focus_share_a_per_session_interval() {
    let (state, fake, _) = fixture();
    let first = new_token(&state, false);
    let second = new_token(&state, false);
    let server = server(state);
    let authenticated = |path, params, token: &str| {
        let mut request = api(path, params);
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        request
    };
    let discover = |token: &str| authenticated("/api/ghostty/discover", json!({}), token);
    let focus = |token: &str| {
        authenticated(
            "/api/ghostty/focus",
            json!({ "target_token": fake.target }),
            token,
        )
    };

    for request in [discover(&first), focus(&second)] {
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            body(reply).await.as_ref(),
            br#"{"error":"terminal_disabled"}"#
        );
    }
    let half_interval = GHOSTTY_FOCUS_MIN_INTERVAL / 2;
    time::advance(half_interval).await;
    for request in [focus(&first), discover(&second)] {
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(body(reply).await.as_ref(), br#"{"error":"rate_limited"}"#);
    }
    assert_eq!(fake.ghostty_calls.load(Ordering::SeqCst), 2);

    time::advance(GHOSTTY_FOCUS_MIN_INTERVAL - half_interval).await;
    let reply = dispatch(&server, focus(&first)).await;
    assert_eq!(reply.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(fake.ghostty_calls.load(Ordering::SeqCst), 3);
}

/// The state `serve` builds, over a Ghostty adapter with fake processes and
/// scripts. The tmux adapter is the product one with the shipped pins; these
/// tests start no observation loop, so it contacts no tmux server.
fn ghostty_state(ghostty: &crate::cockpit::ghostty::Fixture) -> Arc<State> {
    let tmux = crate::cockpit::tmux::Adapter::product().unwrap();
    State::with_terminals(tmux, ghostty.adapter())
}

fn bearer(path: &str, params: Value, token: &str) -> Request<Full<Bytes>> {
    let mut request = api(path, params);
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    request
}

// Wiring mutations: `with_terminals` drops the Ghostty adapter, the HTTP
// route answers a successful Discover with no terminals or without
// `skipped`, or Focus reaches another terminal than the listed one.
#[tokio::test(start_paused = true)]
async fn t_ghostty_http_discover_lists_and_focus_reaches_the_listed_terminal() {
    use crate::cockpit::ghostty::{FOCUSED, Fixture, LISTED};
    let ghostty = Fixture::proven(&[LISTED, LISTED, FOCUSED]);
    ghostty.unreadable(1);
    let state = ghostty_state(&ghostty);
    let token = new_token(&state, false);
    let server = server(state);

    let reply = dispatch(&server, bearer("/api/ghostty/discover", json!({}), &token)).await;
    assert_eq!(reply.status(), StatusCode::OK);
    let listed: Value = serde_json::from_slice(&body(reply).await).unwrap();
    let target = listed["terminals"][0]["target_token"].clone();
    assert_eq!(target.as_str().map(str::len), Some(64));
    assert_eq!(
        listed,
        json!({
            "terminals": [{
                "target_token": target, "title": "Fixture",
                "working_directory": "/fixture/first",
            }],
            "skipped": {"reason": "unreadable_candidate", "count": 1},
        })
    );

    time::advance(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    let focus = json!({ "target_token": target });
    let reply = dispatch(&server, bearer("/api/ghostty/focus", focus.clone(), &token)).await;
    assert_eq!(reply.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body(reply).await.as_ref(),
        br#"{"error":"unreadable_candidate"}"#
    );

    ghostty.unreadable(0);
    time::advance(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    let reply = dispatch(&server, bearer("/api/ghostty/discover", json!({}), &token)).await;
    assert_eq!(reply.status(), StatusCode::OK);
    time::advance(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    let reply = dispatch(&server, bearer("/api/ghostty/focus", focus, &token)).await;
    assert_eq!(reply.status(), StatusCode::OK);
    assert_eq!(body(reply).await.as_ref(), br#"{"state":"focused"}"#);
    let args: Vec<Vec<std::ffi::OsString>> = vec![
        vec!["42".into()],
        vec!["42".into()],
        vec!["42".into(), "fixture-terminal".into()],
    ];
    assert_eq!(ghostty.script_args(), args);
}

// Opus L6 mutation: omit the session from the target-token derivation or
// pass a shared session ID through the routes.
#[tokio::test(start_paused = true)]
async fn t_ghostty_http_target_token_belongs_to_the_issuing_session() {
    use crate::cockpit::ghostty::{FOCUSED, Fixture, LISTED};
    let ghostty = Fixture::proven(&[LISTED, FOCUSED]);
    let state = ghostty_state(&ghostty);
    let issuer = new_token(&state, false);
    let other = new_token(&state, false);
    let server = server(state.clone());

    let reply = dispatch(&server, bearer("/api/ghostty/discover", json!({}), &issuer)).await;
    assert_eq!(reply.status(), StatusCode::OK);
    let listed: Value = serde_json::from_slice(&body(reply).await).unwrap();
    let focus = |session: &str| {
        bearer(
            "/api/ghostty/focus",
            json!({ "target_token": listed["terminals"][0]["target_token"] }),
            session,
        )
    };

    let reply = dispatch(&server, focus(&other)).await;
    assert_eq!(reply.status(), StatusCode::CONFLICT);
    assert_eq!(body(reply).await.as_ref(), br#"{"error":"target_stale"}"#);

    time::advance(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    let reply = dispatch(&server, focus(&issuer)).await;
    assert_eq!(reply.status(), StatusCode::OK);

    state.revoke(None).await.unwrap();
    let reply = dispatch(&server, focus(&issuer)).await;
    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
    let replacement = new_token(&state, false);
    let reply = dispatch(&server, focus(&replacement)).await;
    assert_eq!(reply.status(), StatusCode::CONFLICT);
    assert_eq!(body(reply).await.as_ref(), br#"{"error":"target_stale"}"#);
    assert_eq!(ghostty.calls(), 2);
}

// Session mutations: drop the session recheck after the blocking Discover
// or Focus returns, or the check just before the Focus child starts.
#[tokio::test(start_paused = true)]
async fn t_ghostty_http_revoked_session_gets_no_terminal_data() {
    use crate::cockpit::ghostty::{FOCUSED, Fixture, LISTED, Pause};
    let ghostty = Fixture::proven(&[LISTED, LISTED, FOCUSED, LISTED, FOCUSED]);
    let state = ghostty_state(&ghostty);
    let server = server(state.clone());
    let unauthorized: &[u8] = br#"{"error":"unauthorized"}"#;

    // Each case revokes while the blocking call is stopped inside the fake.
    let revoke_during = |request: Request<Full<Bytes>>, pause: Pause| {
        let server = server.clone();
        let state = state.clone();
        async move {
            let pending = tokio::spawn(async move { dispatch(&server, request).await });
            pause.reached.await.unwrap();
            state.revoke(None).await.unwrap();
            pause.resume.send(()).unwrap();
            pending.await.unwrap()
        }
    };

    // Revoked while the List script runs: no titles, directories or tokens.
    let token = new_token(&state, false);
    let request = bearer("/api/ghostty/discover", json!({}), &token);
    let reply = revoke_during(request, ghostty.pause_script()).await;
    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body(reply).await.as_ref(), unauthorized);
    assert_eq!(ghostty.calls(), 1);

    // Revoked while the Focus script runs.
    let token = new_token(&state, false);
    let reply = dispatch(&server, bearer("/api/ghostty/discover", json!({}), &token)).await;
    let listed: Value = serde_json::from_slice(&body(reply).await).unwrap();
    let focus = json!({ "target_token": listed["terminals"][0]["target_token"] });
    time::advance(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    let request = bearer("/api/ghostty/focus", focus, &token);
    let reply = revoke_during(request, ghostty.pause_script()).await;
    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body(reply).await.as_ref(), unauthorized);
    assert_eq!(ghostty.calls(), 3);

    // Revoked after the route's first check, before the Focus child: no
    // child starts.
    let token = new_token(&state, false);
    let reply = dispatch(&server, bearer("/api/ghostty/discover", json!({}), &token)).await;
    let listed: Value = serde_json::from_slice(&body(reply).await).unwrap();
    let focus = json!({ "target_token": listed["terminals"][0]["target_token"] });
    time::advance(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    let request = bearer("/api/ghostty/focus", focus, &token);
    let reply = revoke_during(request, ghostty.pause_consent()).await;
    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body(reply).await.as_ref(), unauthorized);
    assert_eq!(ghostty.calls(), 4);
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
    // The first client hands its bytes to the terminal; then its pipe is lost.
    let (_, _, lost, _, _, _) = attempts.swap_remove(0);
    let Spawned { submit, result, .. } = lost;
    submit.send(()).unwrap();
    while fake.submitted.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    drop(result);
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
    assert_eq!(fake.received(), vec![MARKER.as_bytes().to_vec(); 2]);
    // The timed-out client never handed over its bytes and was stopped.
    assert_eq!(fake.submitted.load(Ordering::SeqCst), 1);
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

// T-RETAIN mutation: store the delivered bytes (in any encoding), screen text
// or a credential in the ring or errors.
#[tokio::test]
async fn t_retain_ring_and_http_errors_do_not_carry_terminal_data_or_secrets() {
    let (state, fake, mut spawned) = fixture();
    let (view, _, label) = view(&state, fake.pane, true);
    let frame = show(&state, view);
    let grant = state.grant(view, view.target_token).unwrap();
    let given = input(grant, 1, frame);
    let bytes = given.bytes.clone();
    let record = state.commit(view, &given).unwrap();
    let worker = state.clone();
    let pending = record.clone();
    let delivery = tokio::spawn(async move { worker.deliver(view, pending, given).await });
    spawned
        .recv()
        .await
        .unwrap()
        .finish(Outcome::AcceptedByTmux);
    delivery.await.unwrap();
    assert_eq!(record.result().await.outcome, Outcome::AcceptedByTmux);
    assert_eq!(fake.received(), vec![bytes.clone()]);
    state.close_view(view).await;
    let code = state.issue(false).unwrap().code;
    let token = state.exchange(&code).unwrap().token;
    let ring: Vec<Value> = serde_json::from_str(&state.ring_fixture()).unwrap();
    assert_eq!(ring.len(), 1);
    let entry = ring[0].as_object().unwrap();
    let mut fields: Vec<_> = entry.keys().map(String::as_str).collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "byte_count",
            "connection_id",
            "delivery_id",
            "grant_id",
            "outcome",
            "session_label",
            "time_ms",
        ]
    );
    assert_eq!(entry["byte_count"], bytes.len());
    assert_eq!(entry["delivery_id"], 1);
    assert_eq!(entry["outcome"], "accepted_by_tmux");
    assert_eq!(entry["session_label"], label.as_str());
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
                child.finish(outcome);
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

// T-COMMIT mutation: release the start gate before the synchronous spawn, or
// let revocation invalidate without the gate, so that it enters between the
// final check and the spawn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn t_commit_revocation_cannot_enter_between_final_check_and_spawn() {
    let (state, fake, mut spawned) = fixture();
    let (view, mut events, label) = view(&state, fake.pane, true);
    let frame = show(&state, view);
    let grant = state.grant(view, view.target_token).unwrap();
    let given = input(grant, 1, frame);
    let record = state.commit(view, &given).unwrap();
    let (reached, at_spawn) = oneshot::channel();
    let (resume, resumed) = std::sync::mpsc::channel::<()>();
    *fake.before_spawn.lock().unwrap() = Some(Box::new(move || {
        reached.send(()).unwrap();
        resumed.recv().unwrap();
    }));
    let worker = state.clone();
    let pending = record.clone();
    let delivery = tokio::spawn(async move { worker.deliver(view, pending, given).await });
    // The start passed its final check and is inside the spawn.
    at_spawn.await.unwrap();
    // Run the revocation here up to its first wait. Its only wait before the
    // locked invalidation is the start gate, which the start holds.
    let revoke = state.revoke(Some(&label));
    tokio::pin!(revoke);
    assert!(futures_util::poll!(&mut revoke).is_pending());
    assert!(
        events.invalidated.borrow().is_none(),
        "revocation entered before the spawn"
    );
    resume.send(()).unwrap();
    let child = spawned.recv().await.unwrap();
    let observe = async {
        // The boundary follows the spawn, so revocation waits for its outcome.
        drop(events.invalidated.wait_for(Option::is_some).await.unwrap());
        child.finish(Outcome::AcceptedByTmux);
        delivery.await.unwrap();
    };
    let (results, ()) = tokio::join!(revoke, observe);
    let results = results.unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].outcome, Outcome::AcceptedByTmux);
    assert_eq!(fake.count.load(Ordering::SeqCst), 1);
    assert_eq!(fake.received(), vec![MARKER.as_bytes().to_vec()]);
    assert_eq!(fake.submitted.load(Ordering::SeqCst), 1);
}

// T-GRANT-RACE mutation: let the first, non-accepted outcome of a record of an
// old grant clear the connection's newer grant (skip the grant ID check).
#[tokio::test]
async fn t_grant_race_late_outcome_keeps_a_newer_grant() {
    let (state, fake, _spawned) = fixture();
    let (view, _, _) = view(&state, fake.pane, true);
    let frame = show(&state, view);
    let old = state.grant(view, view.target_token).unwrap();
    let record = state.commit(view, &input(old, 1, frame)).unwrap();
    let newer = state.replace_grant_fixture(view);
    state.finish_delivery(&record, Outcome::Unknown);
    assert_eq!(record.result().await.outcome, Outcome::Unknown);
    let current = state.commit(view, &input(newer, 2, frame)).unwrap();
    // Control: the outcome of the current grant's record still clears it.
    state.finish_delivery(&current, Outcome::Unknown);
    assert!(matches!(
        state.commit(view, &input(newer, 3, frame)),
        Err(Refusal::GrantRequired)
    ));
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

impl LiveServer {
    /// An authenticated, keep-alive request that the disabled backend refuses.
    fn discover(&self, token: &str) -> String {
        format!(
            "POST /api/ghostty/discover HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nContent-Type: application/json\r\nX-Rrx-Build: {BUILD_ID}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}",
            self.host, self.origin,
        )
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

/// A close frame with this code and this reason.
fn assert_close_reason(message: Message, code: CloseCode, reason: &str, label: &str) {
    match message {
        Message::Close(Some(frame)) => {
            assert_eq!(frame.code, code, "{label}");
            assert_eq!(frame.reason.as_str(), reason, "{label}");
        }
        other => panic!("{label}: expected a close frame, got {other:?}"),
    }
}

/// A `refused` reply with this reason and a `delivery_id` field that is
/// present and null.
fn refused_null(reply: &Value, reason: &str, label: &str) {
    assert_eq!(reply["type"], "refused", "{label}: {reply}");
    assert_eq!(reply["reason"], reason, "{label}: {reply}");
    assert_eq!(
        reply.get("delivery_id"),
        Some(&Value::Null),
        "{label}: {reply}"
    );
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
    let request = live.discover(&token);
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
    // Each Ghostty request of a session waits out the minimum interval, so the
    // keep-alive checks below see the backend answer and not `rate_limited`.
    time::sleep(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    assert_terminal_disabled(&mut authenticated_http, &chunked_request).await;
    time::sleep(GHOSTTY_FOCUS_MIN_INTERVAL).await;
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
    // A chunked body whose bytes pass the limit as they arrive. The rest of
    // the request is never sent, so no unread bytes reset the connection.
    let mut body = TcpStream::connect(live.address).await.unwrap();
    let head = format!(
        "POST /api/session HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nContent-Type: application/json\r\nX-Rrx-Build: {BUILD_ID}\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
        live.host,
        live.origin,
        COCKPIT_API_BODY_BYTES + 1,
    );
    body.write_all(head.as_bytes()).await.unwrap();
    body.write_all(&vec![b' '; COCKPIT_API_BODY_BYTES + 1])
        .await
        .unwrap();
    let bytes = read_until_closed(&mut body, COCKPIT_HEADER_TIMEOUT).await;
    assert!(bytes.starts_with(b"HTTP/1.1 413"));
}

/// Read until the server closes the connection, which must happen in time.
async fn read_until_closed(stream: &mut (impl AsyncRead + Unpin), limit: Duration) -> Vec<u8> {
    let mut bytes = Vec::new();
    // A reset after the response also ends the connection.
    let _ = time::timeout(limit, stream.read_to_end(&mut bytes))
        .await
        .expect("the server closed the connection in time");
    bytes
}

// T-LIMITS mutation: keep a connection open after a response to a request
// without a valid view token, including on an authenticated connection.
#[tokio::test]
async fn t_limits_tcp_responses_without_a_token_close_the_connection() {
    let state = State::disabled();
    let token = new_token(&state, false);
    let live = LiveServer::start(state).await;
    let post = |path: &str, origin: &str, body: &str| {
        format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nX-Rrx-Build: {BUILD_ID}\r\nContent-Length: {}\r\n\r\n{body}",
            live.host,
            body.len(),
        )
    };
    // Well before the pre-authentication deadline.
    let quick = COCKPIT_HEADER_TIMEOUT / 5;
    let alias = format!("localhost:{}", live.address.port());
    for (request, status) in [
        (
            format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", live.host),
            200,
        ),
        (format!("GET / HTTP/1.1\r\nHost: {alias}\r\n\r\n"), 421),
        (
            format!("GET /none HTTP/1.1\r\nHost: {}\r\n\r\n", live.host),
            404,
        ),
        (
            format!("DELETE / HTTP/1.1\r\nHost: {}\r\n\r\n", live.host),
            405,
        ),
        (post("/api/session", "https://other.example", "{}"), 403),
        (
            post("/api/session", &live.origin, r#"{"code":"none"}"#),
            401,
        ),
        (post("/api/overview", &live.origin, "{}"), 401),
    ] {
        let mut stream = TcpStream::connect(live.address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let response = read_until_closed(&mut stream, quick).await;
        let line = format!("HTTP/1.1 {status} ");
        assert!(response.starts_with(line.as_bytes()), "{status}");
        assert_policy_on_wire(&response);
    }
    // An authenticated connection stays open only for requests with a token.
    let mut authenticated = BufReader::new(TcpStream::connect(live.address).await.unwrap());
    assert_terminal_disabled(&mut authenticated, &live.discover(&token)).await;
    // Wait out the Ghostty minimum interval of the session (not under test here).
    time::sleep(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    assert_terminal_disabled(&mut authenticated, &live.discover(&token)).await;
    let page = format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", live.host);
    authenticated.write_all(page.as_bytes()).await.unwrap();
    let response = read_until_closed(&mut authenticated, quick).await;
    assert!(response.starts_with(b"HTTP/1.1 200 "));
}

// T-LIMITS mutations: refuse a new connection while the pre-authentication
// budget is full, evict regardless of the Origin shown, or keep an other-site
// connection open after its response.
#[tokio::test]
async fn t_limits_tcp_other_sites_cannot_hold_the_preauth_budget() {
    let (state, fake, _spawned) = fixture();
    let token = new_token(&state, false);
    let live = LiveServer::start(state).await;
    let query = format!("?target_token={}", fake.target);
    // The user's view has upgraded and not yet sent its token.
    let mut waiting = live
        .websocket(&query, &live.origin, &ws::subprotocol())
        .await
        .unwrap();
    // Other sites: the correct Host, and a wrong or no Origin.
    let partial = [
        String::new(),
        format!("GET / HTTP/1.1\r\nHost: {}\r\n", live.host),
        format!(
            "POST /api/session HTTP/1.1\r\nHost: {}\r\nOrigin: https://other.example\r\n",
            live.host
        ),
        format!("GET /ws/pane HTTP/1.1\r\nHost: {}\r\n", live.host),
    ];
    let mut held = Vec::new();
    for index in 0..2 * COCKPIT_PREAUTH_CONNECTIONS {
        let mut stream = TcpStream::connect(live.address).await.unwrap();
        let request = &partial[index % partial.len()];
        stream.write_all(request.as_bytes()).await.unwrap();
        held.push(stream);
    }
    // Let the listener accept them before the next connections.
    time::sleep(Duration::from_millis(200)).await;
    for _ in 0..2 {
        // A keep-alive page load of another site.
        let mut page = TcpStream::connect(live.address).await.unwrap();
        let request = format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", live.host);
        page.write_all(request.as_bytes()).await.unwrap();
        let response = read_until_closed(&mut page, COCKPIT_HEADER_TIMEOUT / 5).await;
        assert!(response.starts_with(b"HTTP/1.1 200 "));
    }
    let mut fresh = live
        .websocket(&query, &live.origin, &ws::subprotocol())
        .await
        .expect("a new view connection is admitted");
    for view in [&mut fresh, &mut waiting] {
        send_ws_json(&mut *view, json!({ "type": "auth", "token": token })).await;
        assert_eq!(ws_json(&mut *view).await["type"], "ready");
    }
    drop(held);
}

// T-LIMITS mutations: remove the product deadline of an unauthenticated
// connection, restart it after the WebSocket upgrade, or close earlier.
#[tokio::test]
async fn t_limits_tcp_preauth_deadline_counts_from_accept() {
    let live = LiveServer::start(State::disabled()).await;
    let before = COCKPIT_HEADER_TIMEOUT - Duration::from_secs(1);
    // The first-message timeout after a late upgrade ends past this window.
    let window = COCKPIT_HEADER_TIMEOUT..COCKPIT_HEADER_TIMEOUT + COCKPIT_HEADER_TIMEOUT / 2;
    let silent = async {
        let start = Instant::now();
        let mut stream = TcpStream::connect(live.address).await.unwrap();
        let bytes = read_until_closed(&mut stream, COCKPIT_HEADER_TIMEOUT * 2).await;
        (start.elapsed(), bytes)
    };
    let partial = async {
        let start = Instant::now();
        let mut stream = TcpStream::connect(live.address).await.unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        let bytes = read_until_closed(&mut stream, COCKPIT_HEADER_TIMEOUT * 2).await;
        (start.elapsed(), bytes)
    };
    let completed = async {
        let start = Instant::now();
        let mut stream = TcpStream::connect(live.address).await.unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        time::sleep_until(start + before).await;
        let rest = format!("Host: {}\r\n\r\n", live.host);
        stream.write_all(rest.as_bytes()).await.unwrap();
        read_until_closed(&mut stream, COCKPIT_HEADER_TIMEOUT).await
    };
    let upgraded = async {
        let start = Instant::now();
        let stream = TcpStream::connect(live.address).await.unwrap();
        time::sleep_until(start + before).await;
        let mut request = format!("ws://{}/ws/pane", live.host)
            .into_client_request()
            .unwrap();
        let headers = request.headers_mut();
        headers.insert(header::ORIGIN, live.origin.parse().unwrap());
        headers.insert("sec-websocket-protocol", ws::subprotocol().parse().unwrap());
        let (mut client, _) = client_async(request, stream).await.unwrap();
        let ended = time::timeout(COCKPIT_HEADER_TIMEOUT * 2, client.next())
            .await
            .unwrap();
        let close_frame = matches!(ended, Some(Ok(Message::Close(_))));
        (start.elapsed(), close_frame)
    };
    let (silent, partial, completed, upgraded) = tokio::join!(silent, partial, completed, upgraded);
    assert!(window.contains(&silent.0), "{:?}", silent.0);
    assert!(silent.1.is_empty());
    assert!(window.contains(&partial.0), "{:?}", partial.0);
    assert!(partial.1.is_empty());
    assert!(completed.starts_with(b"HTTP/1.1 200 "));
    // Closed at the deadline from the accept, not by the first-message
    // timeout, whose policy close would follow the upgrade.
    assert!(window.contains(&upgraded.0), "{:?}", upgraded.0);
    assert!(!upgraded.1);
}

// T-NOCRED mutation: let a response that Hyper builds for a malformed request
// reach the client without the response policy.
#[tokio::test]
async fn t_nocred_tcp_parser_errors_have_the_policy_or_no_response() {
    let live = LiveServer::start(State::disabled()).await;
    let host = &live.host;
    for request in [
        format!("GET / HTTP/1.1\r\nHost: {host}\r\nnot a header\r\n\r\n"),
        format!("GET / HTTP/1.1\r\nHost: {host}\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n"),
        "GET / HTTP/9.9\r\n\r\n".to_owned(),
        "\u{1}\r\n\r\n".to_owned(),
    ] {
        let mut stream = TcpStream::connect(live.address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let response = read_until_closed(&mut stream, COCKPIT_HEADER_TIMEOUT / 2).await;
        if !response.is_empty() {
            assert_policy_on_wire(&response);
        }
    }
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

/// Where the frame write stops (§18.1 T-FRAME-REVOKE).
#[derive(Clone, Copy, PartialEq)]
enum Pause {
    /// Just after the writer's locked re-check, before the write starts.
    AfterRecheck,
    /// At the first write of the frame, with nothing written.
    BeforeWrite,
    /// After the first half of the frame bytes.
    PartialWrite,
}

struct HeldWrite {
    socket: TcpStream,
    pause: Pause,
    reached: Option<oneshot::Sender<()>>,
    held: bool,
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
        // A held write never completes; only the writer's abort ends it.
        if self.held {
            return Poll::Pending;
        }
        let frame = buf
            .windows(MARKER.len())
            .any(|window| window == MARKER.as_bytes());
        if self.pause == Pause::AfterRecheck || !frame {
            return Pin::new(&mut self.socket).poll_write(cx, buf);
        }
        let written = if self.pause == Pause::PartialWrite {
            let half = &buf[..buf.len() / 2];
            Some(std::task::ready!(
                Pin::new(&mut self.socket).poll_write(cx, half)
            ))
        } else {
            None
        };
        self.held = true;
        self.reached.take().unwrap().send(()).unwrap();
        written.map_or(Poll::Pending, Poll::Ready)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

// T-FRAME-REVOKE mutation: drop the writer's invalidation branch, so a frame
// marked before the boundary is written after it, or a held or partial write
// ends only at the send timeout, after session revocation or a change of pane
// identity.
#[tokio::test]
async fn t_frame_revoke_tcp_discards_the_incomplete_websocket_message() {
    for pause in [Pause::AfterRecheck, Pause::BeforeWrite, Pause::PartialWrite] {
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
            let (resume, resumed) = oneshot::channel();
            let held = if pause == Pause::AfterRecheck {
                state.pause_frame_fixture(FrameHook {
                    reached,
                    resume: resumed,
                });
                None
            } else {
                Some(reached)
            };
            let transport = HeldWrite {
                socket,
                pause,
                reached: held,
                held: false,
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
            let invalidation = tokio::spawn({
                let state = state.clone();
                async move {
                    if reason == Refusal::Revoked {
                        assert!(state.revoke(None).await.unwrap().is_empty());
                    } else {
                        state.invalidate_view(view, reason).await;
                    }
                }
            });
            while !state.invalidated_fixture(id) {
                tokio::task::yield_now().await;
            }
            // The writer resumes after the boundary (AfterRecheck only).
            let _ = resume.send(());
            // Well before the send timeout, which also ends a held write.
            time::timeout(COCKPIT_HEADER_TIMEOUT / 2, async {
                invalidation.await.unwrap();
                worker.await.unwrap();
            })
            .await
            .expect("the invalidation aborted the frame write");
            let received = time::timeout(COCKPIT_HEADER_TIMEOUT, client.next())
                .await
                .unwrap();
            assert!(!matches!(received, Some(Ok(_))));
        }
    }
}

// L3 mutation: skip clearing the launch table during an all-session revoke.
#[tokio::test]
async fn t_revoke_all_cancels_a_pending_open() {
    use crate::cockpit::local_socket::{self, LocalSocket, Reply, Request};

    let root = tempfile::Builder::new()
        .prefix("c")
        .rand_bytes(3)
        .tempdir()
        .unwrap();
    let store = root.path().join("r");
    let state = State::disabled();
    let socket = LocalSocket::bind(&store).await.unwrap();
    let serve = tokio::spawn({
        let state = state.clone();
        async move { socket.run(34567, &state).await }
    });
    let mut open = local_socket::connect(&store, &Request::Open { allow_input: true })
        .await
        .unwrap();
    let Reply::Launch { code, .. } = local_socket::receive(&mut open).await.unwrap() else {
        panic!("launch response expected")
    };
    let mut revoke = local_socket::connect(&store, &Request::Revoke { session: None })
        .await
        .unwrap();
    let Reply::Revoked { deliveries } = local_socket::receive(&mut revoke).await.unwrap() else {
        panic!("revocation expected")
    };
    assert!(deliveries.is_empty());
    assert!(matches!(state.exchange(&code), Err(Refusal::Unauthorized)));
    assert!(matches!(
        time::timeout(COCKPIT_HEADER_TIMEOUT, local_socket::receive(&mut open))
            .await
            .unwrap()
            .unwrap(),
        Reply::Expired
    ));
    serve.abort();
    assert!(serve.await.unwrap_err().is_cancelled());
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

/// The next message, which must be a text message (the page ignores any
/// other) holding JSON.
async fn ws_json<S: AsyncRead + AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>) -> Value {
    match next_ws(ws).await {
        Message::Text(text) => serde_json::from_str(text.as_str()).unwrap(),
        other => panic!("expected a text message, got {other:?}"),
    }
}

async fn send_ws_json<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    value: Value,
) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

/// The next message other than a frame, which must have this type.
async fn reply_of<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    kind: &str,
) -> Value {
    loop {
        let message = ws_json(ws).await;
        if message["type"] != "frame" {
            assert_eq!(message["type"], kind);
            return message;
        }
    }
}

type Memory = WebSocketStream<DuplexStream>;

/// Start the production WebSocket handler on an in-memory transport.
async fn memory_handler(state: &Arc<State>, target: TargetToken) -> (Memory, JoinHandle<()>) {
    let (client, server) = tokio::io::duplex(1 << 20);
    let worker = tokio::spawn({
        let state = state.clone();
        async move {
            let server =
                WebSocketStream::from_raw_socket(server, Role::Server, Some(ws::config())).await;
            ws::run(server, &state, &budget(), Some(target)).await;
        }
    });
    let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
    (client, worker)
}

/// Run the production WebSocket handler on an in-memory transport. Returns
/// the client after `ready` and the first frame, the handler task, the view
/// ID and that frame.
async fn memory_view(
    state: &Arc<State>,
    target: TargetToken,
    token: &str,
) -> (Memory, JoinHandle<()>, Uuid, Value) {
    let (mut client, worker) = memory_handler(state, target).await;
    send_ws_json(&mut client, json!({ "type": "auth", "token": token })).await;
    let ready = ws_json(&mut client).await;
    assert_eq!(ready["type"], "ready");
    let id = serde_json::from_value(ready["connection_id"].clone()).unwrap();
    let frame = ws_json(&mut client).await;
    assert_eq!(frame["type"], "frame");
    (client, worker, id, frame)
}

async fn send_input<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    grant: &Value,
    frame: &Value,
) {
    let input = json!({
        "type": "input", "grant_id": grant["grant_id"], "delivery_id": 1,
        "seen_frame_id": frame["frame_id"], "bytes": MARKER.as_bytes(),
    });
    send_ws_json(ws, input).await;
}

/// An in-memory server transport that runs a check when the handler drops
/// it, which is when the peer can first observe the end.
struct ObservedDrop {
    inner: DuplexStream,
    on_drop: Arc<Mutex<Option<SpawnHook>>>,
}

impl AsyncRead for ObservedDrop {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for ObservedDrop {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl Drop for ObservedDrop {
    fn drop(&mut self) {
        let hook = self.on_drop.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

// T-COMMIT / R5-H2 mutations: record the disconnect after the transport drops
// (after the `select!` of `ws::run`), or only when the close obtains the start
// gate. A started client whose outcome arrives as the peer sees the end then
// resolves `accepted_by_tmux`, or a start whose final check follows the end
// spawns a client for a peer that is gone.
#[tokio::test]
async fn t_commit_disconnect_is_recorded_before_the_transport_drops() {
    for started in [false, true] {
        let (state, fake, mut spawned) = fixture();
        let token = new_token(&state, true);
        let on_drop: Arc<Mutex<Option<SpawnHook>>> = Arc::default();
        let (client, server) = tokio::io::duplex(1 << 20);
        let transport = ObservedDrop {
            inner: server,
            on_drop: on_drop.clone(),
        };
        let worker = tokio::spawn({
            let state = state.clone();
            let target = fake.target;
            async move {
                let server =
                    WebSocketStream::from_raw_socket(transport, Role::Server, Some(ws::config()))
                        .await;
                ws::run(server, &state, &budget(), Some(target)).await;
            }
        });
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        send_ws_json(&mut client, json!({ "type": "auth", "token": token })).await;
        let ready = ws_json(&mut client).await;
        assert_eq!(ready["type"], "ready");
        let id = serde_json::from_value(ready["connection_id"].clone()).unwrap();
        let frame = ws_json(&mut client).await;
        assert_eq!(frame["type"], "frame");
        let request = json!({ "type": "grant_request", "target_token": fake.target });
        send_ws_json(&mut client, request).await;
        let grant = reply_of(&mut client, "grant").await;
        // Unstarted: the gate is held, so the final check of the start
        // follows the end of the transport.
        let gate = if started {
            None
        } else {
            Some(state.start_gate_fixture().await)
        };
        send_input(&mut client, &grant, &frame).await;
        let child = if started {
            Some(spawned.recv().await.unwrap())
        } else {
            while !state.in_flight_fixture(id) {
                tokio::task::yield_now().await;
            }
            None
        };
        let (observed, at_drop) = oneshot::channel();
        let observer = state.clone();
        *on_drop.lock().unwrap() = Some(Box::new(move || {
            let marked = observer.disconnected_fixture(id);
            if let Some(child) = child {
                // The terminal accepts the bytes as the peer sees the end.
                child.finish(Outcome::AcceptedByTmux);
            }
            let _ = observed.send(marked);
        }));
        drop(client);
        assert!(
            at_drop.await.unwrap(),
            "the transport dropped before the disconnect was recorded"
        );
        drop(gate);
        worker.await.unwrap();
        let ring: Vec<Value> = serde_json::from_str(&state.ring_fixture()).unwrap();
        assert_eq!(ring.len(), 1);
        assert_eq!(ring[0]["outcome"], "unknown");
        // One start at most, and nothing is resent.
        assert_eq!(fake.count.load(Ordering::SeqCst), usize::from(started));
        assert_eq!(fake.received().len(), usize::from(started));
        assert_eq!(fake.stops.load(Ordering::SeqCst), usize::from(started));
    }
}

// T-COMMIT mutations: let a disconnect after the final check cancel the
// spawn, report the outcome of a client started before the disconnect, or
// start it again. The final check under the start gate is the commit point.
#[tokio::test]
async fn t_commit_disconnect_after_the_final_check_is_started_and_unknown() {
    let (state, fake, mut spawned) = fixture();
    let (view, _events, _) = view(&state, fake.pane, true);
    let frame = show(&state, view);
    let grant = state.grant(view, view.target_token).unwrap();
    let given = input(grant, 1, frame);
    let record = state.commit(view, &given).unwrap();
    // The transport ends inside the spawn, after the final check.
    let observer = state.clone();
    *fake.before_spawn.lock().unwrap() = Some(Box::new(move || observer.disconnect(view)));
    state.deliver(view, record.clone(), given).await;
    assert_eq!(record.result().await.outcome, Outcome::Unknown);
    let child = spawned.try_recv().expect("the delivery started");
    assert!(spawned.try_recv().is_err());
    // A late acceptance by the terminal does not change the outcome.
    child.finish(Outcome::AcceptedByTmux);
    state.finish_delivery(&record, Outcome::AcceptedByTmux);
    assert_eq!(record.result().await.outcome, Outcome::Unknown);
    assert_eq!(fake.count.load(Ordering::SeqCst), 1);
    assert_eq!(fake.received(), vec![MARKER.as_bytes().to_vec()]);
    assert_eq!(fake.stops.load(Ordering::SeqCst), 1);
    let ring: Vec<Value> = serde_json::from_str(&state.ring_fixture()).unwrap();
    assert_eq!(ring.len(), 1);
    assert_eq!(ring[0]["outcome"], "unknown");
}

// T-SEP mutation: accept a WebSocket message as an array or with an unknown
// field (a unit-like revoke variant ignores them), changing the view.
#[tokio::test]
async fn t_sep_websocket_messages_are_exact_json_objects() {
    let (state, fake, _spawned) = fixture();
    let token = new_token(&state, true);
    let (mut client, worker, _, _) = memory_view(&state, fake.target, &token).await;
    for refused in [
        json!(["revoke"]),
        json!({ "type": "revoke", "all": true }),
        json!(["grant_request", fake.target]),
    ] {
        send_ws_json(&mut client, refused).await;
        let reply = reply_of(&mut client, "refused").await;
        assert_eq!(reply["reason"], "invalid_input");
    }
    // The view is unchanged: it grants, then revokes on an exact request.
    let request = json!({ "type": "grant_request", "target_token": fake.target });
    send_ws_json(&mut client, request).await;
    reply_of(&mut client, "grant").await;
    send_ws_json(&mut client, json!({ "type": "revoke" })).await;
    reply_of(&mut client, "revoked").await;
    drop(client);
    worker.await.unwrap();
}

// T-SEP mutations: decode the first WebSocket message without the object
// check (serde accepts the auth variant as an array), or ignore its unknown
// fields, so a malformed authentication reaches `ready`.
#[tokio::test]
async fn t_sep_websocket_authentication_is_an_exact_json_object() {
    let (state, fake, _spawned) = fixture();
    let token = new_token(&state, true);
    for refused in [
        json!(["auth", token]),
        json!({ "type": "auth", "token": token, "label": "extra" }),
    ] {
        let (mut client, worker) = memory_handler(&state, fake.target).await;
        send_ws_json(&mut client, refused).await;
        assert_close(next_ws(&mut client).await, CloseCode::Policy);
        drop(client);
        worker.await.unwrap();
    }
    // Control: the exact object reaches `ready` with the same token.
    let (client, worker, _, _) = memory_view(&state, fake.target, &token).await;
    drop(client);
    worker.await.unwrap();
}

// T-FRAME-REVOKE mutations: compare a capture without its pane identity, or
// complete an invalidation while a frame write mark is still held.
#[tokio::test]
async fn t_frame_revoke_identity_change_waits_for_the_marked_write() {
    let (state, fake, _spawned) = fixture();
    let token = new_token(&state, true);
    let (reached, paused) = oneshot::channel();
    let (resume, resumed) = oneshot::channel();
    state.pause_frame_fixture(FrameHook {
        reached,
        resume: resumed,
    });
    let (mut client, worker) = memory_handler(&state, fake.target).await;
    send_ws_json(&mut client, json!({ "type": "auth", "token": token })).await;
    let ready = ws_json(&mut client).await;
    assert_eq!(ready["type"], "ready");
    let id = serde_json::from_value(ready["connection_id"].clone()).unwrap();
    // The writer marked the first frame and holds the mark.
    paused.await.unwrap();
    fake.replaced.store(true, Ordering::SeqCst);
    // A later capture reports another identity; only the comparison in
    // `offer` ends the view.
    time::timeout(COCKPIT_HEADER_TIMEOUT, async {
        while !state.invalidated_fixture(id) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the identity change ended the view");
    // A revocation includes the held mark and must wait for it.
    let revoke = state.revoke(None);
    tokio::pin!(revoke);
    assert!(
        futures_util::poll!(&mut revoke).is_pending(),
        "the revocation completed while the write mark was held"
    );
    resume.send(()).unwrap();
    let results = time::timeout(COCKPIT_HEADER_TIMEOUT / 2, revoke)
        .await
        .expect("the writer aborted the marked frame")
        .unwrap();
    assert!(results.is_empty());
    // The frame of the old identity is never written.
    let received = time::timeout(COCKPIT_HEADER_TIMEOUT, client.next())
        .await
        .unwrap();
    assert!(!matches!(received, Some(Ok(Message::Text(_)))));
    worker.await.unwrap();
}

/// An authenticated Ghostty request, which the disabled backend refuses.
fn discover_request(token: &str) -> Request<Full<Bytes>> {
    let mut request = api("/api/ghostty/discover", json!({}));
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    request
}

// T-LIMITS mutation: let `ConnectionBudget::authenticated` leave the budget
// without comparing the time with the deadline, so a request processed before
// the deadline timer authenticates at or past the deadline.
#[tokio::test(start_paused = true)]
async fn t_limits_preauth_deadline_bounds_http_authentication() {
    let just_before = COCKPIT_HEADER_TIMEOUT - Duration::from_millis(1);
    for (wait, timer_first, authenticated) in [
        (just_before, false, true),
        (COCKPIT_HEADER_TIMEOUT, false, false),
        (COCKPIT_HEADER_TIMEOUT, true, false),
    ] {
        let state = State::disabled();
        let token = new_token(&state, false);
        let server = server(state);
        let permit = budget();
        time::advance(wait).await;
        if timer_first {
            permit.ended().await;
        }
        let reply = http::handle(&server, discover_request(&token), &permit).await;
        let closing = reply
            .headers()
            .get(header::CONNECTION)
            .is_some_and(|value| value == "close");
        let ended = permit.ended();
        tokio::pin!(ended);
        if authenticated {
            assert_eq!(reply.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert!(!closing);
            // The connection left the budget; the deadline no longer ends it.
            assert!(futures_util::poll!(&mut ended).is_pending());
        } else {
            assert_eq!(reply.status(), StatusCode::UNAUTHORIZED, "{timer_first}");
            assert!(closing);
            if !timer_first {
                // The entry stayed in the budget, so the deadline ends it.
                assert!(futures_util::poll!(&mut ended).is_ready());
            }
        }
    }
}

// T-LIMITS mutation: let `ConnectionBudget::authenticated` leave the budget
// without comparing the time with the deadline, so a first message received
// together with the deadline timer authenticates the WebSocket.
#[tokio::test(start_paused = true)]
async fn t_limits_preauth_deadline_bounds_websocket_authentication() {
    let just_before = COCKPIT_HEADER_TIMEOUT - Duration::from_millis(1);
    for (wait, timer_first, authenticated) in [
        (just_before, false, true),
        (COCKPIT_HEADER_TIMEOUT, false, false),
        (COCKPIT_HEADER_TIMEOUT, true, false),
    ] {
        let (state, fake, _spawned) = fixture();
        let token = new_token(&state, true);
        let permit = budget();
        let (client, server) = tokio::io::duplex(1 << 20);
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let server =
            WebSocketStream::from_raw_socket(server, Role::Server, Some(ws::config())).await;
        // The first message is already received when the handler starts, so
        // its biased select reads it before it looks at the deadline timer.
        send_ws_json(&mut client, json!({ "type": "auth", "token": token })).await;
        time::advance(wait).await;
        if timer_first {
            permit.ended().await;
        }
        let observe = async move {
            let first = time::timeout(COCKPIT_HEADER_TIMEOUT, client.next())
                .await
                .unwrap();
            // Ends the handler of an authenticated view.
            drop(client);
            first
        };
        let ((), first) =
            tokio::join!(ws::run(server, &state, &permit, Some(fake.target)), observe);
        let ready = matches!(
            &first,
            Some(Ok(Message::Text(text))) if text.contains(r#""type":"ready""#)
        );
        assert_eq!(ready, authenticated, "{wait:?} {timer_first}");
    }
}

// T-LIMITS mutation: send the authentication refusal or the size close of an
// unauthenticated WebSocket with only the send timeout, past the deadline
// counted from the accept.
#[tokio::test(start_paused = true)]
async fn t_limits_preauth_close_does_not_wait_past_the_deadline() {
    let refused = json!({ "type": "auth", "token": "none" }).to_string();
    let oversize = " ".repeat(COCKPIT_WS_MESSAGE_BYTES + 1);
    for first in [refused, oversize] {
        let state = State::disabled();
        let permit = budget();
        let start = Instant::now();
        // No close frame fits in the transport, and the client never reads.
        let (client, server) = tokio::io::duplex(4);
        let mut client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let server =
            WebSocketStream::from_raw_socket(server, Role::Server, Some(ws::config())).await;
        // The first message arrives one second before the deadline; the
        // send timeout alone would end the close four seconds after it.
        time::advance(COCKPIT_HEADER_TIMEOUT - Duration::from_secs(1)).await;
        let send = async {
            let _ = client.send(Message::Text(first.into())).await;
        };
        tokio::join!(ws::run(server, &state, &permit, None), send);
        let elapsed = Instant::now() - start;
        assert!(elapsed <= COCKPIT_HEADER_TIMEOUT, "{elapsed:?}");
    }
}

// A non-periodic reference target token, written once as bytes and once as
// text.
const TOKEN_VALUE: [u8; 32] = [
    0x0b, 0x30, 0x55, 0x7a, 0x9f, 0xc4, 0xe9, 0x0e, 0x33, 0x58, 0x7d, 0xa2, 0xc7, 0xec, 0x11, 0x36,
    0x5b, 0x80, 0xa5, 0xca, 0xef, 0x14, 0x39, 0x5e, 0x83, 0xa8, 0xcd, 0xf2, 0x17, 0x3c, 0x61, 0x86,
];
const TOKEN_TEXT: &str = "0b30557a9fc4e90e33587da2c7ec11365b80a5caef14395e83a8cdf2173c6186";

/// Inputs that differ from `TOKEN_TEXT` in one way, and other well-formed
/// tokens, with a label and whether a target token may be read from each.
fn target_token_cases() -> Vec<(String, String, bool)> {
    let mut cases = Vec::new();
    let repeated = TOKEN_TEXT.repeat(6);
    for len in (0..=130).chain([320]) {
        cases.push((
            format!("length {len}"),
            repeated[..len].to_owned(),
            len == 64,
        ));
    }
    for position in 0..TOKEN_TEXT.len() {
        for byte in (0..=127u8).filter(|&byte| byte != TOKEN_TEXT.as_bytes()[position]) {
            let mut text = TOKEN_TEXT.as_bytes().to_vec();
            text[position] = byte;
            let accepted = matches!(byte, b'0'..=b'9' | b'a'..=b'f');
            let text = String::from_utf8(text).unwrap();
            cases.push((format!("byte {byte:#04x} at {position}"), text, accepted));
        }
    }
    // Both are two bytes in UTF-8; U+0661 is a decimal digit outside ASCII.
    for other in ['é', '\u{0661}'] {
        for position in 0..TOKEN_TEXT.len() - 1 {
            let text = format!(
                "{}{other}{}",
                &TOKEN_TEXT[..position],
                &TOKEN_TEXT[position + 2..]
            );
            cases.push((format!("{other:?} at {position}"), text, false));
        }
    }
    for (label, text) in [
        ("leading space", format!(" {TOKEN_TEXT}")),
        ("trailing space", format!("{TOKEN_TEXT} ")),
        ("leading tab", format!("\t{TOKEN_TEXT}")),
        ("trailing tab", format!("{TOKEN_TEXT}\t")),
        ("trailing newline", format!("{TOKEN_TEXT}\n")),
        ("trailing CRLF", format!("{TOKEN_TEXT}\r\n")),
    ] {
        cases.push((label.to_owned(), text, false));
    }
    for digit in ['0', 'f'] {
        cases.push((format!("all {digit}"), digit.to_string().repeat(64), true));
    }
    cases
}

/// Runs one case and names it if the code under test panics.
fn target_token_case<T>(label: &str, run: impl FnOnce() -> T + std::panic::UnwindSafe) -> T {
    std::panic::catch_unwind(run).unwrap_or_else(|_| panic!("{label}: panicked"))
}

/// A JSON string literal that writes every UTF-16 code unit of `text` as an
/// escape.
fn escaped_json_string(text: &str) -> String {
    let escapes: String = text
        .encode_utf16()
        .map(|unit| format!("\\u{unit:04x}"))
        .collect();
    format!("\"{escapes}\"")
}

/// A target token is read only from 64 lowercase hex digits; anything else is
/// refused as stale.
#[test]
fn target_token_parses_only_64_lowercase_hex() {
    let token = target_token_case("reference", || TOKEN_TEXT.parse::<TargetToken>());
    assert_eq!(token, Ok(TargetToken(TOKEN_VALUE)));
    let shown = target_token_case("reference", || token.unwrap().to_string());
    assert_eq!(shown, TOKEN_TEXT);
    for (label, text, accepted) in target_token_cases() {
        match target_token_case(&label, || text.parse::<TargetToken>()) {
            Ok(token) => {
                assert!(accepted, "{label}: accepted {text:?}");
                let shown = target_token_case(&label, || token.to_string());
                assert_eq!(shown, text, "{label}");
            }
            Err(refusal) => {
                assert!(!accepted, "{label}: refused {text:?}");
                assert_eq!(refusal, Refusal::TargetStale, "{label}");
            }
        }
    }
}

/// Reading a target token from a JSON value or from JSON text accepts exactly
/// the strings and values the parser accepts, and nothing that is not a string.
#[test]
fn target_token_deserialize_uses_the_same_check() {
    let read = target_token_case("reference", || {
        serde_json::from_value::<TargetToken>(json!(TOKEN_TEXT))
    });
    assert_eq!(read.unwrap(), TargetToken(TOKEN_VALUE));
    for (label, text, accepted) in target_token_cases() {
        let value = Value::String(text.clone());
        let from_value = target_token_case(&label, || serde_json::from_value::<TargetToken>(value));
        let body = serde_json::to_vec(&text).unwrap();
        let from_body = target_token_case(&label, || serde_json::from_slice::<TargetToken>(&body));
        for (source, read) in [("value", from_value.ok()), ("body", from_body.ok())] {
            assert_eq!(read.is_some(), accepted, "{label} from {source}: {text:?}");
            if let Some(token) = read {
                let parsed = target_token_case(&label, || text.parse::<TargetToken>());
                assert_eq!(Ok(token), parsed, "{label} from {source}");
            }
        }
    }
    let escaped = escaped_json_string(TOKEN_TEXT);
    let read = target_token_case("escaped", || serde_json::from_str::<TargetToken>(&escaped));
    assert_eq!(read.unwrap(), TargetToken(TOKEN_VALUE));
    let escaped = escaped_json_string(&TOKEN_TEXT.to_ascii_uppercase());
    let read = target_token_case("escaped upper", || {
        serde_json::from_str::<TargetToken>(&escaped)
    });
    assert!(read.is_err());
    for value in [
        Value::Null,
        json!(true),
        json!(64),
        json!(TOKEN_VALUE),
        json!(TOKEN_TEXT.as_bytes()),
        json!([TOKEN_TEXT]),
        json!({ "token": TOKEN_TEXT }),
    ] {
        let label = value.to_string();
        let body = serde_json::to_vec(&value).unwrap();
        let from_value = target_token_case(&label, || serde_json::from_value::<TargetToken>(value));
        assert!(from_value.is_err(), "{label} from value");
        let from_body = target_token_case(&label, || serde_json::from_slice::<TargetToken>(&body));
        assert!(from_body.is_err(), "{label} from body");
    }
}

/// The target of the route tests: `1a` repeated, with digits and letters.
const ROUTE_TARGET: TargetToken = TargetToken([0x1a; 32]);

/// Another well-formed target, `2b` repeated.
const ROUTE_OTHER: TargetToken = TargetToken([0x2b; 32]);

/// Malformed target token strings, each derived from the well-formed `good`.
fn malformed_token_texts(good: &str) -> Vec<(&'static str, String)> {
    let upper = good.to_ascii_uppercase();
    assert_ne!(upper, good, "the uppercase case must change the value");
    vec![
        ("63 digits", good[..63].to_owned()),
        ("65 digits", format!("{good}0")),
        ("uppercase", upper),
        ("non-hex digit", format!("g{}", &good[1..])),
        ("leading space", format!(" {good}")),
    ]
}

/// Malformed `target_token` values for a JSON body; `None` leaves the field
/// out.
fn malformed_token_values(good: &str) -> Vec<(&'static str, Option<Value>)> {
    let mut values: Vec<_> = malformed_token_texts(good)
        .into_iter()
        .map(|(label, text)| (label, Some(Value::String(text))))
        .collect();
    values.push(("number", Some(json!(1))));
    values.push(("null", Some(Value::Null)));
    values.push(("missing field", None));
    values
}

fn with_target_token(mut object: Value, target: Option<Value>) -> Value {
    if let Some(target) = target {
        object["target_token"] = target;
    }
    object
}

/// A session token of the same length that was never issued.
fn unissued_token(issued: &str) -> String {
    let (head, last) = issued.split_at(issued.len() - 1);
    let other = format!("{head}{}", if last == "0" { "1" } else { "0" });
    assert_ne!(other, issued);
    other
}

/// Close the client and read until the server ends the connection, all
/// within the timeout. Only an end of the connection counts, including the
/// transport errors of a peer that has already dropped it (the handler
/// returns right after its close frame, so the reply to it can meet a closed
/// socket); any other error while reading fails with the label. The result
/// of sending the close is ignored: the reading that follows decides.
async fn close_client(client: &mut Client, label: &str) {
    use std::io::ErrorKind;
    use tokio_tungstenite::tungstenite::{Error, error::ProtocolError};
    time::timeout(COCKPIT_HEADER_TIMEOUT, async {
        let _ = client.close(None).await;
        loop {
            match client.next().await {
                Some(Ok(_)) => {}
                None
                | Some(Err(
                    Error::ConnectionClosed
                    | Error::AlreadyClosed
                    | Error::Protocol(ProtocolError::ResetWithoutClosingHandshake),
                )) => return,
                Some(Err(Error::Io(error)))
                    if matches!(
                        error.kind(),
                        ErrorKind::BrokenPipe
                            | ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::UnexpectedEof
                    ) =>
                {
                    return;
                }
                Some(Err(error)) => panic!("{label}: closing: {error}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{label}: the server did not end the connection"));
}

// Query mutations of `upgrade` (decode, trim, cut at `=`, ignore a duplicate,
// fall back to another pair or a fixed target, match the name loosely, take
// the value of a loosely matched pair) and the `run` mutations of the
// refusal (also sent as a binary message) and the `view_unavailable` close.
#[tokio::test]
async fn t_target_token_query_extraction_over_tcp() {
    let (state, fake, _spawned) = fixture_with_target(ROUTE_TARGET, None);
    let token = new_token(&state, true);
    let live = LiveServer::start(state).await;
    let good = fake.target.to_string();
    let upper = good.to_ascii_uppercase();
    assert_ne!(upper, good);
    // A well-formed value that the terminal does not resolve: a pair that
    // must be ignored carries it, so taking the wrong value is refused.
    let ignored = ROUTE_OTHER.to_string();
    assert_ne!(ignored, good);
    let refused = [
        String::new(),
        "?target_token".to_owned(),
        format!("?Target_Token={good}"),
        format!("?xtarget_token={good}"),
        format!("?%74arget_token={good}"),
        "?target_token=".to_owned(),
        format!("?target_token={good}&target_token={good}"),
        format!("?target_token={good}&target_token="),
        format!("?target_token=&target_token={good}"),
        format!("?target_token=%31{}", &good[1..]),
        format!("?target_token={good}%20"),
        format!("?target_token={good}+"),
        format!("?target_token={good}=x"),
        format!("?target_token={upper}"),
    ];
    // Acceptance condition 2: the controls of the refused cases above, each
    // differing from one of them only in what the condition looks at. A
    // deliberate change to refuse them is a change of that contract. Each
    // opens a view. A view's slot is freed by `close_view` after its
    // connection ends, so closing one does not free its slot before the next
    // opens: the reached cases stay at most `COCKPIT_MAX_VIEWS` (4), which can
    // all be open at once.
    let reached = [
        format!("?target_token={good}"),
        format!("?a=1&target_token={good}&b=2"),
        format!("?target_token={good}&target_token"),
        format!("?Target_Token={ignored}&target_token={good}"),
    ];
    assert!(reached.len() <= COCKPIT_MAX_VIEWS);
    let auth = json!({ "type": "auth", "token": token });
    for query in &refused {
        let label = format!("query {query:?}");
        let before = fake.resolves.load(Ordering::SeqCst);
        let mut client = live
            .websocket(query, &live.origin, &ws::subprotocol())
            .await
            .unwrap();
        send_ws_json(&mut client, auth.clone()).await;
        refused_null(&ws_json(&mut client).await, "target_stale", &label);
        let close = next_ws(&mut client).await;
        assert_close_reason(close, CloseCode::Policy, "view_unavailable", &label);
        close_client(&mut client, &label).await;
        assert_eq!(fake.resolves.load(Ordering::SeqCst), before, "{label}");
    }
    for query in &reached {
        let label = format!("query {query:?}");
        let before = fake.resolves.load(Ordering::SeqCst);
        let mut client = live
            .websocket(query, &live.origin, &ws::subprotocol())
            .await
            .unwrap();
        send_ws_json(&mut client, auth.clone()).await;
        let reply = ws_json(&mut client).await;
        assert_eq!(reply["type"], "ready", "{label}: {reply}");
        close_client(&mut client, &label).await;
        assert_eq!(fake.resolves.load(Ordering::SeqCst), before + 1, "{label}");
    }
}

// `run` mutations: check or resolve the target before authentication, change
// the code or reason of the `auth_required` close, read a binary message as
// text, or revoke the session on a failure.
#[tokio::test]
async fn t_auth_failure_sends_only_auth_required_over_tcp() {
    let (state, fake, _spawned) = fixture_with_target(ROUTE_TARGET, None);
    let token = new_token(&state, true);
    let live = LiveServer::start(state.clone()).await;
    let good = fake.target.to_string();
    let queries = [format!("?target_token={good}"), "?target_token=".to_owned()];
    let auth = |token: &str| json!({ "type": "auth", "token": token }).to_string();
    let failures = [
        (
            "unissued token",
            Message::Text(auth(&unissued_token(&token)).into()),
        ),
        ("not JSON", Message::Text("not json".into())),
        (
            "binary message",
            Message::Binary(auth(&token).into_bytes().into()),
        ),
    ];
    let attempt = async |query: &str, first: Message, label: String| {
        let mut client = live
            .websocket(query, &live.origin, &ws::subprotocol())
            .await
            .unwrap();
        client.send(first).await.unwrap();
        let close = next_ws(&mut client).await;
        assert_close_reason(close, CloseCode::Policy, "auth_required", &label);
        close_client(&mut client, &label).await;
    };
    for query in &queries {
        for (name, first) in &failures {
            attempt(query, first.clone(), format!("{name}, query {query:?}")).await;
        }
    }
    // Control: after the failures the issued token still authenticates as
    // text, so the binary message was refused for its type. With no target
    // the reply follows the authentication and resolves nothing.
    let label = "control, text message";
    let mut client = live
        .websocket("?target_token=", &live.origin, &ws::subprotocol())
        .await
        .unwrap();
    client
        .send(Message::Text(auth(&token).into()))
        .await
        .unwrap();
    refused_null(&ws_json(&mut client).await, "target_stale", label);
    let close = next_ws(&mut client).await;
    assert_close_reason(close, CloseCode::Policy, "view_unavailable", label);
    close_client(&mut client, label).await;
    // An explicit revocation removes the token, as for an unissued one. The
    // expiry of a kept entry is `t_auth_launch_idle_and_absolute_expiration`.
    state.revoke(None).await.unwrap();
    for query in &queries {
        let first = Message::Text(auth(&token).into());
        attempt(query, first, format!("revoked token, query {query:?}")).await;
    }
    assert_eq!(fake.resolves.load(Ordering::SeqCst), 0);
}

// `read_loop` mutations: answer an unreadable message with another reason,
// with no reply or by closing; `grant` mutation: drop the comparison with the
// view's target token, grant any target the terminal resolves, or drop the
// held grant on a refusal; and leaving out a null `delivery_id`. Time is
// paused, so the first frame stays fresh for the input after the refusals.
#[tokio::test(start_paused = true)]
async fn t_grant_request_refuses_malformed_tokens_and_keeps_the_view() {
    let (state, fake, mut spawned) = fixture_with_target(ROUTE_TARGET, Some(ROUTE_OTHER));
    let token = new_token(&state, true);
    let (mut client, worker, _, frame) = memory_view(&state, fake.target, &token).await;
    let good = fake.target.to_string();
    let request =
        |target: Option<Value>| with_target_token(json!({ "type": "grant_request" }), target);
    let granted = async |client: &mut Memory, label: &str| {
        let grant = time::timeout(COCKPIT_HEADER_TIMEOUT, reply_of(client, "grant"))
            .await
            .unwrap_or_else(|_| panic!("{label}: no grant"));
        let id = serde_json::from_value::<Uuid>(grant["grant_id"].clone());
        assert!(id.is_ok(), "{label}: {grant}");
        grant
    };
    // A grant held before the refusals.
    send_ws_json(&mut client, request(Some(json!(good)))).await;
    let held = granted(&mut client, "first grant").await;
    for (label, value) in malformed_token_values(&good) {
        send_ws_json(&mut client, request(value)).await;
        let reply = time::timeout(COCKPIT_HEADER_TIMEOUT, reply_of(&mut client, "refused"))
            .await
            .unwrap_or_else(|_| panic!("{label}: no reply"));
        refused_null(&reply, "invalid_input", label);
    }
    // Another target that the terminal resolves too: only the view's target
    // is granted.
    assert!(fake.resolve_pane(ROUTE_OTHER).is_ok());
    send_ws_json(&mut client, request(Some(json!(ROUTE_OTHER)))).await;
    let reply = time::timeout(COCKPIT_HEADER_TIMEOUT, reply_of(&mut client, "refused"))
        .await
        .expect("another target: no reply");
    refused_null(&reply, "target_stale", "another target");
    // The view is unchanged: the grant held before the refusals still
    // admits input, which reaches the terminal.
    send_input(&mut client, &held, &frame).await;
    // A refusal of the input fails with its reason, not as a missing start.
    let child = time::timeout(COCKPIT_HEADER_TIMEOUT, async {
        tokio::select! {
            child = spawned.recv() => child.expect("input with the held grant: spawner closed"),
            reply = reply_of(&mut client, "refused") => {
                panic!("input with the held grant: refused: {reply}")
            }
        }
    })
    .await
    .expect("input with the held grant: no start");
    child.finish(Outcome::AcceptedByTmux);
    let delivery = time::timeout(COCKPIT_HEADER_TIMEOUT, reply_of(&mut client, "delivery"))
        .await
        .expect("input with the held grant: no delivery");
    assert_eq!(delivery["outcome"], "accepted_by_tmux", "{delivery}");
    // The connection continues: a new request is granted.
    send_ws_json(&mut client, request(Some(json!(good)))).await;
    granted(&mut client, "last grant").await;
    drop(client);
    time::timeout(COCKPIT_HEADER_TIMEOUT, worker)
        .await
        .expect("the handler did not end")
        .unwrap();
}

// `route` mutations: parse the Focus body's `target_token` field before the
// session check (the body itself is read, within its limits, before; every
// unauthenticated body here is a JSON object, so a check of the JSON syntax
// alone before the session check is not covered); Focus
// mutations: default a missing `target_token`, or answer an unreadable body
// with another status or error.
#[tokio::test(start_paused = true)]
async fn t_ghostty_focus_refuses_a_malformed_body_after_authentication() {
    let (state, fake, _) = fixture_with_target(ROUTE_TARGET, None);
    let token = new_token(&state, false);
    let unissued = unissued_token(&token);
    let server = server(state);
    let good = fake.target.to_string();
    let focus = |target: Option<Value>| with_target_token(json!({}), target);
    let path = "/api/ghostty/focus";
    for (label, value) in malformed_token_values(&good) {
        let reply = dispatch(&server, bearer(path, focus(value), &token)).await;
        assert_eq!(reply.status(), StatusCode::BAD_REQUEST, "{label}");
        let error = body(reply).await;
        assert_eq!(error.as_ref(), br#"{"error":"invalid_request"}"#, "{label}");
        time::advance(GHOSTTY_FOCUS_MIN_INTERVAL).await;
    }
    // Without a session every body, malformed or not, gets the same 401.
    let wellformed = focus(Some(json!(good)));
    let mut bodies: Vec<_> = malformed_token_values(&good)
        .into_iter()
        .map(|(label, value)| (label, focus(value)))
        .collect();
    bodies.push(("well-formed", wellformed.clone()));
    for (body_label, params) in &bodies {
        for (label, request) in [
            ("no bearer", api(path, params.clone())),
            ("unissued bearer", bearer(path, params.clone(), &unissued)),
        ] {
            let reply = dispatch(&server, request).await;
            assert_eq!(
                reply.status(),
                StatusCode::UNAUTHORIZED,
                "{label}, {body_label}"
            );
            let error = body(reply).await;
            assert_eq!(
                error.as_ref(),
                br#"{"error":"unauthorized"}"#,
                "{label}, {body_label}"
            );
            time::advance(GHOSTTY_FOCUS_MIN_INTERVAL).await;
        }
    }
    assert_eq!(fake.ghostty_calls.load(Ordering::SeqCst), 0);
    // Control: the issued bearer with the well-formed body reaches the terminal.
    let reply = dispatch(&server, bearer(path, wellformed, &token)).await;
    assert_eq!(reply.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body(reply).await.as_ref(),
        br#"{"error":"terminal_disabled"}"#
    );
    assert_eq!(fake.ghostty_calls.load(Ordering::SeqCst), 1);
}
