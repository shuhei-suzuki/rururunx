use super::*;

/// Test builds allow more time for death confirmation on loaded hosts.
#[test]
fn death_confirmation_uses_test_build_bound() {
    assert_eq!(PRODUCTION_DEATH_BOUND, Duration::from_secs(2));
    assert_eq!(death_confirmation_bound(false), PRODUCTION_DEATH_BOUND);
    assert_eq!(death_confirmation_bound(true), Duration::from_secs(60));
    assert_eq!(DEATH_CONFIRMATION_BOUND, death_confirmation_bound(true));
}

/// Last-output validation preserves failures, requires Codex success evidence, and retains prior issues.
#[test]
fn f_w4_last_output_rule() {
    use ProviderOutcome::{Limit, Other, Success};
    for codex in [true, false] {
        for (classified, last, expected, expected_issue) in [
            (
                Success,
                LastOutput::Missing,
                Other,
                Some("last_output_invalid"),
            ),
            (Success, LastOutput::Present, Success, None),
            (
                Success,
                LastOutput::Invalid,
                Other,
                Some("last_output_invalid"),
            ),
            (Limit, LastOutput::Missing, Limit, None),
            (Limit, LastOutput::Present, Limit, None),
            (
                Limit,
                LastOutput::Invalid,
                Other,
                Some("last_output_invalid"),
            ),
            (Other, LastOutput::Missing, Other, None),
            (Other, LastOutput::Present, Other, None),
            (
                Other,
                LastOutput::Invalid,
                Other,
                Some("last_output_invalid"),
            ),
        ] {
            for issue in [None, Some("timeout"), Some("last_output_invalid")] {
                let expected = if issue.is_some() {
                    (Other, issue)
                } else if codex {
                    (expected, expected_issue)
                } else {
                    (classified, None)
                };
                assert_eq!(
                    apply_last_output(classified, codex, issue, last),
                    expected,
                    "{classified:?} / codex={codex} / {issue:?} / {last:?}"
                );
            }
        }
    }
}

/// A platform orphan prevents the production death discovery from accepting an empty cookie scan.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn he05_platform_death_refused() {
    host_platform_discovery(false).await;
}

/// Short-lived unrelated platform descendants clear through independent bounded scans.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn he07_short_lived_platform() {
    host_platform_discovery(true).await;
}

/// A recorded birth mismatch refuses confirmation before the owned leader can be reaped.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn leader_birth_mismatch() {
    for mismatch in [false, true] {
        let launch = rrx_process_tracker::launch_mark().unwrap();
        let value = format!("birth-match-fixture-{}", std::process::id());
        let cookie = rrx_process_tracker::Cookie::new(&value).unwrap();
        let mut command = tokio::process::Command::new("/usr/bin/perl");
        command
            .args(["-e", "$|=1; print 'r'; sleep 30"])
            .env("RRX_PROCESS_COOKIE", &value)
            .process_group(0)
            .kill_on_drop(true)
            .stdout(std::process::Stdio::piped());
        let mut child = rrx_spawn_hygiene::spawn_tokio(command).unwrap();
        let mut ready = [0];
        child
            .stdout
            .take()
            .unwrap()
            .read_exact(&mut ready)
            .await
            .unwrap();
        assert_eq!(&ready, b"r");
        let mut birth = rrx_process_tracker::owned_test_leader(child.id().unwrap(), &cookie)
            .unwrap()
            .birth;
        if mismatch {
            birth.0 += 1;
        }
        let process =
            ProcessGroup::new(child, Arc::new(std::sync::atomic::AtomicBool::new(true))).unwrap();
        let result = confirm_death(process, &value, &launch, Some(birth), true).await;
        assert_eq!(result.is_err(), mismatch);
        if let Ok(receipt) = result {
            assert!(receipt.evidence.launch_checked && receipt.evidence.leader_birth_matched);
        }
    }
}

#[cfg(target_os = "macos")]
async fn host_platform_discovery(short: bool) {
    let launch = rrx_process_tracker::launch_mark().unwrap();
    let value = format!("he-death-cookie-{}-{}", std::process::id(), u8::from(short));
    let mut command = tokio::process::Command::new("/usr/bin/perl");
    command.arg("-e").arg(if short {
        "$|=1; use POSIX; if (fork) { exit } POSIX::setsid(); if (fork) { exit } print \"$$\\n\"; close STDOUT; select undef,undef,undef,0.3;"
    } else {
        "$|=1; use POSIX; if (fork) { exit } POSIX::setsid(); print \"$$\\n\"; close STDOUT; sleep 30"
    }).process_group(0).stdout(std::process::Stdio::piped()).kill_on_drop(true);
    if !short {
        command.env("RRX_PROCESS_COOKIE", &value);
    } else {
        command.env_remove("RRX_PROCESS_COOKIE");
    }
    let mut leader = rrx_spawn_hygiene::spawn_tokio(command).unwrap();
    let mut line = String::new();
    use tokio::io::AsyncBufReadExt;
    tokio::io::BufReader::new(leader.stdout.take().unwrap())
        .read_line(&mut line)
        .await
        .unwrap();
    let pid = line.trim().parse::<u32>().unwrap();
    let cookie = Arc::new(rrx_process_tracker::Cookie::new(&value).unwrap());
    let birth = rrx_process_tracker::owned_test_leader(pid, &cookie)
        .unwrap()
        .birth;
    leader.wait().await.unwrap();
    // The short-lived orphan must clear under host load. The refusal case
    // must finish while its 30-second orphan is still alive.
    let bound = if short {
        DEATH_CONFIRMATION_BOUND
    } else {
        PRODUCTION_DEATH_BOUND
    };
    let deadline = Instant::now() + bound;
    let result = discover_death(deadline, || {
        let cookie = cookie.clone();
        let launch = launch.clone();
        async move {
            Ok(tokio::task::spawn_blocking(move || {
                rrx_process_tracker::discover_launched(&cookie, Default::default(), &launch)
            })
            .await??
            .into())
        }
    })
    .await;
    if short {
        let attempts = result.unwrap();
        eprintln!("HE7 discovery_attempts={attempts}");
        assert!(attempts >= 1);
    } else {
        assert_eq!(
            rrx_process_tracker::owned_test_leader(pid, &cookie)
                .unwrap()
                .birth,
            birth
        );
        rustix::process::kill_process(
            Pid::from_raw(pid as i32).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        assert!(result.is_err());
    }
}

/// Test custody consumes every admitted command bound instead of Agent defaults.
#[test]
fn b6_custody_limits() {
    let mut c = crate::execution::pipeline::tests_runner::tests::proposal("/usr/bin/true".into())
        .commands
        .remove(0);
    c.timeout_seconds = 3;
    c.drain_seconds = 2;
    c.stdout_bytes = 31;
    c.stderr_bytes = 47;
    assert_eq!(MonitorKind::Test(c).limits(), (3, 2, 31, 47));
}

/// Last-message evidence records the exact retained bytes for adoption revalidation.
#[test]
fn b5_last_receipt() {
    use std::os::unix::fs::PermissionsExt;
    for confirm in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join(if confirm { "last.json" } else { "last.md" });
        std::fs::write(&path, b"done\n").unwrap();
        let receipt = check_last(dir.path(), confirm).unwrap().unwrap();
        assert_eq!(receipt.bytes, 5);
        assert_eq!(
            receipt.sha256,
            crate::execution::pipeline::launcher::hash(b"done\n")
        );
        assert!(receipt.complete);
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o400
        );
    }
}

/// Last-output sealing refuses hardlinked evidence without chmodding its alias.
#[test]
fn b5_f1_last_hardlink() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    std::fs::write(&target, b"result").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::hard_link(&target, dir.path().join("last.md")).unwrap();
    assert!(check_last(dir.path(), false).is_err());
    assert_eq!(
        std::fs::metadata(target).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

/// Replacing last-output with a symlink after lstat cannot pass the fd open.
#[test]
fn b5_f1_last_open_race() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last.md");
    let target = dir.path().join("target");
    std::fs::write(&path, b"result").unwrap();
    let meta = std::fs::symlink_metadata(&path).unwrap();
    std::fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(open_last(&path, &meta).is_err());
}

/// Last-output chmod seals the opened inode even if the pathname changes.
#[test]
fn b5_f1_last_chmod_race() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last.md");
    let retained = dir.path().join("retained");
    std::fs::write(&path, b"result").unwrap();
    let file = open_last(&path, &std::fs::symlink_metadata(&path).unwrap()).unwrap();
    std::fs::rename(&path, &retained).unwrap();
    std::fs::write(&path, b"replacement").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    seal_last(file).unwrap();
    assert_eq!(
        std::fs::metadata(retained).unwrap().permissions().mode() & 0o777,
        0o400
    );
    assert_eq!(
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

fn discovery(limited: bool, matching_processes: usize) -> DeathDiscovery {
    let mut observation = DeathDiscovery::from(rrx_process_tracker::Discovery {
        processes: Vec::new(),
        unconfirmed: Vec::new(),
        coverage: rrx_process_tracker::Coverage {
            environment_unavailable: usize::from(limited),
            ..Default::default()
        },
    });
    observation.matching_processes = matching_processes;
    observation
}

/// Limited observations retry independently; the first complete empty scan wins.
#[tokio::test(start_paused = true)]
async fn b4_discovery_retry_complete() {
    let start = Instant::now();
    let mut scans = [discovery(true, 0), discovery(true, 0), discovery(false, 0)].into_iter();
    let attempts = discover_death(start + PRODUCTION_DEATH_BOUND, || {
        std::future::ready(Ok(scans.next().expect("unexpected extra scan")))
    })
    .await
    .unwrap();
    assert_eq!(attempts, 3);
    assert!(scans.next().is_none());
    assert!(Instant::now() >= start + DISCOVERY_RETRY_PAUSE * 2);
    let evidence = PipelineDeathEvidence {
        launch_checked: true,
        leader_birth_matched: true,
        leader_exit_observed: true,
        group_kill_delivered: true,
        leader_reaped: true,
        group_empty: true,
        discovery_complete: true,
        matching_processes: 0,
        discovery_attempts: attempts,
    };
    assert_eq!(
        serde_json::to_value(evidence).unwrap()["discovery_attempts"],
        3
    );
}

/// A match refuses proof immediately, including when that scan is limited.
#[tokio::test(start_paused = true)]
async fn b4_discovery_retry_match() {
    for matching_attempt in 1..=3 {
        for limited in [false, true] {
            let start = Instant::now();
            let mut scans = 0;
            let result = discover_death(start + PRODUCTION_DEATH_BOUND, || {
                scans += 1;
                assert!(scans <= matching_attempt, "retried after a match");
                std::future::ready(Ok(discovery(
                    scans < matching_attempt || limited,
                    usize::from(scans == matching_attempt),
                )))
            })
            .await;
            assert!(result.is_err());
            assert_eq!(scans, matching_attempt);
            assert!(Instant::now() < start + PRODUCTION_DEATH_BOUND);
        }
    }
}

/// A limited scan never proves death and cannot start another scan at expiry.
#[tokio::test(start_paused = true)]
async fn b4_discovery_retry_deadline() {
    let start = Instant::now();
    let deadline = start + PRODUCTION_DEATH_BOUND;
    let mut scans = 0;
    let result = discover_death(deadline, || {
        assert!(Instant::now() < deadline, "scanned past the death bound");
        scans += 1;
        std::future::ready(Ok(discovery(true, 0)))
    })
    .await;
    assert!(result.is_err());
    assert!(scans > 1);
    assert_eq!(Instant::now() - start, Duration::from_secs(2));
    assert!(
        discover_death(deadline, || async { panic!("scanned at expiry") })
            .await
            .is_err()
    );
}

/// A scan finishing at or after expiry cannot extend the shared death bound.
#[tokio::test(start_paused = true)]
async fn b4_discovery_retry_scan_bound() {
    let scan_time_at_expiry = Duration::from_secs(2);
    for scan_time in [scan_time_at_expiry, scan_time_at_expiry * 2] {
        let deadline = Instant::now() + PRODUCTION_DEATH_BOUND;
        let mut scans = 0;
        let result = discover_death(deadline, || {
            scans += 1;
            async move {
                tokio::time::sleep(scan_time).await;
                Ok(discovery(false, 0))
            }
        })
        .await;
        assert!(result.is_err());
        assert_eq!(scans, 1);
        assert_eq!(Instant::now(), deadline);
    }
}

/// Stdout overflow retains only its bounded prefix and refuses complete capture.
#[test]
fn b4_stdout_bound() {
    let mut capture = Capture::new(4, false);
    assert!(capture.append(b"abc").unwrap());
    assert!(!capture.append(b"def").unwrap());
    assert_eq!(capture.bytes, b"abcd");
    assert!(capture.truncated);
}

/// Stderr retains the exact bounded tail without growing capture files or memory.
#[test]
fn b4_stderr_tail() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut capture = Capture::new(STDERR_BYTES, true);
    capture.start(&root.join("stderr.pending")).unwrap();
    let input: Vec<u8> = (0..5 * STDERR_BYTES + 137)
        .map(|n| (n.wrapping_mul(31).wrapping_add(n / 251) % 256) as u8)
        .collect();
    let (large, rest) = input.split_at(2 * STDERR_BYTES + 19);
    for chunk in std::iter::once(large).chain(rest.chunks(STDERR_BYTES / 3 + 17)) {
        assert!(capture.append(chunk).unwrap());
        assert!(capture.tail_bytes.len() <= STDERR_BYTES);
        assert!(capture.tail_bytes.capacity() <= STDERR_BYTES);
        assert!(capture.bytes.is_empty());
        for file in std::fs::read_dir(&root).unwrap() {
            assert!(file.unwrap().metadata().unwrap().len() <= STDERR_BYTES as u64);
        }
        assert_eq!(
            std::fs::metadata(root.join("stderr.pending"))
                .unwrap()
                .len(),
            0
        );
    }
    let expected = &input[input.len() - STDERR_BYTES..];
    let evidence = capture.retain(&root, "stderr", true).unwrap();
    assert_eq!(evidence.bytes, STDERR_BYTES as u64);
    assert_eq!(evidence.sha256, format!("{:x}", Sha256::digest(expected)));
    assert_eq!(
        inspect(&root, "stderr", &evidence, STDERR_BYTES).unwrap(),
        expected
    );
    assert!(evidence.complete);
    assert!(!root.join("stderr.pending").exists());
    assert!(capture.truncated);
}

/// Both last-output names distinguish absence from aliases, oversized files, and directories.
#[test]
fn f_w4_last_output_file_states() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for confirm in [false, true] {
        let last = root.join(if confirm { "last.json" } else { "last.md" });
        assert!(check_last(root, confirm).unwrap().is_none());
        let target = root.join("target");
        symlink(&target, &last).unwrap();
        assert!(check_last(root, confirm).is_err());
        std::fs::write(&target, b"result").unwrap();
        assert!(check_last(root, confirm).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"result");
        std::fs::remove_file(&last).unwrap();
        std::fs::hard_link(&target, &last).unwrap();
        assert!(check_last(root, confirm).is_err());
        std::fs::remove_file(&last).unwrap();
        std::fs::remove_file(target).unwrap();
        std::fs::write(&last, vec![b'x'; LAST_BYTES + 1]).unwrap();
        assert!(check_last(root, confirm).is_err());
        std::fs::remove_file(&last).unwrap();
        std::fs::create_dir(&last).unwrap();
        assert!(check_last(root, confirm).is_err());
    }
}

/// Private directories require the owner's full 0700 permissions.
#[test]
fn b4_private_directory_exact_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private");
    super::super::ensure_private_directory(&path).unwrap();
    for mode in [0o500, 0o600, 0o750, 0o770] {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        let result = super::super::ensure_private_directory(&path);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err(), "accepted mode {mode:o}");
    }
    super::super::ensure_private_directory(&path).unwrap();
}

/// A poisoned Store still wakes the runtime when monitor fallback fails.
#[tokio::test]
async fn b4_monitor_poison_wakes() {
    let store = std::sync::Mutex::new(());
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _store = store.lock().unwrap();
            panic!("inject poisoned monitor fallback");
        }))
        .is_err()
    );
    let wake = Arc::new(Notify::new());
    let result = supervise_monitor(
        tokio::spawn(async { anyhow::bail!("monitor failed") }),
        wake.clone(),
        || {
            let _store = store
                .lock()
                .map_err(|_| anyhow::anyhow!("state poisoned"))?;
            Ok(())
        },
    )
    .await;
    assert!(result.unwrap_err().to_string().contains("state poisoned"));
    assert!(matches!(
        futures_util::poll!(Box::pin(wake.notified())),
        std::task::Poll::Ready(())
    ));
}

/// Retained evidence is read back only when its full digest and length agree.
#[test]
fn b4_retained_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut capture = Capture::new(4, false);
    capture.start(&root.join("pending")).unwrap();
    capture.append(b"abcd").unwrap();
    assert_eq!(std::fs::read(root.join("pending")).unwrap(), b"abcd");
    let evidence = capture.retain(&root, "stdout", true).unwrap();
    assert_eq!(inspect(&root, "stdout", &evidence, 4).unwrap(), b"abcd");
    let mut wrong = evidence;
    wrong.sha256 = "0".repeat(64);
    assert!(inspect(&root, "stdout", &wrong, 4).is_err());
}
