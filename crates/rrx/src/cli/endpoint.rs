//! Dedicated local service discovery. Reading never opens a Store or owner epoch.
use super::transport::{self, Hello, ServiceIdentity};
use crate::{
    execution::{RuntimeOwner, strict_json},
    private_tmp::{self, PrepareError},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::BufReader,
    net::{UnixListener, UnixStream},
};

const DESCRIPTOR_BYTES: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    protocol: u32,
    identity: ServiceIdentity,
    socket: PathBuf,
}
impl Descriptor {
    /// Live discovery: the exact protocol only.
    fn validate(&self, state: &Path) -> Result<()> {
        self.validate_shape(state)?;
        ensure!(
            self.protocol == transport::PROTOCOL_VERSION,
            "control descriptor protocol unsupported"
        );
        Ok(())
    }
    /// Same canonical state and strict shape, protocol not yet checked.
    fn validate_shape(&self, state: &Path) -> Result<()> {
        self.identity.validate()?;
        ensure!(
            self.identity.state == state,
            "control descriptor identity mismatch"
        );
        ensure!(
            self.socket.is_absolute() && self.socket.as_os_str().len() < 100,
            "invalid control socket path"
        );
        Ok(())
    }
}

fn owned_directory(path: &Path, private: bool) -> Result<()> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_dir()
            && m.uid() == rustix::process::getuid().as_raw()
            && m.mode() & (if private { 0o077 } else { 0o022 }) == 0,
        "control directory ownership or permissions invalid"
    );
    Ok(())
}

/// `<parent>/<name>.execution` of a state path, without checks or effects.
pub(crate) fn execution_root(state: &Path) -> Result<PathBuf> {
    Ok(state
        .parent()
        .context("state parent missing")?
        .join(format!(
            "{}.execution",
            state
                .file_name()
                .context("state name missing")?
                .to_string_lossy()
        )))
}

pub(crate) fn owned_execution_root(root: &Path) -> Result<()> {
    owned_directory(root, false)
}
pub(crate) fn owned_private_directory(path: &Path) -> Result<()> {
    owned_directory(path, true)
}

fn control_directory(state: &Path) -> Result<PathBuf> {
    let root = execution_root(state)?;
    owned_directory(&root, false)?;
    Ok(root.join("control"))
}

pub(crate) fn private_file(path: &Path, create: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        // Reject special files from the opened descriptor without first
        // blocking on FIFO open. Regular files retain their normal semantics.
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let m = file.metadata()?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == rustix::process::getuid().as_raw()
            && m.mode() & 0o077 == 0,
        "control file ownership or permissions invalid"
    );
    Ok(file)
}

fn read_descriptor(path: &Path, state: &Path) -> Result<Descriptor> {
    let descriptor = read_descriptor_shape(path, state)?;
    descriptor.validate(state)?;
    Ok(descriptor)
}

/// A leftover descriptor that the exclusive owner may replace: a known
/// protocol, the same canonical state and the same strict shape. Foreign,
/// malformed or oversize descriptors are refused.
fn read_replaceable_descriptor(path: &Path, state: &Path) -> Result<Descriptor> {
    let descriptor = read_descriptor_shape(path, state)?;
    ensure!(
        transport::REPLACEABLE_PROTOCOLS.contains(&descriptor.protocol),
        "control descriptor protocol unknown"
    );
    Ok(descriptor)
}

fn read_descriptor_shape(path: &Path, state: &Path) -> Result<Descriptor> {
    let file = private_file(path, false)?;
    ensure!(
        file.metadata()?.len() <= DESCRIPTOR_BYTES as u64,
        "control descriptor limit"
    );
    let mut bytes = Vec::new();
    file.take(DESCRIPTOR_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let value = strict_json::decode(
        &bytes,
        strict_json::Limits {
            frame_bytes: DESCRIPTOR_BYTES,
            total_string_bytes: DESCRIPTOR_BYTES,
            ..strict_json::Limits::CEILINGS
        },
    )?;
    let descriptor: Descriptor = serde_json::from_value(value)
        .map_err(|_| anyhow::anyhow!("invalid control descriptor shape"))?;
    descriptor.validate_shape(state)?;
    Ok(descriptor)
}

/// Retains the actual owner and a distinct control-publication lock. Neither the
/// descriptor nor a client connection is native/Goal/Driver authority.
pub struct ControlEndpoint {
    listener: UnixListener,
    descriptor: Descriptor,
    descriptor_path: PathBuf,
    descriptor_file: File,
    descriptor_bytes: Vec<u8>,
    _lock: File,
    _socket_directory: tempfile::TempDir,
    _owner: Arc<RuntimeOwner>,
}
/// Only the dedicated listener can construct this accepted peer connection.
pub struct AcceptedControlConnection(UnixStream);
impl AcceptedControlConnection {
    pub(crate) fn stream(&self) -> &UnixStream {
        &self.0
    }
}
impl tokio::io::AsyncRead for AcceptedControlConnection {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_read(cx, buf)
    }
}
impl tokio::io::AsyncWrite for AcceptedControlConnection {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_write(cx, buf)
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_flush(cx)
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_shutdown(cx)
    }
}
impl ControlEndpoint {
    pub fn bind(owner: Arc<RuntimeOwner>) -> Result<Self> {
        Self::bind_with(owner, |directory| Ok(File::open(directory)?.sync_all()?))
    }

    /// `sync_directory` runs after the descriptor is published; tests inject its failure.
    fn bind_with(
        owner: Arc<RuntimeOwner>,
        sync_directory: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<Self> {
        let directory = control_directory(owner.state_path())?;
        match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        owned_directory(&directory, true)?;
        let lock = private_file(&directory.join("endpoint.lock"), true)?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .context("control endpoint already published")?;
        let descriptor_path = directory.join("endpoint.json");
        if descriptor_path.symlink_metadata().is_ok() {
            // A stale descriptor is replaced only by the actual owner, and only
            // after checking that it belongs to this canonical state. An older
            // known protocol of the same shape is replaceable, never served.
            read_replaceable_descriptor(&descriptor_path, owner.state_path())?;
        }
        let socket_directory = private_tmp::prepare("rrx-control-")
            .map_err(|error| match error {
                PrepareError::Create(source) | PrepareError::Protect(source) => source,
            })
            .context("prepare control socket directory")?;
        let socket_parent = socket_directory
            .path()
            .canonicalize()
            .context("canonicalize control socket directory")?;
        owned_directory(&socket_parent, true)?;
        let socket = socket_parent.join("control.sock");
        let descriptor = Descriptor {
            protocol: transport::PROTOCOL_VERSION,
            identity: ServiceIdentity {
                state: owner.state_path().into(),
                instance: owner.instance_id().into(),
                epoch: owner.epoch(),
            },
            socket,
        };
        descriptor.validate(owner.state_path())?;
        let listener = UnixListener::bind(&descriptor.socket)?;
        std::fs::set_permissions(&descriptor.socket, std::fs::Permissions::from_mode(0o600))?;
        let bytes = serde_json::to_vec(&descriptor)?;
        ensure!(bytes.len() <= DESCRIPTOR_BYTES, "control descriptor limit");
        let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
        temporary.write_all(&bytes)?;
        temporary.as_file().sync_all()?;
        let descriptor_file = temporary.persist(&descriptor_path)?;
        // From here a failure drops the endpoint, whose `Drop` withdraws the
        // published descriptor.
        let endpoint = Self {
            _owner: owner,
            listener,
            descriptor,
            descriptor_path,
            descriptor_file,
            descriptor_bytes: bytes,
            _lock: lock,
            _socket_directory: socket_directory,
        };
        sync_directory(&directory)?;
        Ok(endpoint)
    }

    pub async fn accept(&self) -> Result<AcceptedControlConnection> {
        let mut accepted = self.accept_peer().await?;
        transport::send(
            &mut accepted,
            &Hello {
                protocol: self.descriptor.protocol,
                identity: self.descriptor.identity.clone(),
            },
            transport::RESPONSE_BYTES,
        )
        .await?;
        Ok(accepted)
    }
    pub(crate) async fn accept_peer(&self) -> Result<AcceptedControlConnection> {
        let (stream, _) = self.listener.accept().await?;
        ensure!(
            stream.peer_cred()?.uid() == rustix::process::getuid().as_raw(),
            "foreign control peer UID"
        );
        Ok(AcceptedControlConnection(stream))
    }

    fn withdraw(&mut self) -> Result<()> {
        let current = match self.descriptor_path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let published = self.descriptor_file.metadata()?;
        if (current.dev(), current.ino()) != (published.dev(), published.ino()) {
            return Ok(());
        }

        self.descriptor_file.rewind()?;
        let mut bytes = Vec::new();
        (&self.descriptor_file)
            .take(DESCRIPTOR_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes == self.descriptor_bytes,
            "control descriptor contents changed"
        );

        match std::fs::remove_file(&self.descriptor_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}
impl Drop for ControlEndpoint {
    fn drop(&mut self) {
        if let Err(error) = self.withdraw() {
            // One write, so that lines from other processes sharing the log do not split it.
            let line = format!("rrx: control descriptor not removed: {error}\n");
            let _ = io::stderr().write_all(line.as_bytes());
        }
    }
}

/// The endpoint input D of the daemon decision table.
pub enum Discovery {
    /// Descriptor read and validated; connect and `Hello` identity passed.
    Valid(ServiceIdentity, BufReader<UnixStream>),
    /// No descriptor file (or no state at all).
    Absent,
    /// Present but malformed, mismatched, refused, timed out or an old protocol.
    Invalid(anyhow::Error),
}

/// Read-only: it never creates, deletes or rewrites anything, and an
/// unvalidated endpoint is reported, never taken as evidence of a stop.
pub async fn discover(state: &Path) -> Discovery {
    match descriptor_absent(state) {
        Ok(true) => Discovery::Absent,
        Ok(false) => match connect_inner(state).await {
            Ok((identity, reader)) => Discovery::Valid(identity, reader),
            Err(error) => Discovery::Invalid(error),
        },
        Err(error) => Discovery::Invalid(error),
    }
}
fn descriptor_absent(state: &Path) -> Result<bool> {
    let state = match state.canonicalize() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        other => other?,
    };
    let path = execution_root(&state)?
        .join("control")
        .join("endpoint.json");
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(false),
    }
}

/// Selected-state discovery/handshake is read-only, including failure. A missing
/// service reports an explicit instruction instead of auto-starting an epoch.
pub async fn connect(state: &Path) -> Result<(ServiceIdentity, BufReader<UnixStream>)> {
    connect_inner(state)
        .await
        .context("Runtime service unavailable or discovery refused; start rrx serve explicitly")
}
async fn connect_inner(state: &Path) -> Result<(ServiceIdentity, BufReader<UnixStream>)> {
    let state = state
        .canonicalize()
        .context("state unavailable; start rrx serve explicitly")?;
    let directory = control_directory(&state)?;
    owned_directory(&directory, true)?;
    let descriptor = read_descriptor(&directory.join("endpoint.json"), &state)?;
    owned_directory(
        descriptor
            .socket
            .parent()
            .context("socket parent missing")?,
        true,
    )?;
    let socket_metadata = descriptor.socket.symlink_metadata()?;
    ensure!(
        socket_metadata.file_type().is_socket()
            && socket_metadata.uid() == rustix::process::getuid().as_raw()
            && socket_metadata.mode() & 0o077 == 0,
        "control socket ownership or permissions invalid"
    );
    let stream = tokio::time::timeout(
        Duration::from_secs(30),
        UnixStream::connect(&descriptor.socket),
    )
    .await
    .context("control connection deadline")??;
    ensure!(
        stream.peer_cred()?.uid() == rustix::process::getuid().as_raw(),
        "foreign service UID"
    );
    let mut reader = BufReader::new(stream);
    let hello: Hello = transport::receive(&mut reader, transport::RESPONSE_BYTES).await?;
    hello.validate_for(&descriptor.identity)?;
    Ok((descriptor.identity, reader))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Output};

    /// The endpoint publishes a socket in the private directory prepared for this bind.
    #[tokio::test]
    async fn bind_uses_the_prepared_private_socket_directory() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let (endpoint, prepared) =
            private_tmp::observation::observe(|| ControlEndpoint::bind(owner.clone()));
        let endpoint = endpoint.unwrap();
        assert_eq!(prepared.len(), 1, "bind must prepare exactly one directory");
        let prepared = &prepared[0];
        assert!(
            prepared
                .file_name()
                .unwrap()
                .as_encoded_bytes()
                .starts_with(b"rrx-control-"),
            "bind must prepare a control socket directory"
        );
        let published = read_descriptor(&endpoint.descriptor_path, owner.state_path()).unwrap();
        assert_eq!(published, endpoint.descriptor);
        assert!(
            published
                .socket
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_socket(),
            "the published path must be the bound socket"
        );
        let parent = published.socket.parent().unwrap();
        assert_eq!(prepared.canonicalize().unwrap(), parent);
        let metadata = parent.symlink_metadata().unwrap();
        assert_eq!(metadata.mode() & 0o7777, 0o700);
    }

    #[tokio::test]
    async fn actual_endpoint_connects_without_epoch_effect_and_refuses_second_publisher() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let before = owner.store().lock().unwrap().connection_epoch_for_test();
        let endpoint = ControlEndpoint::bind(owner.clone()).unwrap();
        assert!(ControlEndpoint::bind(owner.clone()).is_err());
        let (accepted, connected) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(endpoint.accept(), connect(owner.state_path()))
        })
        .await
        .unwrap();
        let _server = accepted.unwrap();
        let (identity, _reader) = connected.unwrap();
        assert_eq!(identity.state, owner.state_path());
        assert_eq!(identity.instance, owner.instance_id());
        assert_eq!(identity.epoch, before);
        assert_eq!(
            owner.store().lock().unwrap().connection_epoch_for_test(),
            before
        );
        let descriptor_path = endpoint.descriptor_path.clone();
        drop(endpoint);
        assert!(!descriptor_path.exists());
        // The same retained owner may publish again only after the first endpoint
        // has gone; no owner reopen or implicit epoch transition is involved.
        let _replacement = ControlEndpoint::bind(owner.clone()).unwrap();
        assert_eq!(
            owner.store().lock().unwrap().connection_epoch_for_test(),
            before
        );
    }

    #[tokio::test]
    async fn discovery_refuses_changed_descriptor_and_actual_hello_without_deleting_it() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let endpoint = ControlEndpoint::bind(owner.clone()).unwrap();
        let mut changed = endpoint.descriptor.clone();
        changed.identity.epoch += 1;
        std::fs::write(
            &endpoint.descriptor_path,
            serde_json::to_vec(&changed).unwrap(),
        )
        .unwrap();
        let (accepted, connected) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(endpoint.accept(), connect(owner.state_path()))
        })
        .await
        .unwrap();
        assert!(accepted.is_ok());
        assert!(
            connected.is_err(),
            "actual service Hello must match discovery pins"
        );
        let descriptor_path = endpoint.descriptor_path.clone();
        drop(endpoint);
        assert!(
            descriptor_path.exists(),
            "Drop must preserve another descriptor identity"
        );
        let mut foreign = changed;
        foreign.identity.state = dir.path().join("foreign.db");
        std::fs::write(&descriptor_path, serde_json::to_vec(&foreign).unwrap()).unwrap();
        assert!(connect(owner.state_path()).await.is_err());
        assert!(ControlEndpoint::bind(owner.clone()).is_err());
        assert_eq!(
            owner.store().lock().unwrap().connection_epoch_for_test(),
            owner.epoch()
        );
    }

    /// An older-protocol Hello is refused before the client sends a request.
    #[tokio::test]
    async fn c_s1e_protocol_1_hello_is_refused_before_any_request() {
        for protocol in [1, 2, 3, 4, transport::PROTOCOL_VERSION - 1] {
            let dir = tempfile::tempdir().unwrap();
            let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
            let endpoint = ControlEndpoint::bind(owner.clone()).unwrap();
            let server = async {
                let accepted = endpoint.accept_peer().await.unwrap();
                let mut reader = BufReader::new(accepted);
                transport::send(
                    reader.get_mut(),
                    &Hello {
                        protocol,
                        identity: endpoint.descriptor.identity.clone(),
                    },
                    transport::RESPONSE_BYTES,
                )
                .await
                .unwrap();
                transport::receive::<serde_json::Value>(&mut reader, transport::REQUEST_BYTES).await
            };
            let (request, connected) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(server, connect(owner.state_path()))
            })
            .await
            .unwrap();
            assert!(connected.is_err(), "protocol-{protocol} service accepted");
            assert!(
                request.is_err(),
                "a request followed a protocol-{protocol} Hello"
            );
        }
    }

    fn write_private(path: &Path, bytes: &[u8]) {
        let _ = std::fs::remove_file(path);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    /// C-S1e2 / C-S4i (bind): the exclusive owner replaces a same-state
    /// known leftover of the strict shape, never a foreign one.
    #[test]
    fn c_s1e2_bind_replaces_known_leftovers_and_refuses_foreign() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let endpoint = ControlEndpoint::bind(owner.clone()).unwrap();
        let path = endpoint.descriptor_path.clone();
        let left = endpoint.descriptor.clone();
        drop(endpoint);
        for protocol in [
            1,
            2,
            3,
            4,
            transport::PROTOCOL_VERSION - 1,
            transport::PROTOCOL_VERSION,
        ] {
            let mut leftover = left.clone();
            leftover.protocol = protocol;
            write_private(&path, &serde_json::to_vec(&leftover).unwrap());
            let replaced = ControlEndpoint::bind(owner.clone()).unwrap();
            assert_eq!(replaced.descriptor.protocol, transport::PROTOCOL_VERSION);
            assert_eq!(
                read_descriptor(&path, owner.state_path()).unwrap(),
                replaced.descriptor
            );
        }
        let mut foreign = left.clone();
        foreign.identity.state = dir.path().join("foreign.db");
        let mut unknown = left.clone();
        unknown.protocol = transport::PROTOCOL_VERSION + 1;
        for bytes in [
            serde_json::to_vec(&foreign).unwrap(),
            serde_json::to_vec(&unknown).unwrap(),
            b"{\"protocol\":1}".to_vec(),
        ] {
            write_private(&path, &bytes);
            assert!(ControlEndpoint::bind(owner.clone()).is_err());
            assert_eq!(
                std::fs::read(&path).unwrap(),
                bytes,
                "refused leftover changed"
            );
        }
    }

    /// C-S4i: a live endpoint whose descriptor names protocol 3 (same
    /// canonical state, strict shape, live socket) is `Invalid`, never
    /// `Absent`; removing the descriptor is what makes it `Absent`.
    #[tokio::test]
    async fn c_s4i_live_protocol_3_descriptor_is_invalid_not_absent() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let endpoint = ControlEndpoint::bind(owner.clone()).unwrap();
        assert!(endpoint.descriptor.socket.exists(), "SETUP: live socket");
        let mut old = endpoint.descriptor.clone();
        old.protocol = 3;
        write_private(
            &endpoint.descriptor_path,
            &serde_json::to_vec(&old).unwrap(),
        );
        // The live endpoint keeps serving its own Hello meanwhile, so only
        // the descriptor's protocol decides the classification.
        let (discovery, _) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(
                discover(owner.state_path()),
                tokio::time::timeout(Duration::from_secs(2), endpoint.accept())
            )
        })
        .await
        .unwrap();
        assert!(matches!(discovery, Discovery::Invalid(_)));
        std::fs::remove_file(&endpoint.descriptor_path).unwrap();
        assert!(matches!(
            discover(owner.state_path()).await,
            Discovery::Absent
        ));
    }

    /// A failure after publishing removes its descriptor and socket directory and releases the lock.
    #[tokio::test]
    async fn failure_after_publishing_removes_the_own_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let mut published = None;
        let result = ControlEndpoint::bind_with(owner.clone(), |directory| {
            let path = directory.join("endpoint.json");
            published = Some(read_descriptor(&path, owner.state_path()).unwrap());
            Err(anyhow::anyhow!("injected failure after publishing"))
        });
        assert!(result.is_err());
        let published = published.expect("SETUP: the descriptor was published");
        assert!(matches!(
            discover(owner.state_path()).await,
            Discovery::Absent
        ));
        let socket_directory = published.socket.parent().unwrap();
        assert_eq!(
            socket_directory.symlink_metadata().unwrap_err().kind(),
            std::io::ErrorKind::NotFound,
            "the failed bind must remove its socket directory"
        );
        let _replacement = ControlEndpoint::bind(owner).unwrap();
    }

    /// A failure after publishing preserves a replacement descriptor with different contents.
    #[tokio::test]
    async fn failure_after_publishing_keeps_a_descriptor_that_is_not_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        // A short sibling of the published socket keeps the descriptor well formed.
        let changes: [&dyn Fn(&mut Descriptor); 2] = [
            &|descriptor| descriptor.identity.epoch += 1,
            &|descriptor| descriptor.socket = descriptor.socket.with_file_name("other.sock"),
        ];
        for change in changes {
            let mut replaced = None;
            let result = ControlEndpoint::bind_with(owner.clone(), |directory| {
                let path = directory.join("endpoint.json");
                let mut other = read_descriptor(&path, owner.state_path()).unwrap();
                change(&mut other);
                let bytes = serde_json::to_vec(&other).unwrap();
                write_private(&path, &bytes);
                assert_eq!(
                    read_descriptor(&path, owner.state_path()).unwrap(),
                    other,
                    "SETUP: the replaced descriptor is well formed"
                );
                replaced = Some((path, bytes));
                Err(anyhow::anyhow!("injected failure after publishing"))
            });
            assert!(result.is_err());
            let (path, bytes) = replaced.expect("SETUP: the descriptor was replaced");
            assert_eq!(
                std::fs::read(&path).unwrap(),
                bytes,
                "a descriptor that is not its own must survive the failed bind"
            );
        }
    }

    /// Dropping an endpoint preserves an identical replacement on a different inode.
    #[tokio::test]
    async fn drop_preserves_identical_replacement_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let endpoint = ControlEndpoint::bind(owner).unwrap();
        let path = endpoint.descriptor_path.clone();
        let bytes = std::fs::read(&path).unwrap();
        let replacement = path.with_file_name("replacement.json");
        write_private(&replacement, &bytes);
        std::fs::rename(&replacement, &path).unwrap();
        drop(endpoint);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    /// Withdrawal reports and preserves changes anywhere in the published file.
    #[tokio::test]
    async fn withdraw_preserves_in_place_descriptor_changes() {
        type Change = fn(&mut Descriptor);
        let cases: [(&str, Option<Change>); 4] = [
            ("protocol", Some(|descriptor| descriptor.protocol += 1)),
            ("epoch", Some(|descriptor| descriptor.identity.epoch += 1)),
            (
                "socket",
                Some(|descriptor| descriptor.socket.set_file_name("other.sock")),
            ),
            ("trailing space", None),
        ];
        for (case, change) in cases {
            let dir = tempfile::tempdir().unwrap();
            let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
            let mut endpoint = ControlEndpoint::bind(owner).unwrap();
            let path = endpoint.descriptor_path.clone();
            let before = path.symlink_metadata().unwrap();
            let bytes = if let Some(change) = change {
                let mut descriptor = endpoint.descriptor.clone();
                change(&mut descriptor);
                serde_json::to_vec(&descriptor).unwrap()
            } else {
                let mut bytes = std::fs::read(&path).unwrap();
                bytes.push(b' ');
                bytes
            };
            std::fs::write(&path, &bytes).unwrap();
            let after = path.symlink_metadata().unwrap();
            assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
            assert!(endpoint.withdraw().is_err(), "{case}: expected an error");
            drop(endpoint);
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{case}");
        }
    }

    /// Dropping an endpoint removes its own descriptor even when reopening it for reading fails.
    #[tokio::test]
    async fn drop_removes_unreadable_own_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let endpoint = ControlEndpoint::bind(owner).unwrap();
        let path = endpoint.descriptor_path.clone();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o200)).unwrap();
        assert_eq!(
            File::open(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        drop(endpoint);
        assert_eq!(
            path.symlink_metadata().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    struct RestoreControlDirectory<'a>(&'a Path);

    impl Drop for RestoreControlDirectory<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o700));
        }
    }

    fn child_test(name: &str, marker: &str, mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name, "--nocapture", "--test-threads=1"])
            .env(marker, mode);
        command
    }

    fn assert_child_passed(output: &Output) {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("running 1 test\n"),
            "child exited with {}\n{stdout}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A sync failure after publication removes the descriptor even when umask masks owner read access.
    #[tokio::test]
    async fn failure_after_publishing_removes_unreadable_own_descriptor() {
        const MARKER: &str = "RRX_ENDPOINT_UMASK_TEST_CHILD";
        if std::env::var_os(MARKER).is_none() {
            let output = rrx_spawn_hygiene::output_std(child_test(
                "cli::endpoint::tests::failure_after_publishing_removes_unreadable_own_descriptor",
                MARKER,
                "1",
            ))
            .unwrap();
            assert_child_passed(&output);
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let directory = control_directory(owner.state_path()).unwrap();
        let path = directory.join("endpoint.json");
        assert_eq!(
            directory.symlink_metadata().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let _restore = RestoreControlDirectory(&directory);
        let mut published = false;
        let previous_umask = rustix::process::umask(rustix::fs::Mode::RUSR);
        let result = ControlEndpoint::bind_with(owner, |directory| {
            assert_eq!(path.symlink_metadata().unwrap().mode() & 0o400, 0);
            published = true;
            Ok(File::open(directory)?.sync_all()?)
        });
        rustix::process::umask(previous_umask);
        assert!(
            published,
            "bind must reach the directory sync after publishing"
        );
        let error = result.err().expect("the directory sync must fail");
        assert_eq!(
            error.downcast::<io::Error>().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            path.symlink_metadata().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    fn assert_withdraw_permission_denied(mode: u32) {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let mut endpoint = ControlEndpoint::bind(owner).unwrap();
        let path = endpoint.descriptor_path.clone();
        let directory = path.parent().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let restore = RestoreControlDirectory(directory);
        std::fs::set_permissions(directory, std::fs::Permissions::from_mode(mode)).unwrap();
        let result = endpoint.withdraw();
        drop(restore);
        assert_eq!(
            result.unwrap_err().downcast::<io::Error>().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    /// Withdrawal reports unlink permission errors and preserves the descriptor.
    #[tokio::test]
    async fn withdraw_reports_descriptor_removal_failure() {
        assert_withdraw_permission_denied(0o500);
    }

    /// Withdrawal reports lookup permission errors and preserves the descriptor.
    #[tokio::test]
    async fn withdraw_reports_descriptor_lookup_failure() {
        assert_withdraw_permission_denied(0o600);
    }

    /// Drop reports one diagnostic and leaves the result alone even if stderr is broken.
    #[tokio::test]
    async fn drop_reports_withdraw_failure_with_best_effort_stderr() {
        const MARKER: &str = "RRX_ENDPOINT_STDERR_TEST_CHILD";
        if let Some(mode) = std::env::var_os(MARKER) {
            let dir = tempfile::tempdir().unwrap();
            let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
            let endpoint = ControlEndpoint::bind(owner).unwrap();
            let path = endpoint.descriptor_path.clone();
            let directory = path.parent().unwrap();
            let restore = RestoreControlDirectory(directory);
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o500)).unwrap();
            if mode == "broken" {
                let (reader, writer) = io::pipe().unwrap();
                drop(reader);
                rustix::stdio::dup2_stderr(&writer).unwrap();
                assert_eq!(
                    io::stderr().write_all(b"probe").unwrap_err().kind(),
                    io::ErrorKind::BrokenPipe
                );
            }
            drop(endpoint);
            drop(restore);
            assert!(path.is_file());
            return;
        }

        let command = |mode| {
            child_test(
                "cli::endpoint::tests::drop_reports_withdraw_failure_with_best_effort_stderr",
                MARKER,
                mode,
            )
        };
        let output = rrx_spawn_hygiene::output_std(command("captured")).unwrap();
        assert_child_passed(&output);
        let stderr = std::str::from_utf8(&output.stderr).unwrap();
        let lines: Vec<_> = stderr.lines().collect();
        assert_eq!(lines.len(), 1, "{stderr}");
        assert!(stderr.ends_with('\n'), "{stderr:?}");
        assert!(
            lines[0]
                .strip_prefix("rrx: control descriptor not removed: ")
                .is_some_and(|reason| !reason.is_empty()),
            "{stderr}"
        );

        let output = rrx_spawn_hygiene::output_std(command("broken")).unwrap();
        assert_child_passed(&output);
    }

    #[tokio::test]
    async fn missing_or_symlinked_discovery_refuses_without_creating_state() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.db");
        assert!(connect(&missing).await.is_err());
        assert!(!missing.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let endpoint = ControlEndpoint::bind(owner.clone()).unwrap();
        let path = endpoint.descriptor_path.clone();
        let bytes = std::fs::read(&path).unwrap();
        drop(endpoint);
        let target = dir.path().join("descriptor-target");
        std::fs::write(&target, &bytes).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(connect(owner.state_path()).await.is_err());
        assert!(ControlEndpoint::bind(owner.clone()).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), bytes);
        assert!(path.symlink_metadata().unwrap().file_type().is_symlink());
    }

    #[test]
    fn actual_fifo_descriptor_refuses_connect_drop_and_stale_bind_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let owner = RuntimeOwner::open(&dir.path().join("state.db")).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let endpoint = runtime.block_on(async { ControlEndpoint::bind(owner.clone()).unwrap() });
        let path = endpoint.descriptor_path.clone();
        std::fs::remove_file(&path).unwrap();
        // rustix::mkfifoat is not exposed on Apple targets. The standard OS
        // fixture utility creates only this test-owned FIFO, without shell eval.
        assert!(
            rrx_spawn_hygiene::status_std({
                let mut command = std::process::Command::new("/usr/bin/mkfifo");
                command.args(["-m", "600"]).arg(&path);
                command
            })
            .unwrap()
            .success()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        // The watchdog belongs to the actual caller. A wrong open may block this
        // detached thread, but cannot prevent the test's assertion from failing.
        // Its lifetime does not certify interruption of a filesystem syscall.
        std::thread::spawn(move || {
            let refused = runtime.block_on(connect(owner.state_path())).is_err();
            drop(endpoint);
            let preserved = path.symlink_metadata().unwrap().file_type().is_fifo();
            let stale_refused = runtime.block_on(async { ControlEndpoint::bind(owner).is_err() });
            let _ = tx.send((refused, preserved, stale_refused));
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2))
                .expect("actual FIFO discovery/Drop/stale bind blocked"),
            (true, true, true)
        );
    }
}
