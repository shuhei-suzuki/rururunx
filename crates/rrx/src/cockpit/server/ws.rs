use super::{
    BUILD_ID, Refusal, Server, State, TargetToken,
    authority::{ConnectionEvents, DeliveryResult, Frame, Input, Invalidation, Record, View},
    http::{self, Reply, unique},
    limits::*,
    listener::ConnectionBudget,
};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use hyper::{
    Request, StatusCode,
    header::{self, HeaderValue},
};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use std::{future, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, watch},
    time::{self, Instant},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Error, Message,
        handshake::derive_accept_key,
        protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode},
    },
};
use uuid::Uuid;

pub(super) fn subprotocol() -> String {
    format!("rrx-cockpit.{BUILD_ID}")
}

pub(super) fn upgrade<B>(
    server: &Arc<Server>,
    request: &mut Request<B>,
    budget: &Arc<ConnectionBudget>,
) -> Reply {
    let headers = request.headers();
    let protocol = subprotocol();
    if unique(headers, "sec-websocket-protocol") != Some(protocol.as_str()) {
        return http::error(StatusCode::CONFLICT, "reload_required");
    }
    let key = unique(headers, "sec-websocket-key").filter(|key| {
        key.len() == 24
            && key.ends_with("==")
            && key.as_bytes()[..22]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(b))
    });
    let upgrade_requested = unique(headers, "connection").is_some_and(|value| {
        value
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    });
    if !upgrade_requested
        || !unique(headers, "upgrade").is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
        || unique(headers, "sec-websocket-version") != Some("13")
        || headers.contains_key(header::TRANSFER_ENCODING)
        || headers.contains_key(header::EXPECT)
        || (headers.contains_key(header::CONTENT_LENGTH)
            && unique(headers, "content-length") != Some("0"))
    {
        return http::error(StatusCode::BAD_REQUEST, "invalid_upgrade");
    }
    let Some(key) = key else {
        return http::error(StatusCode::BAD_REQUEST, "invalid_upgrade");
    };
    let accept = derive_accept_key(key.as_bytes());
    // Only the opaque target token is read from the URL. The view credential
    // is accepted exclusively in the first WebSocket message.
    let mut targets = request
        .uri()
        .query()
        .into_iter()
        .flat_map(|query| query.split('&'))
        .filter_map(|pair| pair.strip_prefix("target_token="));
    let target = targets
        .next()
        .and_then(|value| value.parse::<TargetToken>().ok())
        .filter(|_| targets.next().is_none());
    let upgraded = hyper::upgrade::on(request);
    let server = server.clone();
    let budget = budget.clone();
    tokio::spawn(async move {
        let upgraded = tokio::select! {
            biased;
            upgraded = time::timeout(COCKPIT_HEADER_TIMEOUT, upgraded) => upgraded,
            () = budget.ended() => return,
        };
        if let Ok(Ok(stream)) = upgraded {
            let ws = WebSocketStream::from_raw_socket(
                TokioIo::new(stream),
                Role::Server,
                Some(config()),
            )
            .await;
            run(ws, &server.state, &budget, target).await;
        }
    });
    let mut reply = http::response(
        StatusCode::SWITCHING_PROTOCOLS,
        "application/octet-stream",
        Default::default(),
    );
    let headers = reply.headers_mut();
    headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(
        "sec-websocket-accept",
        HeaderValue::from_str(&accept).expect("base64 key"),
    );
    headers.insert(
        "sec-websocket-protocol",
        HeaderValue::from_str(&protocol).expect("ASCII subprotocol"),
    );
    reply
}

pub(super) fn config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(COCKPIT_WS_MESSAGE_BYTES))
        .max_frame_size(Some(COCKPIT_WS_MESSAGE_BYTES))
        .write_buffer_size(0)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum AuthMessage {
    Auth { token: String },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ClientMessage {
    GrantRequest {
        target_token: TargetToken,
    },
    Input {
        grant_id: Uuid,
        delivery_id: u64,
        seen_frame_id: u64,
        bytes: Vec<u8>,
    },
    // A struct variant, so that unknown fields are refused.
    Revoke {},
    Visibility {
        hidden: bool,
    },
}

fn client_message(text: &str) -> Option<ClientMessage> {
    http::object(text.as_bytes())
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ServerMessage {
    Ready {
        connection_id: Uuid,
    },
    Grant {
        grant_id: Uuid,
    },
    Refused {
        reason: Refusal,
        delivery_id: Option<u64>,
    },
    Delivery(DeliveryResult),
    Frame(Frame),
    Revoked {
        reason: Refusal,
        deliveries: Vec<DeliveryResult>,
    },
}

enum Event {
    Message(ServerMessage),
    Delivery(Arc<Record>),
    Oversize,
}

fn message(value: &ServerMessage) -> Message {
    Message::Text(
        serde_json::to_string(value)
            .expect("infallible WS response shape")
            .into(),
    )
}

fn close(code: CloseCode, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    }))
}

async fn send(
    sink: &mut (impl Sink<Message, Error = Error> + Unpin),
    message: Message,
) -> Result<(), ()> {
    time::timeout(COCKPIT_HEADER_TIMEOUT, sink.send(message))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}

/// Send before authentication. A write that the transport takes at once still
/// goes out, but the send never waits past the deadline counted from the
/// accept, or past an eviction.
async fn send_preauth(
    sink: &mut (impl Sink<Message, Error = Error> + Unpin),
    message: Message,
    budget: &ConnectionBudget,
) {
    tokio::select! {
        biased;
        _ = send(sink, message) => {}
        () = budget.ended() => {}
    }
}

/// Run one side of the transport and record the disconnect as soon as it
/// ends, while the handler still holds the transport.
async fn until_ended(side: impl future::Future<Output = ()>, state: &State, view: View) {
    side.await;
    state.disconnect(view);
}

pub(super) async fn run<S: AsyncRead + AsyncWrite + Unpin>(
    mut ws: WebSocketStream<S>,
    state: &Arc<State>,
    budget: &ConnectionBudget,
    target: Option<TargetToken>,
) {
    let auth = tokio::select! {
        biased;
        auth = time::timeout(WS_AUTH_TIMEOUT, ws.next()) => auth,
        // Evicted, or past the deadline counted from the TCP accept.
        () = budget.ended() => return,
    };
    let session = match auth {
        Ok(Some(Ok(Message::Text(text)))) => http::object::<AuthMessage>(text.as_str().as_bytes())
            .and_then(|auth| match auth {
                AuthMessage::Auth { token } => state
                    .authenticate_admitted(&token, || budget.authenticated())
                    .ok(),
            }),
        Ok(Some(Err(Error::Capacity(_)))) => {
            let oversize = close(CloseCode::Size, "message_too_large");
            send_preauth(&mut ws, oversize, budget).await;
            return;
        }
        _ => None,
    };
    // Fails at or past the deadline even when the message won the race
    // against the deadline timer.
    let Some(session) = session else {
        send_preauth(&mut ws, close(CloseCode::Policy, "auth_required"), budget).await;
        return;
    };
    let opened = target.ok_or(Refusal::TargetStale).and_then(|token| {
        state
            .backend
            .resolve_pane(token)
            .and_then(|pane| state.open_view(session, token, pane))
    });
    let (view, events) = match opened {
        Ok(opened) => opened,
        Err(reason) => {
            let _ = send(
                &mut ws,
                message(&ServerMessage::Refused {
                    reason,
                    delivery_id: None,
                }),
            )
            .await;
            let _ = send(&mut ws, close(CloseCode::Policy, "view_unavailable")).await;
            return;
        }
    };
    // All three futures share the lifetime of the transport. A canceled write
    // exits this scope without trying to flush a partial WebSocket message.
    // The side that ends records the disconnect before the transport drops,
    // without the start gate: a start that has not passed its final check
    // refuses, and a started client stops and resolves `unknown`, also when
    // its outcome arrives as the peer sees the end.
    {
        let (mut sink, mut stream) = ws.split();
        let (reply, receive) = mpsc::channel(COCKPIT_INPUT_FRAMES_PER_SECOND);
        let (visibility, hidden) = watch::channel(false);
        let writer = write_loop(&mut sink, state, view, events, receive);
        let reader = read_loop(&mut stream, state, view, reply, visibility);
        tokio::select! {
            biased;
            () = until_ended(writer, state, view) => {}
            () = until_ended(reader, state, view) => {}
            () = capture_loop(state, view, hidden) => {}
        }
    }
    state.close_view(view).await;
}

async fn read_loop(
    stream: &mut (impl Stream<Item = Result<Message, Error>> + Unpin),
    state: &Arc<State>,
    view: View,
    reply: mpsc::Sender<Event>,
    visibility: watch::Sender<bool>,
) {
    while let Some(result) = stream.next().await {
        let event = match result {
            Ok(Message::Text(text)) => match client_message(text.as_str()) {
                Some(ClientMessage::Visibility { hidden }) => {
                    visibility.send_replace(hidden);
                    continue;
                }
                Some(ClientMessage::Revoke {}) => {
                    state.invalidate_view(view, Refusal::Revoked).await;
                    // Keep observing the transport while the writer reports
                    // completion. An intervening disconnect still means unknown.
                    continue;
                }
                Some(ClientMessage::GrantRequest { target_token }) => {
                    let message = match state.grant(view, target_token) {
                        Ok(grant_id) => ServerMessage::Grant { grant_id },
                        Err(reason) => ServerMessage::Refused {
                            reason,
                            delivery_id: None,
                        },
                    };
                    Event::Message(message)
                }
                Some(ClientMessage::Input {
                    grant_id,
                    delivery_id,
                    seen_frame_id,
                    bytes,
                }) => {
                    let input = Input {
                        grant_id,
                        delivery_id,
                        seen_frame_id,
                        bytes,
                    };
                    match state.commit(view, &input) {
                        Ok(record) => {
                            let state = state.clone();
                            let pending = record.clone();
                            tokio::spawn(async move { state.deliver(view, pending, input).await });
                            Event::Delivery(record)
                        }
                        Err(reason) => Event::Message(ServerMessage::Refused {
                            reason,
                            delivery_id: Some(delivery_id),
                        }),
                    }
                }
                None => Event::Message(ServerMessage::Refused {
                    reason: Refusal::InvalidInput,
                    delivery_id: None,
                }),
            },
            Ok(Message::Ping(_) | Message::Pong(_)) => continue,
            Err(Error::Capacity(_)) => {
                let _ = reply.send(Event::Oversize).await;
                future::pending::<()>().await;
                return;
            }
            _ => return,
        };
        if reply.try_send(event).is_err() {
            // A peer that stops reading its replies cannot hold a transport
            // between the bounded reply queue and the writer.
            return;
        }
    }
}

async fn capture_loop(state: &State, view: View, hidden: watch::Receiver<bool>) {
    loop {
        let start = Instant::now();
        let capture = time::timeout(TMUX_COMMAND_TIMEOUT, state.backend.capture(view.pane)).await;
        let outcome = match capture {
            Ok(Ok(capture)) => state.offer(view, capture, start),
            Ok(Err(reason)) => Err(reason),
            Err(_) => Err(Refusal::TargetStale),
        };
        if let Err(reason) = outcome {
            state.invalidate_view(view, reason).await;
            // Let the writer report the typed state or abort a partial write.
            future::pending::<()>().await;
        }
        let interval = if *hidden.borrow() {
            COCKPIT_VIEW_HIDDEN_INTERVAL
        } else {
            COCKPIT_VIEW_INTERVAL
        };
        time::sleep_until(start + interval).await;
    }
}

async fn invalidated(signal: &mut watch::Receiver<Option<Invalidation>>) -> Invalidation {
    let value = signal
        .wait_for(Option::is_some)
        .await
        .expect("view is stored until transport ends");
    value.as_ref().expect("invalidation signaled").clone()
}

async fn write_loop(
    sink: &mut (impl Sink<Message, Error = Error> + Unpin),
    state: &Arc<State>,
    view: View,
    events: ConnectionEvents,
    mut replies: mpsc::Receiver<Event>,
) {
    let ConnectionEvents {
        invalidated: mut signal,
        frames,
    } = events;
    if send(
        sink,
        message(&ServerMessage::Ready {
            connection_id: view.id,
        }),
    )
    .await
    .is_err()
    {
        return;
    }
    let invalidation = loop {
        if let Some((frame, mut mark)) = state.begin_frame(view) {
            #[cfg(test)]
            state.frame_marked_fixture().await;
            let outbound = message(&ServerMessage::Frame(frame));
            // Drop the write future and the entire transport if it may have
            // written any part of the now invalidated message.
            let result = tokio::select! {
                biased;
                _ = invalidated(&mut signal) => return,
                result = send(sink, outbound) => result,
            };
            if result.is_err() {
                return;
            }
            // The frame moved into the serializable message. Keep its ID and
            // capture time for subsequent seen-frame checks.
            mark.delivered();
        }
        let event = tokio::select! {
            biased;
            invalidation = invalidated(&mut signal) => break invalidation,
            event = replies.recv() => event,
            _ = frames.notified() => continue,
        };
        match event {
            Some(Event::Message(reply)) => {
                if send(sink, message(&reply)).await.is_err() {
                    return;
                }
            }
            Some(Event::Delivery(record)) => {
                let result = tokio::select! {
                    biased;
                    result = record.result() => result,
                    invalidation = invalidated(&mut signal) => break invalidation,
                };
                if send(sink, message(&ServerMessage::Delivery(result)))
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Some(Event::Oversize) => {
                let _ = send(sink, close(CloseCode::Size, "message_too_large")).await;
                return;
            }
            None => return,
        }
    };
    let reason = invalidation.reason;
    let deliveries = invalidation.complete().await;
    let _ = send(
        sink,
        message(&ServerMessage::Revoked { reason, deliveries }),
    )
    .await;
    let _ = send(sink, close(CloseCode::Normal, "view_ended")).await;
}
