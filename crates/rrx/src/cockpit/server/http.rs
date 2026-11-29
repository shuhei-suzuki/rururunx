use super::{BUILD_ID, Refusal, Server, TargetToken, limits::*, listener::ConnectionBudget, ws};
use crate::{cockpit::projection::OverviewCursor, domain::ProjectId};
use http_body_util::{BodyExt, Full};
use hyper::{
    Method, Request, Response, StatusCode, Version,
    body::{Body, Buf, Bytes},
    header::{self, HeaderMap, HeaderValue},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::Arc;
use tokio::time;
use uuid::Uuid;

const INDEX: &[u8] = include_bytes!("../assets/index.html");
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
        (X_BUILD, BUILD_ID),
        ("content-type", content_type),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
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

fn refusal(reason: Refusal) -> Reply {
    let status = match reason {
        Refusal::Unauthorized => StatusCode::UNAUTHORIZED,
        Refusal::TargetStale => StatusCode::CONFLICT,
        Refusal::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    json(status, &serde_json::json!({ "error": reason }))
}

fn method(allowed: &'static str) -> Reply {
    let mut reply = error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
    reply
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allowed));
    reply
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
    mut request: Request<B>,
    budget: &Arc<ConnectionBudget>,
) -> Result<Reply, std::io::Error>
where
    B: Body + Unpin,
{
    let headers = request.headers();
    if unique(headers, "host") != Some(server.host.as_str()) {
        return Ok(response(
            StatusCode::MISDIRECTED_REQUEST,
            "text/plain; charset=utf-8",
            Bytes::from_static(HOST_REFUSED),
        ));
    }
    // A browser sends origin-form and HTTP/1.1. Reject proxy/authority-form
    // requests and avoid the HTTP/1.0 interpretation of connection headers.
    if request.version() != Version::HTTP_11
        || request.uri().scheme().is_some()
        || request.uri().authority().is_some()
    {
        return Ok(closing(error(StatusCode::BAD_REQUEST, "invalid_request")));
    }
    let same_origin = unique(headers, "origin") == Some(server.origin.as_str());

    let api = match request.uri().path() {
        "/" if request.method() == Method::GET => {
            return Ok(response(
                StatusCode::OK,
                "text/html; charset=utf-8",
                Bytes::from_static(INDEX),
            ));
        }
        "/" => return Ok(method("GET")),
        "/api/session" => Api::Session,
        "/api/session/end" => Api::End,
        "/api/overview" => Api::Overview,
        "/api/ghostty/discover" => Api::Discover,
        "/api/ghostty/focus" => Api::Focus,
        "/ws/pane" => {
            if request.method() != Method::GET {
                return Ok(method("GET"));
            }
            if !same_origin {
                return Ok(error(StatusCode::FORBIDDEN, "origin_refused"));
            }
            budget.unauthenticated()?;
            return Ok(ws::upgrade(server, &mut request, budget));
        }
        _ => return Ok(error(StatusCode::NOT_FOUND, "not_found")),
    };
    if request.method() != Method::POST {
        return Ok(method("POST"));
    }
    if !same_origin
        || (headers.contains_key("sec-fetch-site")
            && unique(headers, "sec-fetch-site") != Some("same-origin"))
    {
        return Ok(error(StatusCode::FORBIDDEN, "origin_refused"));
    }
    if unique(headers, "content-type") != Some(JSON) {
        return Ok(error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required"));
    }
    if unique(headers, X_BUILD) != Some(BUILD_ID) {
        return Ok(error(StatusCode::CONFLICT, "reload_required"));
    }
    if headers.contains_key(header::EXPECT) {
        return Ok(closing(error(
            StatusCode::EXPECTATION_FAILED,
            "invalid_request",
        )));
    }
    if request.body().size_hint().lower() > COCKPIT_API_BODY_BYTES as u64 {
        return Ok(closing(error(StatusCode::PAYLOAD_TOO_LARGE, "too_large")));
    }

    let session = if matches!(api, Api::Session) {
        budget.unauthenticated()?;
        None
    } else {
        let token =
            unique(headers, "authorization").and_then(|value| value.strip_prefix("Bearer "));
        match token.and_then(|token| server.state.authenticate(token).ok()) {
            Some(session) => {
                budget.authenticated();
                Some(session)
            }
            None => {
                budget.unauthenticated()?;
                None
            }
        }
    };
    let bytes = match time::timeout(COCKPIT_HEADER_TIMEOUT, read_body(request.into_body())).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(status)) => {
            let code = if status == StatusCode::PAYLOAD_TOO_LARGE {
                "too_large"
            } else {
                "invalid_request"
            };
            return Ok(closing(error(status, code)));
        }
        Err(_) => return Ok(closing(error(StatusCode::REQUEST_TIMEOUT, "body_timeout"))),
    };
    if !matches!(api, Api::Session) && !session.is_some_and(|id| server.state.session_live(id)) {
        return Ok(refusal(Refusal::Unauthorized));
    }
    Ok(match execute(server, api, session, &bytes).await {
        Ok(reply) => reply,
        Err(reply) => *reply,
    })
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

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Box<Reply>> {
    serde_json::from_slice(bytes)
        .map_err(|_| Box::new(error(StatusCode::BAD_REQUEST, "invalid_request")))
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
            let page = server.overview.page(cursor, focus_project).await;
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
            match server.state.backend.ghostty_discover() {
                Ok(()) => json(StatusCode::OK, &serde_json::json!({ "terminals": [] })),
                Err(reason) => refusal(reason),
            }
        }
        Api::Focus => {
            let Focus { target_token } = parse(bytes)?;
            match server.state.backend.ghostty_focus(target_token) {
                Ok(()) => json(StatusCode::OK, &serde_json::json!({ "state": "focused" })),
                Err(reason) => refusal(reason),
            }
        }
    };
    Ok(reply)
}
