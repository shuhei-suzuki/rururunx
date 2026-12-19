use rrx::{adapter::*, config::Config, domain::*, state::Store};
use rustix::fs::{Mode, OFlags, open};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::{io::AsyncReadExt, net::UnixListener};
#[path = "support/legacy.rs"]
mod legacy;

struct Fixture {
    _temp: TempDir,
    request: LaunchRequest,
    store: SharedStore,
    /// The Task's genuine branch (`WorktreeManager::create`), or the forged
    /// one a negative variant binds.
    branch: String,
}
fn git(cwd: &Path, args: &[&str]) {
    let output = rrx_spawn_hygiene::output_std({
        let mut command = Command::new("git");
        command
            .args(args)
            .current_dir(cwd)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE");
        command
    })
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
impl Fixture {
    fn new() -> Self {
        Self::configured(None, false)
    }
    /// FM §8.1 L: Project and Goal rows from accepted ingress through the
    /// public route, then migrated. `None`: the genuine
    /// `WorktreeManager::create` worktree and branch. `Some(branch)` or
    /// `foreign`: a negative variant whose forged binding (a protected branch,
    /// or a foreign repository) is the refused stimulus; it is written on the
    /// legacy row through the legacy writer, as before.
    fn configured(forged: Option<&str>, foreign: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            ],
        );
        let mut project = Project::new(
            "fixture".into(),
            root.canonicalize().unwrap(),
            rrx::git::repository_identity(&root.canonicalize().unwrap(), "main").unwrap(),
            "main".into(),
        );
        let db = temp.path().join("state.sqlite3");
        Store::open(&db).unwrap().put_project(&mut project).unwrap();
        let (_, tasks) = legacy::goals(
            &db,
            vec![(
                project.id,
                "test",
                vec![(
                    "test",
                    "fake",
                    rrx::config::WorkflowClass::Standard,
                    RiskClass::R1,
                    "fake agent exits",
                )],
            )],
        )
        .remove(0);
        let mut store = Store::open(&db).unwrap();
        let mut task = tasks[0].clone();
        let (worktree, branch) = if foreign || forged.is_some() {
            let branch = forged.unwrap_or("feature/task");
            let worktree = root.join("worktree/task");
            if foreign {
                std::fs::create_dir_all(&worktree).unwrap();
                git(&worktree, &["init", "-b", branch]);
                git(
                    &worktree,
                    &[
                        "-c",
                        "user.name=Fixture",
                        "-c",
                        "user.email=fixture@example.invalid",
                        "commit",
                        "--allow-empty",
                        "-m",
                        "foreign",
                    ],
                );
            } else {
                git(
                    &root,
                    &["worktree", "add", "-b", branch, worktree.to_str().unwrap()],
                );
            }
            task.worktree = Some(worktree.canonicalize().unwrap());
            task.branch = Some(branch.into());
            store.put_task(&mut task).unwrap();
            (worktree.canonicalize().unwrap(), branch.to_owned())
        } else {
            let status = rrx::git::WorktreeManager::create(&mut store, task.id).unwrap();
            task = store.task(task.id).unwrap().unwrap();
            (status.worktree, status.branch)
        };
        let project = store.project(project.id).unwrap().unwrap();
        let scope = task.scope();
        let request = LaunchRequest {
            project,
            scope: scope.clone(),
            worktree: worktree.canonicalize().unwrap(),
            role: SessionRole::Executor,
            mode: LaunchMode::NonInteractive,
            input: PreparedInput {
                scope,
                kind: InputKind::ContextPack,
                revision: "fixture-revision".into(),
                version: 1,
                source_versions: BTreeMap::from([("rules".into(), "v1".into())]),
                payload: "prepared payload\n".into(),
            },
            environment: BTreeMap::from([
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("TASK_MARKER".into(), "project-a".into()),
            ]),
            model: None,
            effort: None,
        };
        Self {
            _temp: temp,
            request,
            store: Arc::new(Mutex::new(store)),
            branch,
        }
    }
    fn adapter(&self, script: &str) -> GenericCliAdapter {
        GenericCliAdapter::new(
            "fake".into(),
            vec![
                "/bin/sh".into(),
                "-c".into(),
                script.into(),
                "fake-agent".into(),
            ],
            self.store.clone(),
        )
        .unwrap()
    }
}
async fn finished(adapter: &dyn AgentAdapter, session: &Session) -> SessionStatus {
    let mut status = adapter.subscribe(session.into()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !status.borrow().terminal() {
            status.changed().await.unwrap();
        }
        let result = status.borrow().clone();
        if result.session.state == SessionState::Lost {
            eprintln!("native supervisor loss: {:?}", result.failure);
        }
        result
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn configured_command_receives_only_prepared_context_explicit_environment_and_task_cwd() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat; /bin/pwd; /usr/bin/env; printf 'diagnostic' >&2");
    assert_eq!(
        adapter.capabilities(),
        [Capability::Execute, Capability::NonInteractive].into()
    );
    assert_eq!(adapter.probe().unwrap().authenticated, None);
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    assert_ne!(session.id.to_string(), session.pid.unwrap().to_string());
    let status = finished(&adapter, &session).await;
    assert_eq!(status.session.state, SessionState::Exited);
    let output = String::from_utf8(status.stdout).unwrap();
    assert!(output.starts_with("prepared payload\n"));
    assert!(
        output.contains(
            fixture
                .request
                .worktree
                .canonicalize()
                .unwrap()
                .to_str()
                .unwrap()
        )
    );
    assert!(output.contains("TASK_MARKER=project-a"));
    assert!(!output.contains("HOME="));
    assert_eq!(status.stderr, b"diagnostic");
    let saved = fixture
        .store
        .lock()
        .unwrap()
        .session(session.id)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(saved.id, session.id);
    assert_eq!(saved.scope, session.scope);
    assert_eq!(saved.state, SessionState::Exited);
    assert!(
        !serde_json::to_string(&saved)
            .unwrap()
            .contains("TASK_MARKER")
    );
    let usage = adapter
        .usage((&session).into(), "implement".into(), None)
        .await
        .unwrap();
    assert_eq!(usage.input_tokens, None);
    assert_eq!(usage.cached_input_tokens, None);
    assert_eq!(usage.output_tokens, None);
    assert!(usage.missing_reason.is_some());
    fixture.store.lock().unwrap().put_usage(&usage).unwrap();
}

#[tokio::test]
async fn explicit_unsupported_operations_and_registry_preserve_provider_independence() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat");
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    finished(&adapter, &session).await;
    assert_eq!(
        adapter.attach((&session).into()).await.unwrap_err().kind,
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        adapter.resume((&session).into()).await.unwrap_err().kind,
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        adapter
            .start_native_goal(fixture.request.input.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        adapter
            .native_goal_status(NativeGoalRef {
                scope: fixture.request.scope.clone(),
                session_id: Some(session.id),
                native_ref: "unknown".into()
            })
            .await
            .unwrap_err()
            .kind,
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        adapter
            .resume_native_goal(
                NativeGoalRef {
                    scope: fixture.request.scope.clone(),
                    session_id: Some(session.id),
                    native_ref: "unknown".into()
                },
                fixture.request.input.clone()
            )
            .await
            .unwrap_err()
            .kind,
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        adapter
            .submit_approval((&session).into(), json!("APPROVE"))
            .await
            .unwrap_err()
            .kind,
        ErrorKind::UnsupportedCapability
    );
    assert_eq!(
        adapter
            .checkpoint((&session).into(), fixture.request.input.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::UnsupportedCapability
    );
    let mut interactive = fixture.request.clone();
    interactive.mode = LaunchMode::Interactive;
    assert_eq!(
        adapter.start(interactive).await.unwrap_err().kind,
        ErrorKind::UnsupportedCapability
    );
    let mut review = fixture.request.clone();
    review.role = SessionRole::Reviewer;
    review.input.kind = InputKind::ReviewBundle;
    assert_eq!(
        adapter.start(review).await.unwrap_err().kind,
        ErrorKind::UnsupportedCapability
    );
    let config: Config = toml::from_str("[agents.fake]\ncommand=['/bin/cat']").unwrap();
    let registry = AgentRegistry::from_config(&config, fixture.store.clone()).unwrap();
    assert_eq!(registry.names().collect::<Vec<_>>(), ["fake"]);
    assert!(registry.get("missing").is_err());
    assert!(
        !registry
            .get("fake")
            .unwrap()
            .capabilities()
            .contains(&Capability::NativeGoal)
    );
}

#[tokio::test]
async fn stop_reaps_child_and_descendants_and_is_idempotent() {
    let fixture = Fixture::new();
    let (adapter, session, mut descendant, _socket_dir) =
        launch_redirected_descendant(&fixture, "wait").await;
    let stopped = adapter.stop((&session).into()).await.unwrap();
    assert_eq!(stopped.session.state, SessionState::Stopped);
    assert_eq!(
        adapter.stop((&session).into()).await.unwrap().session.state,
        SessionState::Stopped
    );
    // The descendant has no timer of its own and the test keeps its connection
    // open, so EOF here comes only from group cleanup.
    let observed = tokio::task::spawn_blocking(move || read_descendant(&mut descendant))
        .await
        .unwrap();
    assert_eq!(
        observed.expect("descendant socket read failed after stop"),
        0,
        "expected EOF after stop"
    );
}

#[tokio::test]
async fn failed_launch_nonzero_exit_and_bounded_output_are_observable() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat; printf 'failure' >&2; exit 17");
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    let status = finished(&adapter, &session).await;
    assert_eq!(status.session.state, SessionState::Failed);
    assert_eq!(status.exit_code, Some(17));
    let missing = GenericCliAdapter::new(
        "fake".into(),
        vec!["/no/such/agent".into()],
        fixture.store.clone(),
    )
    .unwrap();
    assert_eq!(
        missing
            .start(fixture.request.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::ExecutableMissing
    );
    let adapter = fixture.adapter("/bin/cat; /usr/bin/yes x | /usr/bin/head -c 200000; /usr/bin/yes y | /usr/bin/head -c 200000 >&2");
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    let status = finished(&adapter, &session).await;
    assert_eq!(status.session.state, SessionState::Exited);
    assert_eq!(status.stdout.len(), 65536);
    assert_eq!(status.stderr.len(), 65536);
    assert!(status.stdout_truncated && status.stderr_truncated);
}

#[tokio::test]
async fn project_goal_task_context_cwd_branch_and_lock_boundaries_fail_closed() {
    let fixture = Fixture::new();
    let other = Fixture::new();
    let adapter = fixture.adapter("/bin/cat");
    let mut foreign = fixture.request.clone();
    foreign.input.scope = other.request.scope.clone();
    assert_eq!(
        adapter.start(foreign).await.unwrap_err().kind,
        ErrorKind::OwnershipMismatch
    );
    let mut foreign = fixture.request.clone();
    foreign.worktree = other.request.worktree;
    assert_eq!(
        adapter.start(foreign).await.unwrap_err().kind,
        ErrorKind::OwnershipMismatch
    );
    let mut foreign = fixture.request.clone();
    foreign.scope.task_id = Some(TaskId::new());
    foreign.input.scope = foreign.scope.clone();
    assert!(adapter.start(foreign).await.is_err());
    let mut forged = fixture.request.clone();
    forged
        .environment
        .insert("GIT_DIR".into(), "/foreign".into());
    assert_eq!(
        adapter.start(forged).await.unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    let mut lock = Record::new(
        fixture.request.scope.clone(),
        RecordKind::WorktreeLock,
        json!({"active":true,"revision":"fixture","worktree":fixture.request.worktree,"branch":fixture.branch,"reason":"review"}),
    );
    fixture.store.lock().unwrap().put_record(&mut lock).unwrap();
    assert!(adapter.start(fixture.request.clone()).await.is_err());
    lock.data["active"] = json!(false);
    fixture.store.lock().unwrap().put_record(&mut lock).unwrap();
    git(&fixture.request.worktree, &["checkout", "-b", "unexpected"]);
    assert_eq!(
        adapter
            .start(fixture.request.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::OwnershipMismatch
    );
    let session = fixture
        .store
        .lock()
        .unwrap()
        .records(&fixture.request.scope, RecordKind::Session)
        .unwrap()
        .last()
        .unwrap()
        .data
        .clone();
    assert_eq!(session["state"], "FAILED");
    git(&fixture.request.worktree, &["checkout", &fixture.branch]);
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    finished(&adapter, &session).await;
    let reference = SessionRef {
        execution: None,
        id: session.id,
        scope: other.request.scope,
    };
    assert_eq!(
        adapter.status(reference.clone()).await.unwrap_err().kind,
        ErrorKind::OwnershipMismatch
    );
    assert_eq!(
        adapter.stop(reference.clone()).await.unwrap_err().kind,
        ErrorKind::OwnershipMismatch
    );
    assert_eq!(
        adapter.attach(reference).await.unwrap_err().kind,
        ErrorKind::UnsupportedCapability
    );
    let fresh = fixture.adapter("/bin/cat");
    assert_eq!(
        fresh.status((&session).into()).await.unwrap_err().kind,
        ErrorKind::SessionLost
    );
}

#[tokio::test]
async fn separate_projects_run_concurrently_without_environment_or_context_reuse() {
    let a = Fixture::new();
    let b = Fixture::new();
    let aa = a.adapter("/bin/cat; printf '%s' \"$TASK_MARKER\"");
    let ba = b.adapter("/bin/cat; printf '%s' \"$TASK_MARKER\"");
    let mut rb = b.request.clone();
    rb.environment
        .insert("TASK_MARKER".into(), "project-b".into());
    rb.input.payload = "only-b\n".into();
    let (sa, sb) = tokio::join!(aa.start(a.request.clone()), ba.start(rb));
    let sa = sa.unwrap();
    let sb = sb.unwrap();
    let (aout, bout) = tokio::join!(finished(&aa, &sa), finished(&ba, &sb));
    assert_eq!(aout.stdout, b"prepared payload\nproject-a");
    assert_eq!(bout.stdout, b"only-b\nproject-b");
    assert_ne!(sa.scope.project_id, sb.scope.project_id);
    assert_ne!(sa.id, sb.id);
}

#[tokio::test]
async fn foreign_git_repository_inside_namespace_detached_and_protected_branches_are_rejected() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat");
    let mut forged = fixture.request.clone();
    forged.project.base_branch = "forged".into();
    assert!(adapter.start(forged).await.is_err());
    git(&fixture.request.worktree, &["checkout", "--detach"]);
    assert_eq!(
        adapter
            .start(fixture.request.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::OwnershipMismatch
    );
    git(&fixture.request.worktree, &["checkout", &fixture.branch]);
    let protected = Fixture::configured(Some("master"), false);
    assert_eq!(
        protected
            .adapter("/bin/cat")
            .start(protected.request.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::OwnershipMismatch
    );
    let foreign = Fixture::configured(None, true);
    assert_eq!(
        foreign
            .adapter("/bin/cat")
            .start(foreign.request.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::OwnershipMismatch
    );
}

#[tokio::test]
async fn immediate_stop_and_adapter_drop_do_not_leave_running_children() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("sleep 60");
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    assert_eq!(
        adapter.stop((&session).into()).await.unwrap().session.state,
        SessionState::Stopped
    );
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    let mut events = adapter.subscribe((&session).into()).unwrap();
    drop(adapter);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !events.borrow().terminal() {
            events.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(events.borrow().session.state, SessionState::Stopped);
}

/// Reads one byte or EOF from the descendant's connection, rejecting success
/// observed at or after the deadline. An interrupted read retries only while
/// time remains, checked again just before the retry.
///
/// The launch helper already set the full timeout on the connection. macOS
/// refuses `SO_RCVTIMEO` with EINVAL once the peer has shut the connection
/// down, so the retry can read EOF using the existing socket timeout.
fn read_descendant(descendant: &mut UnixStream) -> io::Result<usize> {
    read_descendant_until(descendant, Instant::now() + DESCENDANT_READ_TIMEOUT)
}

fn read_descendant_until(descendant: &mut UnixStream, deadline: Instant) -> io::Result<usize> {
    loop {
        match descendant.read(&mut [0]) {
            Ok(_) if Instant::now() >= deadline => return Err(io::ErrorKind::TimedOut.into()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                match descendant.set_read_timeout(Some(remaining)) {
                    Err(error) if error.kind() != io::ErrorKind::InvalidInput => {
                        return Err(error);
                    }
                    _ => {}
                }
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
            result => return result,
        }
    }
}

/// EOF observed after a deadline that had already passed is a timeout.
#[test]
fn descendant_eof_after_a_passed_deadline_times_out() {
    let (mut descendant, peer) = UnixStream::pair().unwrap();
    let deadline = Instant::now();
    drop(peer);

    let error = read_descendant_until(&mut descendant, deadline).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}

/// EOF that arrives only after the deadline is rejected, even when the read
/// starts before it.
#[test]
fn descendant_eof_arriving_after_the_deadline_is_rejected() {
    let (mut descendant, peer) = UnixStream::pair().unwrap();
    descendant
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_millis(200);
    // The peer closes only once the deadline has passed, however the threads
    // are scheduled, so any EOF is observed at or after the deadline.
    let closer = std::thread::spawn(move || {
        while Instant::now() < deadline {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
        drop(peer);
    });

    let result = read_descendant_until(&mut descendant, deadline);
    closer.join().unwrap();
    // The property is that no success is accepted after the deadline. The
    // error kind depends on scheduling: a closer delayed past the socket
    // timeout ends the read with WouldBlock instead of TimedOut.
    result.unwrap_err();
}

const DESCENDANT_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// The returned `TempDir` holds the socket path; dropping it removes the path,
/// so callers keep it until the end of the test.
async fn launch_redirected_descendant(
    fixture: &Fixture,
    leader_finish: &str,
) -> (GenericCliAdapter, Session, UnixStream, TempDir) {
    // A short /tmp path keeps the socket under the 104-byte macOS sun_path
    // limit even when TMPDIR is long; owner-only mode keeps other users from
    // connecting in place of the descendant.
    let socket_dir = tempfile::Builder::new()
        .prefix("rrx-a-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let socket = socket_dir.path().join("d.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let mut request = fixture.request.clone();
    request
        .environment
        .insert("FIXTURE_SOCKET".into(), socket.to_str().unwrap().into());
    // The background process reports readiness, then exits only when killed or
    // when the test closes its connection (EOF), so dropping the connection on
    // a failed test still ends it. It has no timer of its own: a self-imposed
    // deadline could close the socket and stand in for group cleanup.
    let adapter = fixture.adapter(&format!(
        r#"
/bin/cat
/usr/bin/perl -MIO::Socket::UNIX -e '
    my $socket = IO::Socket::UNIX->new(Peer => $ENV{{FIXTURE_SOCKET}}) or die $!;
    $socket->autoflush(1);
    print {{$socket}} "R" or die $!;
    sysread($socket, my $release, 1);
' </dev/null >/dev/null 2>&1 &
{leader_finish}
"#
    ));
    let session = adapter.start(request).await.unwrap();
    let connection = tokio::time::timeout(Duration::from_secs(5), async {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut ready = [0];
        stream.read_exact(&mut ready).await.unwrap();
        assert_eq!(&ready, b"R", "unexpected fixture readiness byte");
        stream.into_std().unwrap()
    })
    .await
    .expect("fixture descendant did not connect");
    connection.set_nonblocking(false).unwrap();
    connection
        .set_read_timeout(Some(DESCENDANT_READ_TIMEOUT))
        .unwrap();
    (adapter, session, connection, socket_dir)
}

/// The two-second EOF observation starts after releasing the leader with persistence blocked.
/// Saving follows reaping because the terminal state depends on the reaped exit status.
#[tokio::test]
async fn natural_exit_cleans_redirected_background_descendants_before_terminal_persistence() {
    let fixture = Fixture::new();
    let exit_gate = fixture.request.worktree.join("leader-exit");
    assert!(
        rrx_spawn_hygiene::status_std({
            let mut command = Command::new("/usr/bin/mkfifo");
            command.args(["-m", "600"]).arg(&exit_gate);
            command
        })
        .unwrap()
        .success()
    );
    // Keep a read end open so we can open and write the gate without blocking,
    // even if the shell has yet to open its own read end.
    let flags = OFlags::NONBLOCK | OFlags::CLOEXEC;
    let _gate_reader = open(&exit_gate, OFlags::RDONLY | flags, Mode::empty()).unwrap();
    let mut gate_writer =
        File::from(open(&exit_gate, OFlags::WRONLY | flags, Mode::empty()).unwrap());
    let (adapter, session, mut descendant, _socket_dir) =
        launch_redirected_descendant(&fixture, "IFS= read -r release < leader-exit").await;
    let store = fixture.store.clone();
    let observed = tokio::task::spawn_blocking(move || -> std::io::Result<usize> {
        // Hold save_session's Store lock before letting the leader exit. EOF must
        // arrive while terminal persistence is still blocked on this lock.
        let _save_blocked = store.lock().unwrap();
        gate_writer
            .write_all(b"\n")
            .expect("failed to release the leader");
        read_descendant(&mut descendant)
    })
    .await
    .unwrap();
    assert_eq!(
        observed.expect("descendant socket read failed while terminal persistence was blocked"),
        0,
        "expected EOF before terminal persistence"
    );
    let status = finished(&adapter, &session).await;
    assert_eq!(status.session.state, SessionState::Exited);
    assert_eq!(
        fixture
            .store
            .lock()
            .unwrap()
            .session(session.id)
            .unwrap()
            .unwrap()
            .0
            .state,
        SessionState::Exited
    );
}

#[tokio::test]
async fn concurrent_snapshot_updates_are_not_overwritten_and_identity_survives_reopen() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat; sleep 60");
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    {
        let mut store = fixture.store.lock().unwrap();
        let (mut newer, version) = store.session(session.id).unwrap().unwrap();
        newer.state = SessionState::Lost;
        newer.recovery["operator_note"] = json!("verify process death");
        store.put_session(&newer, version).unwrap();
    }
    let status = adapter.stop((&session).into()).await.unwrap();
    assert!(status.failure.unwrap().contains("changed concurrently"));
    let reopened = Arc::new(Mutex::new(
        Store::open(&fixture._temp.path().join("state.sqlite3")).unwrap(),
    ));
    let saved = reopened
        .lock()
        .unwrap()
        .session(session.id)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(saved.id, session.id);
    assert_eq!(saved.scope, session.scope);
    assert_eq!(saved.state, SessionState::Lost);
    assert_eq!(saved.recovery["operator_note"], "verify process death");
    let restarted =
        GenericCliAdapter::new("fake".into(), vec!["/bin/cat".into()], reopened).unwrap();
    assert_eq!(
        restarted.status((&session).into()).await.unwrap_err().kind,
        ErrorKind::SessionLost
    );
}

#[tokio::test]
async fn large_unread_stdin_is_failed() {
    // Cancellation before/after an actual Git spawn is deterministically covered
    // by git_owner::tests::actual_generic_launch_drop_distinguishes_admitted_from_live_git.
    // The first Pending poll alone cannot prove that the independent owner spawned.
    let fixture = Fixture::new();
    let adapter = fixture.adapter("exit 0");
    let mut request = fixture.request.clone();
    request.input.payload = "x".repeat(2 * 1024 * 1024);
    let session = adapter.start(request).await.unwrap();
    let status = finished(&adapter, &session).await;
    assert_eq!(status.session.state, SessionState::Failed);
    assert!(status.failure.unwrap().contains("stdin"));
}

#[tokio::test]
async fn terminal_retention_is_bounded_and_output_can_be_released() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat");
    let first = adapter.start(fixture.request.clone()).await.unwrap();
    finished(&adapter, &first).await;
    let mut last = first.clone();
    for _ in 0..33 {
        last = adapter.start(fixture.request.clone()).await.unwrap();
        finished(&adapter, &last).await;
    }
    assert_eq!(
        adapter.status((&first).into()).await.unwrap_err().kind,
        ErrorKind::SessionLost
    );
    adapter.release((&last).into()).unwrap();
    assert_eq!(
        adapter.status((&last).into()).await.unwrap_err().kind,
        ErrorKind::SessionLost
    );
    assert_eq!(
        fixture
            .store
            .lock()
            .unwrap()
            .session(first.id)
            .unwrap()
            .unwrap()
            .0
            .state,
        SessionState::Exited
    );
}

#[tokio::test]
async fn executable_symlink_keeps_configured_argv_zero_and_terminal_goal_cannot_launch() {
    let fixture = Fixture::new();
    let alias = fixture._temp.path().join("fake-shell");
    std::os::unix::fs::symlink("/bin/sh", &alias).unwrap();
    let adapter = GenericCliAdapter::new(
        "fake".into(),
        vec![
            alias.to_str().unwrap().into(),
            "-c".into(),
            "/bin/cat; printf '%s' \"$0\"".into(),
        ],
        fixture.store.clone(),
    )
    .unwrap();
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    let status = finished(&adapter, &session).await;
    assert!(String::from_utf8_lossy(&status.stdout).ends_with(alias.to_str().unwrap()));
    // FM D5: a Goal pause is impossible on legacy rows (S4). Its half is the
    // S4-W refusal with the Goal unchanged (§8.3); the inactive-parent launch
    // refusal is kept through the legitimate Task-level change: the Task
    // made terminal through the legacy writer.
    {
        let mut store = fixture.store.lock().unwrap();
        let before = store
            .goal(fixture.request.scope.goal_id.unwrap())
            .unwrap()
            .unwrap();
        let mut goal = before.clone();
        goal.state = GoalState::Paused;
        let refused = store.put_goal(&mut goal).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("Goal changes require trusted typed control ingress"),
            "{refused:#}"
        );
        let after = store.goal(before.id).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(&after).unwrap(),
            serde_json::to_value(&before).unwrap()
        );
        let mut task = store
            .task(fixture.request.scope.task_id.unwrap())
            .unwrap()
            .unwrap();
        task.state = TaskState::Cancelled;
        store.put_task(&mut task).unwrap();
    }
    assert_eq!(
        adapter
            .start(fixture.request.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::InvalidInput
    );
}

#[test]
fn runtime_shutdown_terminates_native_group_and_preserves_uncertain_reservation() {
    let fixture = Fixture::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_adapter, session, mut descendant, _socket_dir) =
        runtime.block_on(launch_redirected_descendant(&fixture, "wait"));
    drop(runtime);
    assert_eq!(
        read_descendant(&mut descendant)
            .expect("descendant socket read failed after runtime shutdown"),
        0,
        "expected EOF after runtime shutdown"
    );
    assert_eq!(
        fixture
            .store
            .lock()
            .unwrap()
            .session(session.id)
            .unwrap()
            .unwrap()
            .0
            .state,
        SessionState::Running
    );
}

#[tokio::test]
async fn atomic_starting_reservation_excludes_duplicate_executor_and_review_acquisition() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat; sleep 60");
    let (left, right) = tokio::join!(
        adapter.start(fixture.request.clone()),
        adapter.start(fixture.request.clone())
    );
    assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
    let (session, rejected) = match (left, right) {
        (Ok(session), Err(error)) | (Err(error), Ok(session)) => (session, error),
        _ => unreachable!("one executor is reserved"),
    };
    assert_eq!(rejected.kind, ErrorKind::StateConflict);
    let mut lock = Record::new(
        fixture.request.scope.clone(),
        RecordKind::WorktreeLock,
        json!({"active":true,"revision":"fixture","worktree":fixture.request.worktree.canonicalize().unwrap(),"branch":fixture.branch,"reason":"review race"}),
    );
    assert!(fixture.store.lock().unwrap().put_record(&mut lock).is_err());
    adapter.stop((&session).into()).await.unwrap();
    fixture.store.lock().unwrap().put_record(&mut lock).unwrap();
    assert_eq!(
        adapter
            .start(fixture.request.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Locked
    );
}

#[tokio::test]
async fn lost_executor_keeps_worktree_reserved_until_explicit_verified_dead_resolution() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat; sleep 60");
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    adapter.stop((&session).into()).await.unwrap();
    let mut store = fixture.store.lock().unwrap();
    let (mut snapshot, version) = store.session(session.id).unwrap().unwrap();
    snapshot.state = SessionState::Lost;
    let version = store.put_session(&snapshot, version).unwrap();
    let mut lock = Record::new(
        fixture.request.scope.clone(),
        RecordKind::WorktreeLock,
        json!({"active":true,"revision":"fixture","worktree":fixture.request.worktree.canonicalize().unwrap(),"branch":fixture.branch,"reason":"uncertain process"}),
    );
    assert!(store.put_record(&mut lock).is_err());
    snapshot.state = SessionState::Stopped;
    snapshot.recovery["verified_dead"] = json!(true);
    store.put_session(&snapshot, version).unwrap();
    store.put_record(&mut lock).unwrap();
}

#[tokio::test]
async fn blocked_project_rejects_new_launch_and_allows_owned_native_stop() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("/bin/cat; sleep 60");
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    {
        let mut store = fixture.store.lock().unwrap();
        let mut project = store.project(session.scope.project_id).unwrap().unwrap();
        project.state = ProjectState::Blocked;
        project.blocked_reason = Some("source unavailable fixture".into());
        store.put_project(&mut project).unwrap();
    }
    assert_eq!(
        adapter
            .start(fixture.request.clone())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::InvalidInput
    );
    let stopped = adapter.stop((&session).into()).await.unwrap();
    assert_eq!(stopped.session.state, SessionState::Stopped);
    let store = fixture.store.lock().unwrap();
    let (persisted, _) = store.session(session.id).unwrap().unwrap();
    assert_eq!(persisted.state, SessionState::Stopped);
    assert_eq!(persisted.recovery, session.recovery);
    assert_eq!(persisted.native_ref, session.native_ref);
    assert_eq!(
        store
            .records(&session.scope, RecordKind::Session)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn agent_git_configuration_does_not_override_runtime_ownership_preflight() {
    let fixture = Fixture::new();
    let home = fixture._temp.path().join("agent-home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join(".gitconfig"), "[deliberately invalid config\n").unwrap();
    rrx::git::WorktreeManager::status(
        &fixture.store.lock().unwrap(),
        fixture.request.scope.task_id.unwrap(),
    )
    .unwrap();
    let mut request = fixture.request.clone();
    request
        .environment
        .insert("HOME".into(), home.to_str().unwrap().into());
    let adapter = fixture.adapter("/bin/cat");
    let session = adapter.start(request).await.unwrap();
    assert_eq!(
        finished(&adapter, &session).await.session.state,
        SessionState::Exited
    );
}

#[tokio::test]
async fn generic_terminal_status_matches_persisted_owned_session_before_return() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter("cat >/dev/null");
    let session = adapter.start(fixture.request.clone()).await.unwrap();
    let final_event = finished(&adapter, &session).await;
    let status = adapter.status((&session).into()).await.unwrap();
    let saved = fixture
        .store
        .lock()
        .unwrap()
        .session(session.id)
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(status.session.state, SessionState::Exited);
    assert_eq!(status.exit_code, Some(0));
    assert_eq!(
        serde_json::to_value(&status.session).unwrap(),
        serde_json::to_value(saved).unwrap()
    );
    assert_eq!(
        serde_json::to_value(status.session).unwrap(),
        serde_json::to_value(final_event.session).unwrap()
    );
}
