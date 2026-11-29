//! Browser assets and the browser boundary: asset serving, T-RENDER and
//! T-PRIVATE-BROWSER.
use super::*;
use sha2::{Digest, Sha256};

/// SHA-256 of `package/lib/xterm.js` and `package/css/xterm.css` of the npm
/// package `@xterm/xterm` 5.5.0.
const XTERM_JS_SHA256: &str = "1f991ac3b4b283ebf96e60ae23a00a52765dd3a2e46fa6fdda9f1aab032f7495";
const XTERM_CSS_SHA256: &str = "ba8e6985669488981ccf40c0cefe3aba80722cb6c92de7ad628b0bd717faf2b6";
const XTERM_JS: &str = "/assets/vendor/xterm-5.5.0/xterm.js";
const XTERM_CSS: &str = "/assets/vendor/xterm-5.5.0/xterm.css";
const APP_JS: &str = "/assets/cockpit.js";

/// The assets the page may load, each with the only type it may have,
/// written independently of the served list.
const APPROVED_ASSETS: [(&str, &str); 5] = [
    (APP_JS, "text/javascript; charset=utf-8"),
    ("/assets/cockpit.css", "text/css; charset=utf-8"),
    (XTERM_JS, "text/javascript; charset=utf-8"),
    (XTERM_CSS, "text/css; charset=utf-8"),
    (
        "/assets/vendor/xterm-5.5.0/LICENSE",
        "text/plain; charset=utf-8",
    ),
];

/// The fields of a delivery entry in `revoked`.
const DELIVERY_FIELDS: [&str; 4] = ["connection_id", "delivery_id", "outcome", "reason"];

/// The assets the page needs.
const REQUIRED_ASSETS: [&str; 4] = [APP_JS, "/assets/cockpit.css", XTERM_JS, XTERM_CSS];

/// Identifiers whose use would parse markup, run text as code, set an
/// attribute (and so an inline style or event handler), or keep data in
/// browser storage.
const FORBIDDEN_IDENTIFIERS: [&str; 15] = [
    "innerHTML",
    "outerHTML",
    "insertAdjacentHTML",
    "eval",
    "Function",
    "setAttribute",
    "srcdoc",
    "createContextualFragment",
    "DOMParser",
    "parseFromString",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "cookie",
    "importScripts",
];

fn get(path: &str) -> Request<Full<Bytes>> {
    Request::builder()
        .uri(path)
        .header(header::HOST, HOST)
        .body(Full::default())
        .unwrap()
}

fn authorized(path: &str, value: Value, token: &str) -> Request<Full<Bytes>> {
    let mut request = api(path, value);
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    request
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The bytes served at a path of the closed list.
fn served(path: &str) -> &'static [u8] {
    http::ASSETS
        .iter()
        .find(|(name, _, _)| *name == path)
        .map(|&(_, _, bytes)| bytes)
        .unwrap_or_else(|| panic!("{path} is not served"))
}

/// The served assets of the app itself, as text.
fn app_sources() -> Vec<(&'static str, &'static str)> {
    http::ASSETS
        .iter()
        .filter(|(path, _, _)| !path.starts_with("/assets/vendor/"))
        .map(|&(path, _, bytes)| (path, std::str::from_utf8(bytes).unwrap()))
        .collect()
}

fn identifiers(source: &str) -> impl Iterator<Item = &str> {
    source
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
        .filter(|word| !word.is_empty())
}

/// The text after each occurrence of `needle`, without leading whitespace.
fn after<'a>(source: &'a str, needle: &'a str) -> impl Iterator<Item = &'a str> {
    source
        .match_indices(needle)
        .map(move |(at, _)| source[at + needle.len()..].trim_start())
}

fn attribute_values<'a>(page: &'a str, prefix: &'a str) -> impl Iterator<Item = &'a str> {
    page.split(prefix)
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
}

/// Whether any tag has an `on…` (event handler) attribute.
fn has_event_attribute(page: &str) -> bool {
    page.split('<')
        .skip(1)
        .filter_map(|tag| tag.split('>').next())
        .any(|tag| {
            tag.split_ascii_whitespace().skip(1).any(|attribute| {
                let name = attribute.split('=').next().unwrap_or("");
                name.len() > 2
                    && name.starts_with("on")
                    && name.bytes().all(|b| b.is_ascii_lowercase())
            })
        })
}

// Asset mutations: serve any path under `/assets/` (by prefix or from a
// directory), give an asset another type, answer another method, keep the
// connection of an asset reply, or route assets before the Host check.
#[tokio::test]
async fn t_assets_closed_list_with_fixed_types_after_the_host_check() {
    let server = server(State::disabled());
    for (path, content_type, bytes) in http::ASSETS {
        let approved = APPROVED_ASSETS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|&(_, approved)| approved);
        assert_eq!(approved, Some(content_type), "{path} is not approved");
        let reply = dispatch(&server, get(path)).await;
        assert_eq!(reply.status(), StatusCode::OK, "{path}");
        let headers = reply.headers();
        assert_eq!(headers[header::CONTENT_TYPE], content_type);
        assert_eq!(headers[header::CONNECTION], "close");
        assert_eq!(headers["x-rrx-build"], BUILD_ID);
        for (name, value) in POLICY {
            assert_eq!(headers[name], value, "{path} {name}");
        }
        assert_eq!(body(reply).await.as_ref(), bytes);

        let mut request = get(path);
        *request.method_mut() = Method::POST;
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::METHOD_NOT_ALLOWED, "{path}");
        assert_eq!(reply.headers()[header::ALLOW], "GET");

        let mut request = get(path);
        request
            .headers_mut()
            .insert(header::HOST, "localhost:34567".parse().unwrap());
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::MISDIRECTED_REQUEST, "{path}");
        assert_eq!(body(reply).await.as_ref(), HOST_REFUSED);
    }
    for path in REQUIRED_ASSETS {
        served(path);
    }
    for path in [
        "/assets",
        "/assets/",
        "/assets/cockpit.js/",
        "/assets/cockpit.js.map",
        "/assets/COCKPIT.JS",
        "/assets/./cockpit.js",
        "/assets/index.html",
        "/assets/vendor/xterm-5.5.0/",
        "/assets/vendor/xterm-5.5.0/xterm.js.map",
        "/assets/vendor/xterm-5.5.0/../../cockpit.js",
        "/assets/%2e%2e/cockpit.js",
        "/index.html",
    ] {
        let reply = dispatch(&server, get(path)).await;
        assert_eq!(reply.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(reply.headers()[header::CONNECTION], "close");
    }
}

// T-RENDER mutations: serve the build placeholder, load a resource outside the
// closed list, or add an inline script, an inline style or an event attribute.
#[tokio::test]
async fn t_render_index_names_the_build_and_loads_only_listed_assets() {
    let server = server(State::disabled());
    let reply = dispatch(&server, get("/")).await;
    assert_eq!(reply.status(), StatusCode::OK);
    let page = String::from_utf8(body(reply).await.to_vec()).unwrap();
    let build = format!(r#"<meta name="rrx-build" content="{BUILD_ID}">"#);
    assert!(page.contains(&build));
    assert!(!page.contains("__RRX_COCKPIT_BUILD_ID__"));
    let lower = page.to_ascii_lowercase();
    for forbidden in [
        "<style",
        " style=",
        "javascript:",
        "<iframe",
        "<object",
        "<embed",
        "<base",
        "<form",
    ] {
        assert!(!lower.contains(forbidden), "{forbidden}");
    }
    assert!(!has_event_attribute(&lower));
    let scripts: Vec<&str> = lower.split("<script").skip(1).collect();
    assert!(!scripts.is_empty());
    for script in scripts {
        let (open, rest) = script.split_once('>').unwrap();
        assert!(open.contains(" src=\""), "an inline script");
        assert!(rest.starts_with("</script>"), "an inline script body");
    }
    let references: Vec<&str> = attribute_values(&page, "src=\"")
        .chain(attribute_values(&page, "href=\""))
        .collect();
    assert!(references.contains(&APP_JS));
    for reference in references {
        served(reference);
    }
}

// T-RENDER mutations: render a title with an HTML sink, pass a string to a
// timer, assign `textContent` without `visible`, let `visible` pass control
// characters, write to `document`, or keep the token in browser storage.
#[test]
fn t_render_app_assets_have_no_markup_or_code_sinks() {
    let sources = app_sources();
    for (path, source) in &sources {
        for word in identifiers(source) {
            assert!(!FORBIDDEN_IDENTIFIERS.contains(&word), "{path} uses {word}");
        }
        for needle in [
            "document.write",
            "javascript:",
            "@import",
            "url(",
            "expression(",
        ] {
            assert!(!source.contains(needle), "{path} contains {needle}");
        }
        for timer in ["setTimeout", "setInterval"] {
            for rest in after(source, timer) {
                let argument = rest.strip_prefix('(').map_or(rest, str::trim_start);
                assert!(
                    !argument.starts_with(['"', '\'', '`']),
                    "{path}: {timer} with a string"
                );
            }
        }
    }
    let script = sources
        .iter()
        .find(|(path, _)| *path == APP_JS)
        .map(|&(_, source)| source)
        .unwrap();
    // External text reaches the page only through `visible`.
    let assignments: Vec<&str> = after(script, "textContent").collect();
    assert!(!assignments.is_empty());
    for rest in assignments {
        let value = rest
            .strip_prefix('=')
            .map(str::trim_start)
            .expect("textContent is only assigned");
        assert!(value.starts_with("visible("), "textContent = {value:.40}");
    }
    // `visible` escapes the C0, DEL and C1 range.
    let control = r"const CONTROL = /[\u0000-\u001f\u007f-\u009f]/g;";
    assert!(script.contains(control));
}

// Vendored asset mutations: change a byte of the vendored xterm.js or
// xterm.css, or serve another file at a vendored path.
#[test]
fn t_render_vendored_xterm_matches_the_recorded_digests() {
    let js = include_bytes!("../../assets/vendor/xterm-5.5.0/xterm.js");
    let css = include_bytes!("../../assets/vendor/xterm-5.5.0/xterm.css");
    assert_eq!(sha256(js), XTERM_JS_SHA256);
    assert_eq!(sha256(css), XTERM_CSS_SHA256);
    assert_eq!(sha256(served(XTERM_JS)), XTERM_JS_SHA256);
    assert_eq!(sha256(served(XTERM_CSS)), XTERM_CSS_SHA256);
}

// T-PRIVATE-BROWSER mutations: echo the view token or the launch code in an
// overview page (for example its cursor), an error body or a Ghostty reply,
// or return the launch code with the token.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t_private_browser_http_credentials_only_in_their_carrying_messages() {
    let (overview, start) = OverviewClient::channel();
    // A state directory that does not exist: discovery reports `rrxd_absent`.
    let absent = format!("rrx-cockpit-absent-{}", Uuid::new_v4());
    let sweep = start(std::env::temp_dir().join(absent));
    let server = Arc::new(Server {
        host: HOST.into(),
        origin: ORIGIN.into(),
        state: State::disabled(),
        overview,
    });
    let code = server.state.issue(true).unwrap().code;
    let reply = dispatch(&server, api("/api/session", json!({ "code": code }))).await;
    assert_eq!(reply.status(), StatusCode::OK);
    let exchange = body(reply).await;
    let session: Value = serde_json::from_slice(&exchange).unwrap();
    let token = session["token"].as_str().unwrap().to_owned();
    let exchange = String::from_utf8_lossy(&exchange);
    assert!(exchange.contains(&token));
    assert!(!exchange.contains(&code));

    let mut replies = Vec::new();
    let mut page = Value::Null;
    for _ in 0..200 {
        let request = authorized("/api/overview", json!({ "cursor": token }), &token);
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::OK);
        let bytes = body(reply).await;
        page = serde_json::from_slice(&bytes).unwrap();
        replies.push(bytes);
        if page["banner"] == "rrxd_absent" {
            break;
        }
        time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(page["banner"], "rrxd_absent");
    let fields = page.as_object().unwrap();
    assert!(
        fields
            .keys()
            .all(|key| ["banner", "items", "next"].contains(&key.as_str()))
    );

    let focus_target = "ab".repeat(32);
    for request in [
        authorized("/api/overview", json!({ "extra": code }), &token),
        authorized("/api/overview", json!({}), &code),
        authorized("/api/ghostty/discover", json!({}), &token),
        authorized(
            "/api/ghostty/focus",
            json!({ "target_token": focus_target }),
            &token,
        ),
        authorized(
            "/api/ghostty/focus",
            json!({ "target_token": token }),
            &token,
        ),
        authorized("/api/control", json!({ "token": token }), &token),
        api("/api/session", json!({ "code": code })),
        api("/api/session", json!({ "code": token })),
    ] {
        let reply = dispatch(&server, request).await;
        assert!(!reply.status().is_success(), "{}", reply.status());
        replies.push(body(reply).await);
    }
    let reply = dispatch(&server, authorized("/api/session/end", json!({}), &token)).await;
    assert_eq!(reply.status(), StatusCode::OK);
    replies.push(body(reply).await);
    let reply = dispatch(&server, authorized("/api/overview", json!({}), &token)).await;
    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
    replies.push(body(reply).await);
    sweep.abort();

    for reply in &replies {
        let text = String::from_utf8_lossy(reply);
        assert!(!text.contains(&token), "{text:.200}");
        assert!(!text.contains(&code), "{text:.200}");
    }
}

/// Read messages up to the next one of this type, keeping the text of each.
async fn until(client: &mut Memory, seen: &mut Vec<String>, kind: &str) -> Value {
    loop {
        let Message::Text(text) = next_ws(client).await else {
            panic!("the connection ended before {kind}");
        };
        seen.push(text.as_str().to_owned());
        let value: Value = serde_json::from_str(text.as_str()).unwrap();
        if value["type"] == kind {
            return value;
        }
    }
}

/// The fields each server message may carry.
fn allowed_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "ready" => &["connection_id", "type"],
        "frame" => &[
            "alternate_on",
            "cells",
            "cursor",
            "frame_id",
            "height",
            "mode_on",
            "target_token",
            "type",
            "width",
        ],
        "grant" => &["grant_id", "type"],
        "refused" => &["delivery_id", "reason", "type"],
        "delivery" => &["connection_id", "delivery_id", "outcome", "reason", "type"],
        "revoked" => &["deliveries", "reason", "type"],
        other => panic!("unexpected message type {other}"),
    }
}

// T-PRIVATE-BROWSER mutations: echo the view token in `ready` or a refusal,
// add a field to a frame (for example a serialised pane identity), or carry
// a credential in a delivery report, `revoked` or the delivery ring.
#[tokio::test]
async fn t_private_browser_websocket_messages_carry_no_credentials() {
    let (state, fake, mut spawned) = fixture();
    let code = state.issue(true).unwrap().code;
    let token = state.exchange(&code).unwrap().token;
    let (mut client, worker) = memory_handler(&state, fake.target).await;
    send_ws_json(&mut client, json!({ "type": "auth", "token": token })).await;
    let mut seen = Vec::new();
    until(&mut client, &mut seen, "ready").await;
    let frame = until(&mut client, &mut seen, "frame").await;
    let request = json!({ "type": "grant_request", "target_token": fake.target });
    send_ws_json(&mut client, request).await;
    let grant = until(&mut client, &mut seen, "grant").await;
    send_ws_json(&mut client, json!({ "type": "input", "token": token })).await;
    until(&mut client, &mut seen, "refused").await;
    send_input(&mut client, &grant, &frame).await;
    spawned
        .recv()
        .await
        .unwrap()
        .finish(Outcome::AcceptedByTmux);
    until(&mut client, &mut seen, "delivery").await;
    send_ws_json(&mut client, json!({ "type": "revoke" })).await;
    let revoked = until(&mut client, &mut seen, "revoked").await;
    while let Message::Text(text) = next_ws(&mut client).await {
        seen.push(text.as_str().to_owned());
    }
    drop(client);
    worker.await.unwrap();

    let ring = state.ring_fixture();
    for text in seen.iter().chain([&ring]) {
        assert!(!text.contains(&token), "{text:.200}");
        assert!(!text.contains(&code), "{text:.200}");
    }
    for text in &seen {
        let message: Value = serde_json::from_str(text).unwrap();
        let allowed = allowed_fields(message["type"].as_str().unwrap());
        let fields = message.as_object().unwrap();
        assert!(
            fields.keys().all(|key| allowed.contains(&key.as_str())),
            "{text:.200}"
        );
    }
    for entry in revoked["deliveries"].as_array().unwrap() {
        let fields = entry.as_object().unwrap();
        assert!(
            fields
                .keys()
                .all(|key| DELIVERY_FIELDS.contains(&key.as_str()))
        );
    }
}
