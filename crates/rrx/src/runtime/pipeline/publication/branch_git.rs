use crate::{
    execution::{
        pipeline::{
            PipelineGit, SecretScanner, ensure_private_directory, review_snapshot::object_id,
        },
        process::{OwnedProcess, bounded_read},
        valid_oid,
    },
    runtime::control::{PipelinePrPlan, valid_github_repository},
};
use anyhow::{Context, Result, ensure};
use std::{path::Path, process::Stdio, time::Duration};

const OBJECT_LIMIT: usize = 100_000;
const OBJECT_BYTES: usize = 4 * 1024 * 1024;
const BATCH_BYTES: usize = 64 * 1024 * 1024;
const GET_CREDENTIAL: &str = r#"credential.https://github.com.helper=!f() { if test "$1" = get; then "$RRX_GITHUB_CLI" auth git-credential get; fi; }; f"#;

pub(super) struct PreparedPush {
    // Hold the isolated local configuration until Git has finished.
    _directory: tempfile::TempDir,
    command: tokio::process::Command,
}

impl PreparedPush {
    pub(super) async fn new(
        source: &PipelineGit,
        private_root: &Path,
        gh: &Path,
        plan: &PipelinePrPlan,
    ) -> Result<Self> {
        let head = &plan.completion.head;
        let base = &plan.base_commit;
        ensure!(
            head.len() == 40
                && base.len() == 40
                && valid_oid(head)
                && valid_oid(base)
                && plan.head_branch == format!("rrx/goal/{}", plan.source.goal)
                && valid_github_repository(&plan.source.repository),
            "invalid publication refs or repository"
        );
        ensure_private_directory(private_root)?;
        let directory = tempfile::Builder::new()
            .prefix("push-")
            .tempdir_in(private_root)?;
        let root = directory.path();
        let mut init = git(root)?;
        init.args(["init", "--bare", "--template=", "--object-format=sha1"]);
        run(init).await?;
        let objects = source.publication_objects()?;
        let alternate = objects.to_str().context("Git object directory encoding")?;
        ensure!(
            !alternate.chars().any(char::is_control),
            "Git object directory spelling"
        );
        std::fs::write(
            root.join("objects/info/alternates"),
            format!("{alternate}\n"),
        )?;
        verify_new_objects(source, base, head).await?;
        let [lease, destination, refspec] =
            create_branch_args(&plan.source.repository, &plan.head_branch, head);
        let mut command = git(root)?;
        command.env("RRX_GITHUB_CLI", gh).args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "http.followRedirects=false",
            "-c",
            "http.sslVerify=true",
            "-c",
            "credential.helper=",
            "-c",
            GET_CREDENTIAL,
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            &lease,
            "--",
            &destination,
            &refspec,
        ]);
        Ok(Self {
            _directory: directory,
            command,
        })
    }

    pub(super) async fn send(self) -> Result<()> {
        run(self.command).await
    }
}

fn create_branch_args(repository: &str, branch: &str, oid: &str) -> [String; 3] {
    let destination = format!("refs/heads/{branch}");
    [
        format!("--force-with-lease={destination}:"),
        format!("https://github.com/{repository}.git"),
        format!("{oid}:{destination}"),
    ]
}

fn git(root: &Path) -> Result<tokio::process::Command> {
    let home = std::env::var_os("HOME").context("HOME unavailable")?;
    ensure!(Path::new(&home).is_absolute(), "invalid Git HOME");
    let mut command = tokio::process::Command::new("/usr/bin/git");
    command
        .current_dir(root)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_DIR", root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .args([
            "--no-replace-objects",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "maintenance.auto=false",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

async fn run(command: tokio::process::Command) -> Result<()> {
    let mut child = OwnedProcess::spawn(command)?;
    let stdout = child.child.stdout.take().context("Git stdout missing")?;
    let stderr = child.child.stderr.take().context("Git stderr missing")?;
    let observed = tokio::time::timeout(Duration::from_secs(15), async {
        let (_, _, ()) = tokio::try_join!(
            bounded_read(stdout, 64 * 1024),
            bounded_read(stderr, 64 * 1024),
            child.exited()
        )?;
        Ok::<_, anyhow::Error>(())
    })
    .await;
    let receipt = child.stop_and_reap_probe().await?;
    ensure!(
        receipt.status.success() && receipt.group_error.is_none(),
        "Git publication command failed"
    );
    observed.context("Git publication deadline elapsed")?
}

async fn verify_new_objects(git: &PipelineGit, base: &str, head: &str) -> Result<()> {
    let excluded = format!("^{base}");
    let inventory = git
        .run(&[
            "rev-list",
            "--objects",
            "--no-object-names",
            head,
            &excluded,
            "--",
        ])
        .await?;
    let inventory_text = std::str::from_utf8(&inventory)?;
    let oids = inventory_text.lines().collect::<Vec<_>>();
    ensure!(
        (1..=OBJECT_LIMIT).contains(&oids.len())
            && oids.contains(&head)
            && inventory.last() == Some(&b'\n')
            && oids.iter().all(|oid| oid.len() == 40 && valid_oid(oid)),
        "invalid publication object inventory"
    );
    let batch = git
        .invoke(
            &["cat-file", "--batch"],
            &inventory,
            None,
            false,
            BATCH_BYTES,
        )
        .await?;
    check_objects(&oids, &batch)
}

fn check_objects(oids: &[&str], mut records: &[u8]) -> Result<()> {
    for oid in oids {
        let end = records
            .iter()
            .position(|b| *b == b'\n')
            .context("publication object header missing")?;
        let mut header = std::str::from_utf8(&records[..end])?.split(' ');
        ensure!(
            header.next() == Some(*oid),
            "publication object identity differs"
        );
        let kind = header.next().context("publication object type missing")?;
        ensure!(
            matches!(kind, "blob" | "tree" | "commit"),
            "unsupported publication object type"
        );
        let size: usize = header
            .next()
            .context("publication object size missing")?
            .parse()?;
        ensure!(
            size <= OBJECT_BYTES && header.next().is_none(),
            "publication object bound"
        );
        let data = &records[end + 1..];
        ensure!(
            data.get(size) == Some(&b'\n'),
            "publication object incomplete"
        );
        let object = &data[..size];
        ensure!(
            object_id(kind, object, 40)? == *oid,
            "publication object hash differs"
        );
        SecretScanner::check(object)?;
        records = &data[size + 1..];
    }
    ensure!(records.is_empty(), "unexpected publication objects");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Output};

    fn git_fixture(root: &Path, args: &[&str]) -> Output {
        let mut command = Command::new("/usr/bin/git");
        command
            .current_dir(root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .stdin(Stdio::null());
        rrx_spawn_hygiene::output_std(command).unwrap()
    }

    fn success(root: &Path, args: &[&str]) -> String {
        let result = git_fixture(root, args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    }

    #[tokio::test]
    async fn pr_push_creation_lease_refuses_even_existing_fast_forward() {
        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path();
        success(directory, &["init", "--bare", "--template=", "remote.git"]);
        success(directory, &["init", "--template=", "source"]);
        let root = directory.join("source");
        let remote = directory.join("remote.git");
        let tree = success(&root, &["mktree"]);
        let commit = |parents: &[&str], message: &str| {
            let mut args = vec![
                "-c",
                "user.name=rrx fixture",
                "-c",
                "user.email=rrx@example.invalid",
                "commit-tree",
                tree.as_str(),
                "-m",
                message,
            ];
            args.extend(parents);
            success(&root, &args)
        };
        let base = commit(&[], "base");
        let successor = commit(&["-p", &base], "approved head");
        let staging = tempfile::tempdir_in(directory).unwrap();
        let mut init = git(staging.path()).unwrap();
        init.args(["init", "--bare", "--template=", "--object-format=sha1"]);
        let initialized = rrx_spawn_hygiene::output_tokio(init).await.unwrap();
        assert!(
            initialized.status.success(),
            "{}",
            String::from_utf8_lossy(&initialized.stderr)
        );
        let objects = root.join(".git/objects").canonicalize().unwrap();
        std::fs::write(
            staging.path().join("objects/info/alternates"),
            format!("{}\n", objects.display()),
        )
        .unwrap();
        let branch = "rrx/goal/00000000-0000-4000-8000-000000000001";
        let push = |oid: &str| {
            let [lease, canonical_url, refspec] = create_branch_args("team/project", branch, oid);
            assert_eq!(canonical_url, "https://github.com/team/project.git");
            let mut push = git(staging.path()).unwrap();
            push.args(["push", &lease, "--", remote.to_str().unwrap(), &refspec]);
            push
        };
        let created = rrx_spawn_hygiene::output_tokio(push(&base)).await.unwrap();
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stderr)
        );
        assert!(
            !rrx_spawn_hygiene::output_tokio(push(&successor))
                .await
                .unwrap()
                .status
                .success()
        );
        assert_eq!(
            success(&remote, &["rev-parse", &format!("refs/heads/{branch}")]),
            base
        );
    }

    #[test]
    fn pr_push_checks_raw_object_identity_and_content() {
        let batch = |text: &str| {
            let oid = object_id("blob", text.as_bytes(), 40).unwrap();
            let output = format!("{oid} blob {}\n{text}\n", text.len());
            (oid, output)
        };
        let (oid, safe) = batch("reviewed");
        check_objects(&[&oid], safe.as_bytes()).unwrap();
        let replaced = safe.replace("reviewed", "modified");
        assert!(check_objects(&[&oid], replaced.as_bytes()).is_err());
        let (oid, history) = batch("DEMO_TOKEN=fake");
        assert!(check_objects(&[&oid], history.as_bytes()).is_err());
    }
}
