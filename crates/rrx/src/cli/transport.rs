//! Finite dedicated Runtime control frames; never the native TaskTool endpoint.
use crate::execution::strict_json::{self, Limits};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{io::Write, path::PathBuf, time::Duration};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

// v16 adds terminal binding controls.
pub const PROTOCOL_VERSION: u32 = 16;
/// Protocols whose leftover descriptor (same canonical state, same strict
/// shape) an exclusive owner may replace. Never a live-discovery range.
pub const REPLACEABLE_PROTOCOLS: [u32; 16] =
    [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
pub const REQUEST_BYTES: usize = 1024 * 1024;
pub const RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// A service observation, not an executable Human/Driver capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceIdentity {
    pub state: PathBuf,
    pub instance: String,
    pub epoch: u64,
}
impl ServiceIdentity {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.state.is_absolute(), "control state must be absolute");
        ensure!(
            self.state.to_str().is_some_and(|s| s.len() <= 4096)
                && uuid::Uuid::parse_str(&self.instance).is_ok()
                && self.epoch > 0,
            "invalid control service identity"
        );
        Ok(())
    }
}

/// Sent from actual service composition before admitting a mutating request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub protocol: u32,
    pub identity: ServiceIdentity,
}
impl Hello {
    pub fn validate_for(&self, expected: &ServiceIdentity) -> Result<()> {
        self.identity.validate()?;
        expected.validate()?;
        ensure!(
            self.protocol == PROTOCOL_VERSION && self.identity == *expected,
            "control service identity changed"
        );
        Ok(())
    }
}

struct LimitedBytes {
    bytes: Vec<u8>,
    maximum: usize,
}
impl Write for LimitedBytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.maximum.saturating_sub(self.bytes.len()) {
            return Err(std::io::Error::other("control frame limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn limits(maximum: usize) -> Result<Limits> {
    ensure!(
        matches!(maximum, REQUEST_BYTES | RESPONSE_BYTES),
        "unsupported control frame budget"
    );
    Ok(Limits {
        frame_bytes: maximum,
        total_string_bytes: maximum,
        ..Limits::CEILINGS
    })
}

/// JSON serialization is capped while writing, before constructing a full buffer.
pub async fn send<T: Serialize>(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &T,
    maximum: usize,
) -> Result<()> {
    let profile = limits(maximum)?;
    let mut encoded = LimitedBytes {
        bytes: Vec::new(),
        maximum,
    };
    serde_json::to_writer(&mut encoded, value)
        .map_err(|_| anyhow::anyhow!("control encoding or frame limit"))?;
    // Also enforce decoded budgets on outgoing typed projections. They remain data.
    strict_json::decode(&encoded.bytes, profile)?;
    tokio::time::timeout(IO_TIMEOUT, async {
        stream.write_all(&encoded.bytes).await?;
        stream.write_all(b"\n").await?;
        stream.flush().await
    })
    .await
    .context("control write deadline")?
    .context("control write unavailable")?;
    Ok(())
}

/// Read only through a bounded buffered slice. No unbounded read_line/read_until.
pub async fn receive<T: DeserializeOwned>(
    stream: &mut (impl AsyncBufRead + Unpin),
    maximum: usize,
) -> Result<T> {
    receive_sized(stream, maximum, maximum)
        .await
        .map(|(value, _)| value)
}

/// Like receive, also reporting the frame bytes before the line delimiter.
pub(crate) async fn receive_sized<T: DeserializeOwned>(
    stream: &mut (impl AsyncBufRead + Unpin),
    profile_bytes: usize,
    maximum: usize,
) -> Result<(T, usize)> {
    receive_sized_with_timeout(stream, profile_bytes, maximum, IO_TIMEOUT).await
}

pub(crate) async fn receive_sized_with_timeout<T: DeserializeOwned>(
    stream: &mut (impl AsyncBufRead + Unpin),
    profile_bytes: usize,
    maximum: usize,
    timeout: Duration,
) -> Result<(T, usize)> {
    let profile = limits(profile_bytes)?;
    ensure!(
        maximum <= profile.frame_bytes,
        "control frame budget exceeds profile"
    );
    let bytes = tokio::time::timeout(timeout, async {
        let mut bytes = Vec::new();
        loop {
            let available = stream.fill_buf().await?;
            ensure!(
                !available.is_empty(),
                "control frame ended before delimiter"
            );
            let delimiter = available.iter().position(|b| *b == b'\n');
            let take = delimiter.unwrap_or(available.len());
            ensure!(
                take <= maximum.saturating_sub(bytes.len()),
                "control frame byte limit"
            );
            bytes.extend_from_slice(&available[..take]);
            stream.consume(take + usize::from(delimiter.is_some()));
            if delimiter.is_some() {
                return Ok::<_, anyhow::Error>(bytes);
            }
        }
    })
    .await
    .context("control read deadline")??;
    let value = strict_json::decode(&bytes, profile)?;
    let message = serde_json::from_value(value)
        .map_err(|_| anyhow::anyhow!("invalid control message shape"))?;
    Ok((message, bytes.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};

    // T-A-PROTO mutations: keep the old version, remove a replaceable
    // protocol, accept the old live descriptor, or skip the publisher lock.
    #[tokio::test]
    async fn t_a_proto_exact_discovery_and_replaceable_leftovers() {
        use crate::cli::endpoint::{ControlEndpoint, Discovery, discover, execution_root};
        use crate::execution::RuntimeOwner;
        use serde_json::Value;

        const COCKPIT_PROTOCOL: u32 = 16;
        assert_eq!(PROTOCOL_VERSION, COCKPIT_PROTOCOL);
        assert!((1..=PROTOCOL_VERSION).all(|protocol| REPLACEABLE_PROTOCOLS.contains(&protocol)));
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let state = owner.state_path();
        let path = execution_root(state).unwrap().join("control/endpoint.json");
        let endpoint = ControlEndpoint::bind(owner.clone()).unwrap();
        let current = std::fs::read(&path).unwrap();
        assert!(ControlEndpoint::bind(owner.clone()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), current);

        let mut old: Value = serde_json::from_slice(&current).unwrap();
        old["protocol"] = (COCKPIT_PROTOCOL - 1).into();
        let old = serde_json::to_vec(&old).unwrap();
        std::fs::write(&path, &old).unwrap();
        let Discovery::Invalid(error) = discover(state).await else {
            panic!("older live descriptor accepted");
        };
        assert!(format!("{error:#}").contains("control descriptor protocol unsupported"));
        assert_eq!(std::fs::read(&path).unwrap(), old);
        drop(endpoint);
        assert_eq!(std::fs::read(&path).unwrap(), old);

        let replacement = ControlEndpoint::bind(owner.clone()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["protocol"],
            COCKPIT_PROTOCOL
        );
        assert!(ControlEndpoint::bind(owner.clone()).is_err());
        drop(replacement);
    }

    // Protocol-16 mutations: rename a binding action, permit authority fields,
    // or derive the stored target key from the caller's JSON field order.
    #[tokio::test]
    async fn t_protocol16_terminal_binding_frames() {
        use crate::runtime::control::{ControlAction, ControlRequest};
        use serde_json::{Value, json};

        let project = uuid::Uuid::from_u128(1);
        let goal = uuid::Uuid::from_u128(2);
        let binding = uuid::Uuid::from_u128(3);
        let mut request = json!({
            "request_id": uuid::Uuid::from_u128(4),
            "instance": uuid::Uuid::from_u128(5).to_string(),
            "epoch": 6,
            "action": {
                "action": "terminal_binding_set",
                "project": project,
                "expected_project_version": 7,
                "goal": {"id": goal, "expected_version": 8},
                "issue": 9,
                "target": {"kind": "ghostty", "generation": {
                    "pid": 10, "start_time": [11, 12],
                    "executable_path": "/example", "version": "1.0"
                }, "terminal_id": "terminal-1"},
                "worktree": {
                    "common_dir": "/p/.git", "git_dir": "/p/.git", "worktree_root": "/p",
                    "root_dev": 13, "root_ino": 14, "base_root_commits": ["a".repeat(40)]
                },
                "expected": {"kind": "record", "id": binding, "version": 15}
            }
        });
        let source: ControlRequest = serde_json::from_value(request.clone()).unwrap();
        let ControlAction::TerminalBindingSet { target, .. } = source.action else {
            panic!("protocol 16 binding set");
        };
        let key = target.target_key().unwrap();
        let reordered: Value = serde_json::from_str(&key).unwrap();
        assert_eq!(request["action"]["target"], reordered);
        assert_eq!(
            serde_json::from_value::<crate::runtime::control::TerminalBindingTarget>(reordered)
                .unwrap()
                .target_key()
                .unwrap(),
            key
        );
        let actions = [
            request["action"].clone(),
            json!({
                "action": "terminal_binding_clear", "id": binding,
                "expected_version": 15, "expected_target_key": key,
                "project": project, "expected_project_version": 7,
                "goal": {"id": goal, "expected_version": 8}
            }),
            json!({
                "action": "terminal_binding_list", "project": project,
                "after": {"epoch": 6, "after": binding.to_string()}, "maximum": 1
            }),
        ];
        for action in actions {
            request["action"] = action;
            let source: ControlRequest = serde_json::from_value(request.clone()).unwrap();
            let (mut sender, receiver) = tokio::io::duplex(4096);
            send(&mut sender, &source, REQUEST_BYTES).await.unwrap();
            let decoded: ControlRequest = receive(&mut BufReader::new(receiver), REQUEST_BYTES)
                .await
                .unwrap();
            assert_eq!(serde_json::to_value(decoded).unwrap(), request);
            request["action"]["authority"] = json!("driver");
            assert!(serde_json::from_value::<ControlRequest>(request.clone()).is_err());
        }
    }

    /// Control framing rejects duplicate scope keys before typed maps can collapse them.
    #[tokio::test]
    async fn f_k4_control_duplicate_scope_keys() {
        use crate::runtime::control::{ControlAction, ControlRequest};
        let plan = serde_json::from_value(serde_json::json!({
            "definition":{"title":"goal","objective":"objective","criteria":[{"id":"verified","description":"pass","evaluator":{"kind":"required_tasks_verified"}}],"constraints":[],"non_goals":[],"source_refs":[]},
            "tasks":[{"key":"task","title":"task","acceptance_criteria":["pass"],"executor":"codex","reviewers":["claude"],"workflow":"STANDARD","risk":"R2"}],
            "dependencies":[],"execution":{"max_fix_rounds":2,"blocking_severity":"high","task_scopes":{"task":["src/**"]}}
        })).unwrap();
        let request = ControlRequest {
            request_id: uuid::Uuid::new_v4(),
            instance: uuid::Uuid::new_v4().to_string(),
            epoch: 1,
            action: ControlAction::CreateGoal {
                project: crate::domain::ProjectId::new(),
                expected_project: 1,
                plan,
            },
        };
        let raw = serde_json::to_string(&request).unwrap();
        for duplicate in [false, true] {
            let mut bytes = if duplicate {
                raw.replace(
                    "\"task_scopes\":{\"task\":[\"src/**\"]}",
                    "\"task_scopes\":{\"task\":[\"src/**\"],\"t\\u0061sk\":[\"tests/**\"]}",
                )
            } else {
                raw.clone()
            };
            bytes.push('\n');
            let (mut writer, reader) = tokio::io::duplex(8192);
            writer.write_all(bytes.as_bytes()).await.unwrap();
            let result =
                receive::<ControlRequest>(&mut BufReader::new(reader), REQUEST_BYTES).await;
            if duplicate {
                assert_eq!(result.unwrap_err().to_string(), "strict JSON: DuplicateKey");
            } else {
                assert!(result.is_ok());
            }
        }
    }

    #[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
    #[serde(deny_unknown_fields)]
    struct Request {
        value: String,
    }

    #[tokio::test]
    async fn raw_control_decoder_rejects_duplicates_shape_and_trailing_values() {
        for raw in [
            br#"{"value":"A","value":"B"}
"#
            .as_slice(),
            br#"{"value":"A","unknown":true}
"#
            .as_slice(),
            br#"{"value":"A"} {}
"#
            .as_slice(),
            br#"{"value":"A","v\u0061lue":"B"}
"#
            .as_slice(),
        ] {
            let (mut writer, reader) = tokio::io::duplex(1024);
            writer.write_all(raw).await.unwrap();
            let mut reader = BufReader::new(reader);
            assert!(
                receive::<Request>(&mut reader, REQUEST_BYTES)
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn frames_preserve_buffered_next_message_and_refuse_overflow_before_output() {
        let (mut writer, reader) = tokio::io::duplex(1024);
        let first = Request { value: "A".into() };
        let second = Request { value: "B".into() };
        send(&mut writer, &first, REQUEST_BYTES).await.unwrap();
        send(&mut writer, &second, REQUEST_BYTES).await.unwrap();
        let mut reader = BufReader::new(reader);
        assert_eq!(
            receive::<Request>(&mut reader, REQUEST_BYTES)
                .await
                .unwrap(),
            first
        );
        assert_eq!(
            receive::<Request>(&mut reader, REQUEST_BYTES)
                .await
                .unwrap(),
            second
        );
        let oversized = Request {
            value: "X".repeat(REQUEST_BYTES + 1),
        };
        assert!(send(&mut writer, &oversized, REQUEST_BYTES).await.is_err());
        // Outgoing overflow is discovered before any partial frame reaches the peer.
        drop(writer);
        let mut remaining = Vec::new();
        reader.read_to_end(&mut remaining).await.unwrap();
        assert!(
            remaining.is_empty(),
            "overflow emitted a partial control frame"
        );
    }

    // T-SWEEP mutation: ignore the response byte bound or undercount a frame.
    #[tokio::test]
    async fn sized_receive_enforces_and_counts_frame_bytes() {
        let (mut writer, reader) = tokio::io::duplex(1024);
        let raw = b"{ \"value\": \"A\" }";
        writer.write_all(raw).await.unwrap();
        writer.write_all(b"\n").await.unwrap();
        let mut reader = BufReader::new(reader);
        assert!(
            receive_sized::<Request>(&mut reader, RESPONSE_BYTES, raw.len() - 1)
                .await
                .is_err()
        );
        let (request, bytes) = receive_sized::<Request>(&mut reader, RESPONSE_BYTES, raw.len())
            .await
            .unwrap();
        assert_eq!(request.value, "A");
        assert_eq!(bytes, raw.len());
    }

    // Protocol-16 mutation: accept a protocol 15 or 17 Hello.
    #[test]
    fn service_hello_checks_selected_state_and_current_epoch_before_actions() {
        let identity = ServiceIdentity {
            state: "/private/tmp/selected.db".into(),
            instance: uuid::Uuid::new_v4().to_string(),
            epoch: 1,
        };
        let mut hello = Hello {
            protocol: PROTOCOL_VERSION,
            identity: identity.clone(),
        };
        hello.validate_for(&identity).unwrap();
        hello.identity.state = "/private/tmp/foreign-copy.db".into();
        assert!(hello.validate_for(&identity).is_err());
        hello.identity = identity.clone();
        hello.identity.epoch += 1;
        assert!(hello.validate_for(&identity).is_err());
        hello.identity = identity.clone();
        for incompatible in [PROTOCOL_VERSION - 1, PROTOCOL_VERSION + 1] {
            hello.protocol = incompatible;
            assert!(hello.validate_for(&identity).is_err());
        }
    }
}
