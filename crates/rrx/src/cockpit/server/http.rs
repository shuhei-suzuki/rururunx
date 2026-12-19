use super::{BUILD_ID, Refusal, Server, TargetToken, limits::*, listener::ConnectionBudget, ws};
use crate::{cockpit::projection::OverviewCursor, domain::ProjectId};
use http_body_util::{BodyExt, Full};
use hyper::{
    Method, Request, Response, StatusCode, Version,
    body::{Body, Buf, Bytes},
    header::{self, HeaderMap, HeaderValue},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::{Arc, LazyLock};
use tokio::time;
use uuid::Uuid;

const INDEX_TEMPLATE: &str = include_str!("../assets/index.html");
const INDEX_BUILD_PLACEHOLDER: &str = "__RRX_COCKPIT_BUILD_ID__";
/// The page names the build that served it, so its API requests and its
/// WebSocket subprotocol carry that build's identifier.
static INDEX: LazyLock<Bytes> =
    LazyLock::new(|| Bytes::from(INDEX_TEMPLATE.replace(INDEX_BUILD_PLACEHOLDER, BUILD_ID)));
const JAVASCRIPT: &str = "text/javascript; charset=utf-8";
const STYLESHEET: &str = "text/css; charset=utf-8";
/// The closed list of static assets: path, type and embedded bytes. Any other
/// path under `/assets/` is not found.
pub(super) const ASSETS: [(&str, &str, &[u8]); 5] = [
    (
        "/assets/cockpit.js",
        JAVASCRIPT,
        include_bytes!("../assets/cockpit.js"),
    ),
    (
        "/assets/cockpit.css",
        STYLESHEET,
        include_bytes!("../assets/cockpit.css"),
    ),
    (
        "/assets/vendor/xterm-5.5.0/xterm.js",
        JAVASCRIPT,
        include_bytes!("../assets/vendor/xterm-5.5.0/xterm.js"),
    ),
    (
        "/assets/vendor/xterm-5.5.0/xterm.css",
        STYLESHEET,
        include_bytes!("../assets/vendor/xterm-5.5.0/xterm.css"),
    ),
    (
        "/assets/vendor/xterm-5.5.0/LICENSE",
        "text/plain; charset=utf-8",
        include_bytes!("../assets/vendor/xterm-5.5.0/LICENSE"),
    ),
];
pub(super) const HOST_REFUSED: &[u8] = b"Misdirected request\n";
const JSON: &str = "application/json";
const X_BUILD: &str = "x-rrx-build";
pub(super) const CSP: &str = "default-src 'self'; connect-src 'self'; script-src 'self'; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

pub(super) type Reply = Response<Full<Bytes>>;

pub(super) fn response(status: StatusCode, content_type: &'static str, bytes: Bytes) -> Reply {
    let mut reply = Response::new(Full::new(bytes));
    *reply.status_mut() = status;
    let headers = reply.headers_mut();
    for (name, value) in [
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("content-security-policy", CSP),
        ("content-type", content_type),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if status != StatusCode::MISDIRECTED_REQUEST {
        headers.insert(X_BUILD, HeaderValue::from_static(BUILD_ID));
    }
    reply
}

fn json(status: StatusCode, value: &impl Serialize) -> Reply {
    match serde_json::to_vec(value) {
        Ok(bytes) => response(status, JSON, bytes.into()),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "unavailable"),
    }
}

pub(super) fn error(status: StatusCode, code: &'static str) -> Reply {
    response(status, JSON, format!(r#"{{"error":"{code}"}}"#).into())
}

fn refusal_status(reason: Refusal) -> StatusCode {
    match reason {
        Refusal::Unauthorized => StatusCode::UNAUTHORIZED,
        Refusal::TargetStale => StatusCode::CONFLICT,
        Refusal::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        Refusal::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    }
}

fn refusal(reason: Refusal) -> Reply {
    json(
        refusal_status(reason),
        &serde_json::json!({ "error": reason }),
    )
}

fn method(allowed: &'static str) -> Reply {
    let mut reply = error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
    reply
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allowed));
    reply
}

/// A static asset of the closed list. Assets need no token; the reply closes
/// its connection like every reply to a request without one.
fn asset(verb: &Method, path: &str) -> Reply {
    let Some(&(_, content_type, bytes)) = ASSETS.iter().find(|(name, _, _)| *name == path) else {
        return error(StatusCode::NOT_FOUND, "not_found");
    };
    if *verb != Method::GET {
        return method("GET");
    }
    response(StatusCode::OK, content_type, Bytes::from_static(bytes))
}

fn closing(mut reply: Reply) -> Reply {
    reply
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    reply
}

pub(super) fn unique<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Overview {
    cursor: Option<OverviewCursor>,
    focus_project: Option<ProjectId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Focus {
    target_token: TargetToken,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Clone, Copy)]
enum Api {
    Session,
    End,
    Overview,
    Discover,
    Focus,
}

pub(super) async fn handle<B>(
    server: &Arc<Server>,
    request: Request<B>,
    budget: &Arc<ConnectionBudget>,
) -> Reply
where
    B: Body + Unpin,
{
    let (reply, keep_alive) = route(server, request, budget).await;
    // Only a request with a valid view token keeps its connection. Any other
    // response ends the connection, so it cannot hold a pre-authentication
    // slot or reuse an authenticated connection without a token.
    if keep_alive || reply.status() == StatusCode::SWITCHING_PROTOCOLS {
        reply
    } else {
        closing(reply)
    }
}

/// The reply and whether it answered a request with a valid view token.
async fn route<B>(
    server: &Arc<Server>,
    mut request: Request<B>,
    budget: &Arc<ConnectionBudget>,
) -> (Reply, bool)
where
    B: Body + Unpin,
{
    let headers = request.headers();
    if unique(headers, "host") != Some(server.host.as_str()) {
        let reply = response(
            StatusCode::MISDIRECTED_REQUEST,
            "text/plain; charset=utf-8",
            Bytes::from_static(HOST_REFUSED),
        );
        return (reply, false);
    }
    // A browser sends origin-form and HTTP/1.1. Reject proxy/authority-form
    // requests and avoid the HTTP/1.0 interpretation of connection headers.
    if request.version() != Version::HTTP_11
        || request.uri().scheme().is_some()
        || request.uri().authority().is_some()
    {
        return (error(StatusCode::BAD_REQUEST, "invalid_request"), false);
    }
    let same_origin = unique(headers, "origin") == Some(server.origin.as_str());
    if same_origin {
        budget.show_origin();
    }

    let api = match request.uri().path() {
        "/" if request.method() == Method::GET => {
            let reply = response(
                StatusCode::OK,
                "text/html; charset=utf-8",
                Bytes::clone(&INDEX),
            );
            return (reply, false);
        }
        "/" => return (method("GET"), false),
        path if path.starts_with("/assets/") => return (asset(request.method(), path), false),
        "/api/session" => Api::Session,
        "/api/session/end" => Api::End,
        "/api/overview" => Api::Overview,
        "/api/ghostty/discover" => Api::Discover,
        "/api/ghostty/focus" => Api::Focus,
        "/ws/pane" => {
            if request.method() != Method::GET {
                return (method("GET"), false);
            }
            if !same_origin {
                return (error(StatusCode::FORBIDDEN, "origin_refused"), false);
            }
            // A browser opens each WebSocket on a new connection. A view
            // authenticates within the pre-authentication budget.
            if budget.was_authenticated() {
                return (error(StatusCode::BAD_REQUEST, "invalid_upgrade"), false);
            }
            return (ws::upgrade(server, &mut request, budget), false);
        }
        _ => return (error(StatusCode::NOT_FOUND, "not_found"), false),
    };
    if request.method() != Method::POST {
        return (method("POST"), false);
    }
    if !same_origin
        || (headers.contains_key("sec-fetch-site")
            && unique(headers, "sec-fetch-site") != Some("same-origin"))
    {
        return (error(StatusCode::FORBIDDEN, "origin_refused"), false);
    }
    if unique(headers, "content-type") != Some(JSON) {
        let reply = error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required");
        return (reply, false);
    }
    if unique(headers, X_BUILD) != Some(BUILD_ID) {
        return (error(StatusCode::CONFLICT, "reload_required"), false);
    }
    if headers.contains_key(header::EXPECT) {
        let reply = error(StatusCode::EXPECTATION_FAILED, "invalid_request");
        return (reply, false);
    }
    if request.body().size_hint().lower() > COCKPIT_API_BODY_BYTES as u64 {
        return (error(StatusCode::PAYLOAD_TOO_LARGE, "too_large"), false);
    }

    let session = if matches!(api, Api::Session) {
        None
    } else {
        let token =
            unique(headers, "authorization").and_then(|value| value.strip_prefix("Bearer "));
        // Leaving the slot is the admission: a request refused by its
        // deadline or eviction does not extend the session.
        token.and_then(|token| {
            server
                .state
                .authenticate_admitted(token, || budget.authenticated())
                .ok()
        })
    };
    let bytes = match time::timeout(COCKPIT_HEADER_TIMEOUT, read_body(request.into_body())).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(status)) => {
            let code = if status == StatusCode::PAYLOAD_TOO_LARGE {
                "too_large"
            } else {
                "invalid_request"
            };
            return (error(status, code), false);
        }
        Err(_) => return (error(StatusCode::REQUEST_TIMEOUT, "body_timeout"), false),
    };
    if !matches!(api, Api::Session) && !session.is_some_and(|id| server.state.session_live(id)) {
        return (refusal(Refusal::Unauthorized), false);
    }
    let reply = match execute(server, api, session, &bytes).await {
        Ok(reply) => reply,
        Err(reply) => *reply,
    };
    let keep_alive = session.is_some_and(|id| server.state.session_live(id));
    (reply, keep_alive)
}

async fn read_body<B: Body + Unpin>(mut body: B) -> Result<Vec<u8>, StatusCode> {
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let mut data = frame
            .map_err(|_| StatusCode::BAD_REQUEST)?
            .into_data()
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let len = data.remaining();
        if len > COCKPIT_API_BODY_BYTES - bytes.len() {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        while data.has_remaining() {
            let chunk = data.chunk();
            let count = chunk.len();
            bytes.extend_from_slice(chunk);
            data.advance(count);
        }
    }
    Ok(bytes)
}

/// Decode a JSON object. Serde also accepts a struct or a tagged enum as an
/// array, which the browser contract does not allow.
pub(super) fn object<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let first = bytes
        .iter()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'));
    if first != Some(&b'{') {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Box<Reply>> {
    object(bytes).ok_or_else(|| Box::new(error(StatusCode::BAD_REQUEST, "invalid_request")))
}

async fn execute(
    server: &Server,
    api: Api,
    session: Option<Uuid>,
    bytes: &[u8],
) -> Result<Reply, Box<Reply>> {
    let reply = match api {
        Api::Session => {
            let Launch { code } = parse(bytes)?;
            match server.state.exchange(&code) {
                Ok(exchange) => json(StatusCode::OK, &exchange),
                Err(reason) => refusal(reason),
            }
        }
        Api::End => {
            let Empty {} = parse(bytes)?;
            let results = server
                .state
                .end_session(session.expect("authenticated route"))
                .await;
            json(
                StatusCode::OK,
                &serde_json::json!({ "deliveries": results }),
            )
        }
        Api::Overview => {
            let Overview {
                cursor,
                focus_project,
            } = parse(bytes)?;
            // The terminal rows are built in the sweep from the snapshot of
            // this page, so an association from an older projection epoch
            // shows none of its values.
            let tmux = server.state.tmux.clone().filter(|_| cursor.is_none());
            let state = Arc::clone(&server.state);
            let page = server
                .overview
                .page_with_terminals(
                    cursor,
                    focus_project,
                    Box::new(move |current: &crate::cockpit::assoc::Current| {
                        tmux.map_or_else(Vec::new, |adapter| {
                            let bindings = state.bindings.snapshot();
                            adapter.overview_with_bindings(
                                current,
                                Some((&bindings, &state.candidates)),
                            )
                        })
                    }),
                )
                .await;
            if !session.is_some_and(|id| server.state.session_live(id)) {
                return Ok(refusal(Refusal::Unauthorized));
            }
            match page {
                Ok(bytes) => response(StatusCode::OK, JSON, bytes.into()),
                Err(_) => refusal(Refusal::Unavailable),
            }
        }
        Api::Discover => {
            let Empty {} = parse(bytes)?;
            let session = session.expect("authenticated route");
            if let Err(reason) = server.state.permit_ghostty_request(session) {
                return Ok(refusal(reason));
            }
            let state = Arc::clone(&server.state);
            let result = tokio::task::spawn_blocking(move || {
                if !state.session_live(session) {
                    return Err(Refusal::Unauthorized.into());
                }
                state.backend.ghostty_discover(session)
            })
            .await;
            // A session revoked while the backend ran receives no terminal data.
            if !server.state.session_live(session) {
                return Ok(refusal(Refusal::Unauthorized));
            }
            match result {
                Ok(Ok(mut discovery)) => {
                    discovery
                        .associate(
                            &server.overview,
                            &server.state.bindings,
                            &server.state.candidates,
                        )
                        .await;
                    if !server.state.session_live(session) {
                        return Ok(refusal(Refusal::Unauthorized));
                    }
                    json(StatusCode::OK, &discovery)
                }
                Ok(Err(mut failure)) => {
                    failure.show_stale_bindings(&server.state.bindings);
                    json(refusal_status(failure.error), &failure)
                }
                Err(_) => refusal(Refusal::Unavailable),
            }
        }
        Api::Focus => {
            let Focus { target_token } = parse(bytes)?;
            let session = session.expect("authenticated route");
            if let Err(reason) = server.state.permit_ghostty_request(session) {
                return Ok(refusal(reason));
            }
            let state = Arc::clone(&server.state);
            let result = tokio::task::spawn_blocking(move || {
                if !state.session_live(session) {
                    return Err(Refusal::Unauthorized);
                }
                state
                    .backend
                    .ghostty_focus(session, target_token, &|| state.session_live(session))
            })
            .await;
            if !server.state.session_live(session) {
                return Ok(refusal(Refusal::Unauthorized));
            }
            match result {
                Ok(Ok(())) => json(StatusCode::OK, &serde_json::json!({ "state": "focused" })),
                Ok(Err(reason)) => refusal(reason),
                Err(_) => refusal(Refusal::Unavailable),
            }
        }
    };
    Ok(reply)
}
