use super::{Refusal, limits::*};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fmt::Write as _};
use tokio::{sync::watch, time::Instant};
use uuid::Uuid;

const SECRET_BYTES: usize = 32;
const LABEL_BYTES: usize = 3;
type SecretDigest = [u8; 32];

fn random_hex<const N: usize>() -> Result<String, Refusal> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Refusal::Unavailable)?;
    let mut result = String::with_capacity(N * 2);
    for byte in bytes {
        write!(result, "{byte:02x}").expect("writing to a String");
    }
    Ok(result)
}

fn digest(secret: &str) -> Result<SecretDigest, Refusal> {
    if secret.len() != 2 * SECRET_BYTES
        || !secret
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Refusal::Unauthorized);
    }
    Ok(Sha256::digest(secret).into())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionInfo {
    pub label: String,
    pub created_at_ms: i64,
    pub input_eligible: bool,
}

pub(super) struct Session {
    pub info: SessionInfo,
    created: Instant,
    last_used: Instant,
    last_ghostty_request: Option<Instant>,
    token: SecretDigest,
}

impl Session {
    pub(super) fn live(&self, now: Instant) -> bool {
        now.duration_since(self.created) < SESSION_ABSOLUTE
            && now.duration_since(self.last_used) < SESSION_IDLE
    }
}

struct Launch {
    expires: Instant,
    input_eligible: bool,
    exchanged: watch::Sender<Option<String>>,
}

pub(crate) struct IssuedCode {
    pub code: String,
    pub expires: Instant,
    pub exchanged: watch::Receiver<Option<String>>,
}

#[derive(Serialize)]
pub(super) struct Exchange {
    pub(super) token: String,
    pub(super) label: String,
    pub(super) input_eligible: bool,
    pending_input_bytes: usize,
    input_frame_bytes: usize,
}

pub(super) struct SessionSecrets {
    id: Uuid,
    token: String,
    label: String,
    created_at_ms: i64,
}

impl SessionSecrets {
    pub(super) fn generate() -> Result<Self, Refusal> {
        Ok(Self {
            id: Uuid::new_v4(),
            token: random_hex::<SECRET_BYTES>()?,
            label: random_hex::<LABEL_BYTES>()?,
            created_at_ms: crate::domain::now_ms(),
        })
    }
}

pub(super) fn launch_code() -> Result<String, Refusal> {
    random_hex::<SECRET_BYTES>()
}

#[derive(Default)]
pub(super) struct Sessions {
    launches: HashMap<SecretDigest, Launch>,
    pub active: HashMap<Uuid, Session>,
    tokens: HashMap<SecretDigest, Uuid>,
}

impl Sessions {
    pub(super) fn issue(
        &mut self,
        code: String,
        input_eligible: bool,
        now: Instant,
    ) -> Result<IssuedCode, Refusal> {
        self.launches.retain(|_, launch| now < launch.expires);
        if self.launches.len() >= COCKPIT_LAUNCH_CODES {
            return Err(Refusal::Busy);
        }
        let key = digest(&code)?;
        if self.launches.contains_key(&key) {
            return Err(Refusal::Unavailable);
        }
        let expires = now + LAUNCH_CODE_TTL;
        let (exchanged, receive) = watch::channel(None);
        self.launches.insert(
            key,
            Launch {
                expires,
                input_eligible,
                exchanged,
            },
        );
        Ok(IssuedCode {
            code,
            expires,
            exchanged: receive,
        })
    }

    pub(super) fn exchange(
        &mut self,
        code: &str,
        secrets: SessionSecrets,
        now: Instant,
    ) -> Result<Exchange, Refusal> {
        let code = digest(code)?;
        if self
            .launches
            .get(&code)
            .is_none_or(|launch| now >= launch.expires)
        {
            return Err(Refusal::Unauthorized);
        }
        if self.active.len() >= COCKPIT_SESSIONS {
            return Err(Refusal::Busy);
        }
        let SessionSecrets {
            id,
            token,
            label,
            created_at_ms,
        } = secrets;
        let key = digest(&token)?;
        if self.tokens.contains_key(&key)
            || self.active.contains_key(&id)
            || self
                .active
                .values()
                .any(|session| session.info.label == label)
        {
            return Err(Refusal::Unavailable);
        }
        let launch = self.launches.remove(&code).expect("checked under the lock");
        let input_eligible = launch.input_eligible;
        self.active.insert(
            id,
            Session {
                info: SessionInfo {
                    label: label.clone(),
                    created_at_ms,
                    input_eligible,
                },
                token: key,
                created: now,
                last_used: now,
                last_ghostty_request: None,
            },
        );
        self.tokens.insert(key, id);
        launch.exchanged.send_replace(Some(label.clone()));
        Ok(Exchange {
            token,
            label,
            input_eligible,
            pending_input_bytes: COCKPIT_PENDING_INPUT_BYTES,
            input_frame_bytes: COCKPIT_INPUT_FRAME_BYTES,
        })
    }

    #[cfg(test)]
    pub(super) fn authenticate(&mut self, token: &str, now: Instant) -> Result<Uuid, Refusal> {
        self.authenticate_if(token, now, || true)
    }

    /// Authenticate `token` only when `admit` also allows it. `admit` runs
    /// after the token is found live and before the idle clock moves, so a
    /// refused request does not extend the session.
    pub(super) fn authenticate_if(
        &mut self,
        token: &str,
        now: Instant,
        admit: impl FnOnce() -> bool,
    ) -> Result<Uuid, Refusal> {
        let id = self
            .tokens
            .get(&digest(token)?)
            .copied()
            .ok_or(Refusal::Unauthorized)?;
        if !self
            .active
            .get(&id)
            .is_some_and(|session| session.live(now))
        {
            return Err(Refusal::Unauthorized);
        }
        if !admit() {
            return Err(Refusal::Unauthorized);
        }
        self.touch(id, now)?;
        Ok(id)
    }

    pub(super) fn touch(&mut self, id: Uuid, now: Instant) -> Result<&mut Session, Refusal> {
        let session = self
            .active
            .get_mut(&id)
            .filter(|session| session.live(now))
            .ok_or(Refusal::Unauthorized)?;
        session.last_used = now;
        Ok(session)
    }

    pub(super) fn permit_ghostty_request(&mut self, id: Uuid, now: Instant) -> Result<(), Refusal> {
        let session = self.touch(id, now)?;
        if session
            .last_ghostty_request
            .is_some_and(|last| now.duration_since(last) < GHOSTTY_FOCUS_MIN_INTERVAL)
        {
            return Err(Refusal::RateLimited);
        }
        session.last_ghostty_request = Some(now);
        Ok(())
    }

    pub(super) fn remove(&mut self, id: Uuid) {
        if let Some(session) = self.active.remove(&id) {
            self.tokens.remove(&session.token);
        }
    }

    pub(super) fn forget_expired_launches(&mut self, now: Instant) {
        self.launches.retain(|_, launch| now < launch.expires);
    }

    pub(super) fn revoke_launches(&mut self) {
        self.launches.clear();
    }
}
