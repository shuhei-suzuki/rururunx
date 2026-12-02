//! The same-UID CLI endpoint. Its descriptor carries no browser authority.
use super::{
    accept,
    assoc::Classifier,
    binding::{self, Operation},
    limits::*,
    server::{BUILD_ID, DeliveryResult, Refusal, SessionInfo, State},
    tmux::AdmissionInfo,
};
use crate::cli::{
    endpoint::{owned_private_directory, private_file},
    transport,
};
use crate::{
    domain::{BindingId, GoalId},
    runtime::control::{ControlResponse, TerminalBindingState, UnavailableReason},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    io::BufReader,
    net::{UnixListener, UnixStream},
    sync::Semaphore,
    task::JoinSet,
    time,
};

const PROTOCOL: &str = "cockpit-local.2";
const DESCRIPTOR: &str = "descriptor.json";
const RESTART: &str = "restart rrx cockpit serve";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    protocol: String,
    build_id: String,
}

impl Descriptor {
    fn current() -> Self {
        Self {
            protocol: PROTOCOL.into(),
            build_id: BUILD_ID.into(),
        }
    }

    fn check(&self) -> Result<()> {
        ensure!(
            self.protocol == PROTOCOL && self.build_id == BUILD_ID,
            "{RESTART}"
        );
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Open {
        allow_input: bool,
    },
    Sessions,
    Revoke {
        session: Option<String>,
    },
    Admit {
        name: String,
    },
    Unadmit {
        name: String,
    },
    Bind {
        candidate: String,
        selector: String,
        goal: Option<GoalId>,
        issue: Option<u64>,
    },
    Unbind {
        id: BindingId,
        expected: u64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Reply {
    Launch {
        port: u16,
        code: String,
    },
    Exchanged {
        label: String,
    },
    Expired,
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    Revoked {
        deliveries: Vec<DeliveryResult>,
    },
    ConfirmAdmission,
    Admitted {
        generation: AdmissionInfo,
    },
    Unadmitted {
        deliveries: Vec<DeliveryResult>,
    },
    Refused {
        reason: Refusal,
    },
    ConfirmBinding {
        prompt: Prompt,
    },
    BindingChanged {
        id: BindingId,
        version: u64,
        state: TerminalBindingState,
    },
    BindingRefused {
        reason: String,
    },
    BindingRejected {
        reason: UnavailableReason,
    },
}

pub(crate) use binding::Prompt;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AdmissionAnswer {
    pub confirmed: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BindingAnswer {
    pub digest: String,
}

fn paths(state: &Path) -> Result<PathBuf> {
    let parent = state
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut name = state
        .file_name()
        .context("state file name required")?
        .to_os_string();
    name.push(".cockpit");
    Ok(parent.join(name))
}

fn socket_path(directory: &Path) -> Result<PathBuf> {
    let path = directory.canonicalize()?.join("s");
    ensure!(
        path.as_os_str().len() < COCKPIT_SOCKET_PATH_BYTES,
        "cockpit socket path is too long"
    );
    Ok(path)
}

fn check_directory(directory: &Path) -> Result<()> {
    owned_private_directory(directory)?;
    ensure!(
        directory.symlink_metadata()?.mode() & 0o7777 == 0o700,
        "cockpit directory mode must be 0700",
    );
    Ok(())
}

fn read_descriptor(directory: &Path) -> Result<Descriptor> {
    let mut bytes = Vec::new();
    private_file(&directory.join(DESCRIPTOR), false)?
        .take(COCKPIT_HEADER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= COCKPIT_HEADER_BYTES,
        "invalid cockpit descriptor"
    );
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid cockpit descriptor"))
}

fn same_uid(stream: &UnixStream) -> Result<()> {
    require_uid(stream.peer_cred()?.uid())
}

fn require_uid(uid: u32) -> Result<()> {
    ensure!(
        uid == rustix::process::getuid().as_raw(),
        "foreign cockpit peer UID"
    );
    Ok(())
}

pub(crate) struct LocalSocket {
    listener: UnixListener,
    path: PathBuf,
    inode: (u64, u64),
    _lock: File,
    bindings: Arc<binding::Control>,
}

impl LocalSocket {
    pub(crate) async fn bind(state: &Path) -> Result<Self> {
        Self::bind_with_classifier(state, Classifier::new).await
    }

    #[cfg(test)]
    pub(super) async fn bind_for_test(state: &Path) -> Result<Self> {
        Self::bind_with_classifier(state, Classifier::for_test).await
    }

    async fn bind_with_classifier(
        state: &Path,
        make_classifier: impl FnOnce(PathBuf) -> Classifier,
    ) -> Result<Self> {
        let directory = paths(state)?;
        fs::create_dir_all(directory.parent().context("cockpit directory parent")?)?;
        match fs::DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        check_directory(&directory)?;
        let lock = private_file(&directory.join("lock"), true)?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .context("cockpit already running or lock unavailable")?;
        let path = socket_path(&directory)?;
        match path.symlink_metadata() {
            Ok(metadata) => {
                ensure!(
                    metadata.file_type().is_socket()
                        && metadata.uid() == rustix::process::getuid().as_raw()
                        && metadata.nlink() == 1,
                    "unexpected cockpit socket entry",
                );
                ensure!(
                    UnixStream::connect(&path)
                        .await
                        .is_err_and(|error| error.kind() == ErrorKind::ConnectionRefused),
                    "cockpit socket already in use or unavailable",
                );
                fs::remove_file(&path)?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let home = path
            .parent()
            .context("cockpit socket directory")?
            .to_path_buf();
        let listener = UnixListener::bind(&path)?;
        let metadata = path.symlink_metadata()?;
        let socket = Self {
            listener,
            path,
            inode: (metadata.dev(), metadata.ino()),
            _lock: lock,
            bindings: Arc::new(binding::Control::new(
                state.to_path_buf(),
                make_classifier(home),
            )),
        };
        fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))?;
        let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
        temporary.write_all(&serde_json::to_vec(&Descriptor::current())?)?;
        temporary.persist(directory.join(DESCRIPTOR))?;
        Ok(socket)
    }

    /// The association classifier of bind and unbind confirmations, for the
    /// terminal polls to share.
    pub(super) fn classifier(&self) -> Arc<Classifier> {
        self.bindings.classifier()
    }

    pub(crate) async fn observe_bindings(&self, state: &State) {
        self.bindings.observe(state).await;
    }

    pub(crate) async fn run(&self, port: u16, state: &Arc<State>) -> Result<()> {
        self.run_checked(port, state, same_uid).await
    }

    async fn run_checked(
        &self,
        port: u16,
        state: &Arc<State>,
        check_peer: fn(&UnixStream) -> Result<()>,
    ) -> Result<()> {
        let permits = Arc::new(Semaphore::new(COCKPIT_CONNECTIONS));
        let mut peers = JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept() => {
                    let Some((stream, _)) = accept::recover(accepted).await? else { continue };
                    if check_peer(&stream).is_err() {
                        continue;
                    }
                    let Ok(permit) = permits.clone().try_acquire_owned() else { continue };
                    let state = state.clone();
                    let bindings = self.bindings.clone();
                    peers.spawn(async move {
                        let _permit = permit;
                        let _ = serve_peer(stream, port, &state, &bindings).await;
                    });
                }
                _ = peers.join_next(), if !peers.is_empty() => {}
            }
        }
    }
}

impl Drop for LocalSocket {
    fn drop(&mut self) {
        if self
            .path
            .symlink_metadata()
            .is_ok_and(|m| (m.dev(), m.ino()) == self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

async fn serve_peer(
    stream: UnixStream,
    port: u16,
    state: &State,
    bindings: &binding::Control,
) -> Result<()> {
    let mut peer = BufReader::new(stream);
    send(&mut peer, &Descriptor::current()).await?;
    let request = time::timeout(COCKPIT_HEADER_TIMEOUT, receive(&mut peer)).await??;
    let reply = match request {
        Request::Open { allow_input } => match state.issue(allow_input) {
            Ok(issued) => {
                send(
                    &mut peer,
                    &Reply::Launch {
                        port,
                        code: issued.code,
                    },
                )
                .await?;
                let mut exchanged = issued.exchanged;
                let label = time::timeout_at(issued.expires, async {
                    exchanged.wait_for(Option::is_some).await.ok()?.clone()
                })
                .await
                .ok()
                .flatten();
                match label {
                    Some(label) => Reply::Exchanged { label },
                    None => Reply::Expired,
                }
            }
            Err(reason) => Reply::Refused { reason },
        },
        Request::Sessions => Reply::Sessions {
            sessions: state.sessions(),
        },
        Request::Revoke { session } => match state.revoke(session.as_deref()).await {
            Ok(deliveries) => Reply::Revoked { deliveries },
            Err(reason) => Reply::Refused { reason },
        },
        Request::Admit { name } => {
            let Some(adapter) = &state.tmux else {
                return send(
                    &mut peer,
                    &Reply::Refused {
                        reason: Refusal::TerminalDisabled,
                    },
                )
                .await;
            };
            match adapter.prepare_admission(&name).await {
                Ok(ticket) => {
                    send(&mut peer, &Reply::ConfirmAdmission).await?;
                    let answer: AdmissionAnswer =
                        time::timeout(CANDIDATE_CODE_TTL, receive(&mut peer)).await??;
                    if !answer.confirmed {
                        return Ok(());
                    }
                    match adapter.confirm_admission(ticket).await {
                        Ok(generation) => Reply::Admitted { generation },
                        Err(reason) => Reply::Refused { reason },
                    }
                }
                Err(reason) => Reply::Refused { reason },
            }
        }
        Request::Unadmit { name } => match state.unadmit(&name).await {
            Ok(deliveries) => Reply::Unadmitted { deliveries },
            Err(reason) => Reply::Refused { reason },
        },
        Request::Bind {
            candidate,
            selector,
            goal,
            issue,
        } => {
            confirm_binding(
                &mut peer,
                state,
                bindings,
                Operation::Bind {
                    candidate,
                    selector,
                    goal,
                    issue,
                },
            )
            .await?
        }
        Request::Unbind { id, expected } => {
            confirm_binding(
                &mut peer,
                state,
                bindings,
                Operation::Unbind { id, expected },
            )
            .await?
        }
    };
    send(&mut peer, &reply).await
}

async fn confirm_binding(
    peer: &mut BufReader<UnixStream>,
    state: &State,
    bindings: &binding::Control,
    operation: Operation,
) -> Result<Reply> {
    let (prompt, pending) = match bindings.prompt(state, operation).await {
        Ok(prepared) => prepared,
        Err(reason) => {
            return Ok(Reply::BindingRefused {
                reason: reason.into(),
            });
        }
    };
    send(peer, &Reply::ConfirmBinding { prompt }).await?;
    let (answer, _): (BindingAnswer, _) = transport::receive_sized_with_timeout(
        peer,
        COCKPIT_LOCAL_BYTES,
        COCKPIT_HEADER_BYTES,
        CANDIDATE_CODE_TTL,
    )
    .await?;
    Ok(match pending.commit(state, &answer.digest).await {
        Ok(ControlResponse::TerminalBindingChanged { id, version, state }) => {
            Reply::BindingChanged { id, version, state }
        }
        Ok(ControlResponse::Unavailable { reason, .. }) => Reply::BindingRejected { reason },
        Ok(_) => Reply::BindingRefused {
            reason: "unexpected_binding_response".into(),
        },
        Err(reason) => Reply::BindingRefused {
            reason: reason.into(),
        },
    })
}

pub(crate) async fn connect(state: &Path, request: &Request) -> Result<BufReader<UnixStream>> {
    connect_checked(state, request, same_uid).await
}

async fn connect_checked(
    state: &Path,
    request: &Request,
    check_peer: fn(&UnixStream) -> Result<()>,
) -> Result<BufReader<UnixStream>> {
    let directory = paths(state)?;
    check_directory(&directory).context("cockpit not available")?;
    read_descriptor(&directory)?.check()?;
    let path = socket_path(&directory)?;
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.file_type().is_socket()
            && metadata.uid() == rustix::process::getuid().as_raw()
            && metadata.mode() & 0o7777 == 0o600
            && metadata.nlink() == 1,
        "cockpit socket ownership or permissions invalid",
    );
    let stream = time::timeout(COCKPIT_HEADER_TIMEOUT, UnixStream::connect(path))
        .await?
        .context("cockpit not available")?;
    check_peer(&stream)?;
    let mut peer = BufReader::new(stream);
    let hello: Descriptor = time::timeout(COCKPIT_HEADER_TIMEOUT, receive(&mut peer)).await??;
    hello.check()?;
    send(&mut peer, request).await?;
    Ok(peer)
}

pub(crate) async fn send(peer: &mut BufReader<UnixStream>, value: &impl Serialize) -> Result<()> {
    transport::send(peer, value, COCKPIT_LOCAL_BYTES).await
}

pub(crate) async fn receive<T: serde::de::DeserializeOwned>(
    peer: &mut BufReader<UnixStream>,
) -> Result<T> {
    transport::receive(peer, COCKPIT_LOCAL_BYTES).await
}

pub(crate) async fn receive_binding(peer: &mut BufReader<UnixStream>) -> Result<Reply> {
    transport::receive_sized_with_timeout(
        peer,
        COCKPIT_LOCAL_BYTES,
        COCKPIT_LOCAL_BYTES,
        COCKPIT_BINDING_REPLY_TIMEOUT,
    )
    .await
    .map(|(reply, _)| reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn foreign(_: &UnixStream) -> Result<()> {
        require_uid(rustix::process::getuid().as_raw().wrapping_add(1))
    }

    // Mutations: skip peer verification on either socket endpoint, accept
    // a foreign UID, or trust a socket with permissions wider than 0600.
    #[tokio::test]
    async fn binding_socket_requires_same_uid_on_both_ends() {
        let directory = tempfile::Builder::new()
            .prefix("c")
            .rand_bytes(3)
            .tempdir()
            .unwrap();
        let path = directory.path().join("r");
        let state = State::disabled();
        let request = Request::Bind {
            candidate: "ABCDEFG2".into(),
            selector: "fixture".into(),
            goal: None,
            issue: None,
        };
        let socket = LocalSocket::bind(&path).await.unwrap();
        let server = tokio::spawn({
            let state = state.clone();
            async move { socket.run_checked(0, &state, foreign).await }
        });
        assert!(connect(&path, &request).await.is_err());
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());

        let socket = LocalSocket::bind(&path).await.unwrap();
        let socket_path = socket.path.clone();
        let server = tokio::spawn(async move { socket.run(0, &state).await });
        let refusal = connect_checked(&path, &request, foreign)
            .await
            .err()
            .unwrap();
        assert!(refusal.to_string().contains("foreign cockpit peer UID"));
        let mut peer = connect(&path, &request).await.unwrap();
        assert!(matches!(
            receive_binding(&mut peer).await.unwrap(),
            Reply::BindingRefused { reason } if reason == "candidate_unavailable"
        ));
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o660)).unwrap();
        let refusal = connect(&path, &request).await.err().unwrap();
        assert!(
            refusal
                .to_string()
                .contains("cockpit socket ownership or permissions invalid")
        );
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
    }
}
