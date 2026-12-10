//! Filter-free, bounded Git plumbing; never inherits repository routing or credentials.
use crate::execution::process::{OwnedProcess, bounded_read};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(crate) const DIFF_BYTES: usize = 8 * 1024 * 1024;
const OUTPUT_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const BLOB_ARGS: &[&str] = &["hash-object", "-w", "--no-filters", "--stdin"];
const OPTIONS: &[&str] = &[
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.untrackedCache=false",
    "gc.auto=0",
    "maintenance.auto=false",
    "commit.gpgsign=false",
    "core.autocrlf=false",
    "diff.ignoreSubmodules=all",
    "submodule.recurse=false",
    "core.attributesFile=/dev/null",
    "core.excludesFile=/dev/null",
];

#[derive(Clone)]
struct GitDirectories {
    git: PathBuf,
    common: PathBuf,
}

#[derive(Clone)]
pub struct PipelineGit {
    root: PathBuf,
    home: OsString,
    directories: Option<GitDirectories>,
    #[cfg(all(test, target_os = "macos"))]
    spawns: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl PipelineGit {
    pub fn new(root: &Path) -> Result<Self> {
        ensure!(root.canonicalize()? == root, "Git root aliases");
        Ok(Self {
            root: root.into(),
            home: std::env::var_os("HOME").context("HOME missing")?,
            directories: None,
            #[cfg(all(test, target_os = "macos"))]
            spawns: Default::default(),
        })
    }
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn publication_objects(&self) -> Result<PathBuf> {
        let common = &self
            .directories
            .as_ref()
            .context("Git Project not bound")?
            .common;
        let objects = common.join("objects");
        ensure!(
            objects.canonicalize()? == objects && objects.is_dir(),
            "Git object directory aliases"
        );
        for path in [common.join("shallow"), objects.join("info/alternates")] {
            ensure!(
                matches!(path.symlink_metadata(), Err(error) if error.kind() == std::io::ErrorKind::NotFound),
                "publication requires complete unshared Git objects"
            );
        }
        Ok(objects)
    }

    /// Resolve the registered source once and use the same routing for every Git child.
    pub(crate) async fn for_project(project: &crate::domain::Project) -> Result<Self> {
        let mut git = Self::new(&project.root)?;
        ensure!(
            Path::new(&git.text(&["rev-parse", "--show-toplevel"]).await?).canonicalize()?
                == project.root,
            "pipeline Project root changed"
        );
        let common = git.common_dir().await?.canonicalize()?;
        let git_dir = git
            .text(&["rev-parse", "--path-format=absolute", "--git-dir"])
            .await?;
        ensure!(
            Path::new(&git_dir).canonicalize()? == common,
            "pipeline Project root cannot be a linked worktree"
        );
        let (registered, _): (PathBuf, Vec<String>) =
            serde_json::from_str(&project.repository_identity)?;
        ensure!(
            common == registered,
            "pipeline Project metadata path changed"
        );
        git.directories = Some(GitDirectories {
            git: common.clone(),
            common,
        });
        git.verify_project_repository(project).await?;
        Ok(git)
    }

    pub(crate) async fn verify_project_repository(
        &self,
        project: &crate::domain::Project,
    ) -> Result<()> {
        let directories = self.directories.as_ref().context("Git Project not bound")?;
        let common = &directories.common;
        ensure!(
            directories.git == *common
                && self.root == project.root
                && self.root.canonicalize()? == self.root
                && common.canonicalize()? == *common,
            "pipeline Project path changed"
        );
        reject_grafts(common)?;
        let base = format!("refs/heads/{}", project.base_branch);
        let roots = self
            .text(&["rev-list", "--max-parents=0", &base, "--"])
            .await?;
        ensure!(
            crate::git::encode_repository_identity(common, &roots)? == project.repository_identity,
            "pipeline Project repository identity changed"
        );
        Ok(())
    }

    /// Resolve the worktree marker only into this Project's Git registration.
    pub(super) fn for_linked_worktree(&self, work: &Path) -> Result<Self> {
        let directories = self.directories.as_ref().context("Git Project not bound")?;
        ensure!(
            directories.git == directories.common,
            "Git Project not bound"
        );
        let mut git = Self::new(work)?;
        let marker = work.join(".git");
        let git_dir = read_git_link(&marker, "gitdir: ")?;
        let namespace = directories.common.join("worktrees");
        ensure!(
            namespace.canonicalize()? == namespace && git_dir.parent() == Some(&namespace),
            "git_control_changed"
        );
        git.directories = Some(GitDirectories {
            git: git_dir,
            common: directories.common.clone(),
        });
        git.verify_worktree_binding()?;
        Ok(git)
    }

    pub(super) fn verify_worktree_binding(&self) -> Result<()> {
        if let Some(directories) = &self.directories {
            let marker = self.root.join(".git");
            // The agent will use Git's on-disk routing, independently of our env.
            ensure!(
                read_git_link(&marker, "gitdir: ")? == directories.git
                    && read_git_link(&directories.git.join("gitdir"), "")? == marker
                    && read_git_link(&directories.git.join("commondir"), "")? == directories.common,
                "git_control_changed"
            );
        }
        Ok(())
    }

    async fn common_dir(&self) -> Result<PathBuf> {
        Ok(self
            .text(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .await?
            .into())
    }
    fn command(
        &self,
        args: &[&str],
        index: Option<&Path>,
        identity: bool,
    ) -> tokio::process::Command {
        let mut command = tokio::process::Command::new("/usr/bin/git");
        command.arg("--no-replace-objects");
        command
            .current_dir(&self.root)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "en_US.UTF-8")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ATTR_NOSYSTEM", "1");
        if let Some(directories) = &self.directories {
            command
                .env("GIT_DIR", &directories.git)
                .env("GIT_COMMON_DIR", &directories.common)
                .env("GIT_WORK_TREE", &self.root);
        }
        if let Some(index) = index {
            command.env("GIT_INDEX_FILE", index);
        }
        if identity {
            for key in ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"] {
                command.env(key, "rrx");
            }
            for key in ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"] {
                command.env(key, "rrx@localhost");
            }
        }
        for option in OPTIONS {
            command.args(["-c", option]);
        }
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    pub(crate) async fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        self.invoke(args, &[], None, false, OUTPUT_BYTES).await
    }
    pub(crate) async fn text(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8(self.run(args).await?)?
            .trim_end_matches('\n')
            .into())
    }
    pub(crate) async fn invoke(
        &self,
        args: &[&str],
        input: &[u8],
        index: Option<&Path>,
        identity: bool,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let (out, status, _) = self.execute(args, input, index, identity, limit).await?;
        ensure!(status.success(), "Git command refused");
        Ok(out)
    }
    async fn execute(
        &self,
        args: &[&str],
        input: &[u8],
        index: Option<&Path>,
        identity: bool,
        limit: usize,
    ) -> Result<(Vec<u8>, std::process::ExitStatus, bool)> {
        #[cfg(all(test, target_os = "macos"))]
        self.spawns
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut child = OwnedProcess::spawn(self.command(args, index, identity))?;
        let mut stdin = child.child.stdin.take().context("Git stdin missing")?;
        let stdout = child.child.stdout.take().context("Git stdout missing")?;
        let stderr = child.child.stderr.take().context("Git stderr missing")?;
        // Keep the unreaped child owned through timeout, overflow and input errors.
        let observed = tokio::time::timeout(Duration::from_secs(10), async {
            let write = async {
                stdin.write_all(input).await?;
                stdin.shutdown().await?;
                drop(stdin);
                Ok::<_, anyhow::Error>(())
            };
            let (_, out, err, ()) = tokio::try_join!(
                write,
                bounded_read(stdout, limit),
                bounded_read(stderr, OUTPUT_BYTES),
                child.exited()
            )?;
            ensure!(
                out.len().saturating_add(err.len()) <= limit,
                "Git combined output exceeds bound"
            );
            Ok::<_, anyhow::Error>((out, err.is_empty()))
        })
        .await;
        let receipt = child.stop_and_reap_probe().await?;
        ensure!(
            receipt.group_error.is_none(),
            "Git group cleanup unconfirmed"
        );
        let (out, stderr_empty) = observed.context("Git timeout")??;
        Ok((out, receipt.status, stderr_empty))
    }
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn spawn_count(&self) -> usize {
        self.spawns.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// One bounded plumbing process reads the entire blob inventory without filters.
    pub(crate) async fn blobs(&self, oids: &[String]) -> Result<Vec<Vec<u8>>> {
        ensure!(oids.len() <= 100_000, "review_snapshot_limit");
        let mut input = Vec::new();
        for oid in oids {
            ensure!(
                matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()),
                "review_snapshot_unsupported"
            );
            input.extend_from_slice(oid.as_bytes());
            input.push(b'\n');
        }
        let output = self
            .invoke(
                &["cat-file", "--batch"],
                &input,
                None,
                false,
                80 * 1024 * 1024,
            )
            .await?;
        let mut rest = output.as_slice();
        let mut blobs = Vec::with_capacity(oids.len());
        let mut total = 0usize;
        for oid in oids {
            let end = rest
                .iter()
                .position(|b| *b == b'\n')
                .context("review_snapshot_unsupported")?;
            let mut header = std::str::from_utf8(&rest[..end])?.split_whitespace();
            ensure!(
                header.next() == Some(oid.as_str()) && header.next() == Some("blob"),
                "review_snapshot_unsupported"
            );
            let len: usize = header
                .next()
                .context("review_snapshot_unsupported")?
                .parse()?;
            total = total.saturating_add(len);
            ensure!(
                len <= 4 * 1024 * 1024 && total <= 64 * 1024 * 1024 && header.next().is_none(),
                "review_snapshot_limit"
            );
            rest = &rest[end + 1..];
            ensure!(
                rest.len() > len && rest[len] == b'\n',
                "review_snapshot_unsupported"
            );
            blobs.push(rest[..len].to_vec());
            rest = &rest[len + 1..];
        }
        ensure!(rest.is_empty(), "review_snapshot_unsupported");
        Ok(blobs)
    }
    pub(crate) async fn diff(&self, base: &str, commit: &str) -> Result<Vec<u8>> {
        let result = self
            .invoke(
                &[
                    "diff-tree",
                    "-p",
                    "--text",
                    "--no-ext-diff",
                    "--no-textconv",
                    base,
                    commit,
                    "--",
                ],
                &[],
                None,
                false,
                DIFF_BYTES,
            )
            .await;
        match result {
            Err(error)
                if error.chain().any(|e| {
                    matches!(
                        e.to_string().as_str(),
                        "command output exceeded its bound" | "Git combined output exceeds bound"
                    )
                }) =>
            {
                Err(error.context("diff_too_large"))
            }
            other => other,
        }
    }
    pub(crate) async fn local_config(&self) -> Result<Vec<u8>> {
        read_local_config(|args| self.run(args)).await
    }
    pub(crate) async fn reject_drivers(&self, tree: &str) -> Result<()> {
        self.reject_tree_drivers(tree).await?;
        scan_attributes(&self.root)
    }
    /// The Agent's index can hide paths from status even when the base has no gitlinks.
    pub(crate) async fn reject_unsafe_index(&self) -> Result<()> {
        let entries = self.run(&["ls-files", "--stage", "-z"]).await?;
        reject_index_entries(&entries)?;
        let flags = self.run(&["ls-files", "-v", "-z"]).await?;
        reject_index_flags(&flags)
    }
    /// Ignored instruction/control paths must not survive into the next step.
    pub(crate) async fn reject_ignored_protected(&self) -> Result<()> {
        let status = self
            .run(&[
                "status",
                "--porcelain=v1",
                "-z",
                "--ignored=matching",
                "--untracked-files=all",
                "--no-renames",
                "--ignore-submodules=all",
            ])
            .await?;
        super::adoption::reject_ignored_entries(&status)
    }
    /// Project working files are not inputs to materializing the selected tree.
    pub(crate) async fn reject_tree_drivers(&self, tree: &str) -> Result<()> {
        let config = self.local_config().await?;
        for item in config.split(|b| *b == 0) {
            let key = item.split(|b| *b == b'\n').next().unwrap_or_default();
            let key = String::from_utf8_lossy(key).to_ascii_lowercase();
            ensure!(!driver_key(&key), "git_driver_declared");
        }
        // No checkout/status is allowed before inspecting every tree attribute blob.
        let entries = self.run(&["ls-tree", "-r", "-z", tree, "--"]).await?;
        let mut attributes = Vec::new();
        for entry in entries.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let (header, path) = split_entry(entry)?;
            ensure!(!header.starts_with(b"160000 "), "git_driver_declared");
            if path
                .rsplit(|b| *b == b'/')
                .next()
                .is_some_and(|name| fold_name(&String::from_utf8_lossy(name)) == ".gitattributes")
            {
                let oid = std::str::from_utf8(header)?
                    .split_whitespace()
                    .nth(2)
                    .context("tree oid missing")?;
                attributes.push(oid.to_owned());
            }
        }
        if !attributes.is_empty() {
            for bytes in self.blobs(&attributes).await? {
                reject_attributes(&bytes)?;
            }
        }
        let common = self
            .text(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .await?;
        let info = Path::new(&common).join("info/attributes");
        if info.try_exists()? {
            reject_attributes(&super::adoption::read_regular(&info, OUTPUT_BYTES)?)?;
        }
        Ok(())
    }
    pub(crate) async fn require_direct_ref(&self, name: &str) -> Result<()> {
        // Exit 1 proves a direct or absent ref; dangling symrefs also exit 0.
        let (_, status, _) = self
            .execute(
                &["symbolic-ref", "--quiet", "--no-recurse", name],
                &[],
                None,
                false,
                OUTPUT_BYTES,
            )
            .await?;
        ensure!(status.code() == Some(1), "symbolic_pipeline_ref");
        Ok(())
    }

    /// A missing or symbolic branch is never evidence of a release commit.
    pub(crate) async fn direct_branch_oid(&self, name: &str) -> Result<Option<String>> {
        let (output, status, stderr_empty) = self
            .execute(
                &[
                    "for-each-ref",
                    "--format=%(refname) %(objectname) %(symref)",
                    "--",
                    name,
                ],
                &[],
                None,
                false,
                OUTPUT_BYTES,
            )
            .await?;
        // for-each-ref can skip a broken loose ref and still exit successfully.
        ensure!(
            status.success() && stderr_empty,
            "Git ref observation incomplete"
        );
        let refs = std::str::from_utf8(&output)?;
        for line in refs.lines() {
            let mut fields = line.splitn(3, ' ');
            if fields.next() != Some(name) {
                continue;
            }
            let oid = fields.next().context("Git ref OID missing")?;
            if fields.next() != Some("") {
                return Ok(None);
            }
            ensure!(crate::execution::valid_oid(oid), "invalid Git ref OID");
            // The listing alone can name an object that is missing from the repository.
            ensure!(
                self.text(&["show-ref", "--verify", "--hash", name]).await? == oid,
                "Git ref changed during observation"
            );
            let bytes = self.run(&["cat-file", "commit", oid]).await?;
            ensure!(
                super::review_snapshot::object_id("commit", &bytes, oid.len())? == oid,
                "Git ref commit integrity unconfirmed"
            );
            return Ok(Some(oid.into()));
        }
        Ok(None)
    }

    pub(crate) async fn branch_in_use(&self, name: &str) -> Result<bool> {
        let (listing, status, stderr_empty) = self
            .execute(
                &["worktree", "list", "--porcelain", "-z"],
                &[],
                None,
                false,
                OUTPUT_BYTES,
            )
            .await?;
        ensure!(
            status.success() && stderr_empty,
            "Git worktree inventory incomplete"
        );
        let branch = format!("branch {name}");
        if listing
            .split(|b| *b == 0)
            .any(|field| field == branch.as_bytes())
        {
            return Ok(true);
        }
        // Detached rebase and bisect can still update branches, as can a
        // sequencer. Defer while any worktree is in those states.
        let common = self.common_dir().await?.canonicalize()?;
        if ref_operation_in_progress(&common)? {
            return Ok(true);
        }
        let worktrees = common.join("worktrees");
        match std::fs::symlink_metadata(&worktrees) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
            Ok(metadata) => ensure!(metadata.is_dir(), "invalid Git worktree inventory"),
        }
        for (index, entry) in std::fs::read_dir(worktrees)?.enumerate() {
            ensure!(index < 1024, "Git worktree inventory exceeds bound");
            let entry = entry?;
            let file_type = entry.file_type()?;
            ensure!(!file_type.is_symlink(), "invalid Git worktree entry");
            if file_type.is_dir() && ref_operation_in_progress(&entry.path())? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Fence a previous writer before treating the old ref as an unapplied release.
    pub(crate) async fn verify_ref_before_abort(&self, name: &str, old: &str) -> Result<()> {
        check_goal_ref_input(name, old)?;
        self.require_direct_ref(name).await?;
        let input = format!("start\noption no-deref\nverify {name} {old}\nprepare\nabort\n");
        let output = self
            .invoke(
                &["update-ref", "--stdin"],
                input.as_bytes(),
                None,
                false,
                128,
            )
            .await?;
        ensure!(
            output == b"start: ok\nprepare: ok\nabort: ok\n",
            "Git ref verification incomplete"
        );
        Ok(())
    }

    /// Authorize the commit only once Git holds the ref transaction lock.
    pub(crate) async fn update_goal_ref<F, Fut>(
        &self,
        name: &str,
        old: &str,
        new: &str,
        authorize: F,
    ) -> Result<bool>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<bool>>,
    {
        check_goal_ref_input(name, old)?;
        ensure!(
            crate::execution::valid_oid(new)
                && new.bytes().any(|byte| byte != b'0')
                && old.len() == new.len()
                && old != new,
            "invalid Goal ref update OIDs"
        );
        let input = format!("start\noption no-deref\nupdate {name} {new} {old}\nprepare\n");
        let mut child = OwnedProcess::spawn(self.command(&["update-ref", "--stdin"], None, false))?;
        let mut stdin = child.child.stdin.take().context("Git stdin missing")?;
        let mut stdout = child.child.stdout.take().context("Git stdout missing")?;
        let stderr = child.child.stderr.take().context("Git stderr missing")?;
        let outcome = tokio::time::timeout(Duration::from_secs(10), async {
            let exchange = async move {
                stdin.write_all(input.as_bytes()).await?;
                let mut prepared = [0; b"start: ok\nprepare: ok\n".len()];
                stdout.read_exact(&mut prepared).await?;
                ensure!(
                    prepared == *b"start: ok\nprepare: ok\n",
                    "Git ref preparation incomplete"
                );
                // The OID comparison alone can admit a symbolic ref with the same target OID.
                let authorized = async {
                    self.require_direct_ref(name).await?;
                    authorize().await
                }
                .await;
                let commit = matches!(authorized, Ok(true));
                let (request, ack): (&[u8], &[u8]) = if commit {
                    (b"commit\n", b"commit: ok\n")
                } else {
                    (b"abort\n", b"abort: ok\n")
                };
                stdin.write_all(request).await?;
                stdin.shutdown().await?;
                drop(stdin);
                let output = bounded_read(stdout, 128).await?;
                ensure!(output == ack, "Git ref transaction receipt incomplete");
                Ok::<_, anyhow::Error>(authorized)
            };
            let (committed, _, ()) =
                tokio::try_join!(exchange, bounded_read(stderr, OUTPUT_BYTES), child.exited())?;
            Ok::<_, anyhow::Error>(committed)
        })
        .await;
        if !matches!(&outcome, Ok(Ok(_))) {
            // Dropping the exchange closed stdin. Give Git's EOF abort time to
            // release its ref lock before the forced group cleanup.
            let _ = tokio::time::timeout(Duration::from_secs(1), child.exited()).await;
        }
        let receipt = child.stop_and_reap_probe().await?;
        let committed = outcome.context("Git ref transaction timed out")??;
        ensure!(
            receipt.status.success() && receipt.group_error.is_none(),
            "Git ref transaction cleanup unconfirmed"
        );
        committed
    }

    pub(crate) async fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool> {
        reject_grafts(&self.common_dir().await?)?;
        let (_, status, _) = self
            .execute(
                &["merge-base", "--is-ancestor", ancestor, descendant],
                &[],
                None,
                false,
                OUTPUT_BYTES,
            )
            .await?;
        match status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => anyhow::bail!("Git ancestry check failed"),
        }
    }
}

fn read_git_link(file: &Path, prefix: &str) -> Result<PathBuf> {
    let bytes = super::adoption::read_regular(file, 4096).context("git_control_changed")?;
    let value = std::str::from_utf8(&bytes)?;
    let value = value.strip_suffix('\n').unwrap_or(value);
    let value = value.strip_prefix(prefix).context("git_control_changed")?;
    ensure!(
        !value.is_empty() && !value.contains(['\n', '\r', '\0']),
        "git_control_changed"
    );
    Ok(file
        .parent()
        .context("git_control_changed")?
        .join(value)
        .canonicalize()?)
}

fn ref_operation_in_progress(git_dir: &Path) -> Result<bool> {
    for marker in ["rebase-apply", "rebase-merge", "BISECT_START", "sequencer"] {
        match std::fs::symlink_metadata(git_dir.join(marker)) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

fn check_goal_ref_input(name: &str, oid: &str) -> Result<()> {
    let id = name.strip_prefix("refs/heads/rrx/goal/");
    ensure!(
        id.and_then(|id| uuid::Uuid::parse_str(id).ok())
            .is_some_and(|id| name == format!("refs/heads/rrx/goal/{id}"))
            && crate::execution::valid_oid(oid),
        "invalid Goal ref transaction input"
    );
    Ok(())
}

fn reject_grafts(common: &Path) -> Result<()> {
    match std::fs::symlink_metadata(common.join("info/grafts")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => anyhow::bail!("Git ancestry cannot be verified with grafts"),
    }
}

/// Compare control names with ASCII casing and Unicode upper-then-lower folding.
pub(super) fn fold_name(name: &str) -> String {
    name.to_uppercase().to_lowercase()
}
fn reject_index_entries(entries: &[u8]) -> Result<()> {
    for entry in entries.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        ensure!(!entry.starts_with(b"160000 "), "git_driver_declared");
    }
    Ok(())
}
fn reject_index_flags(entries: &[u8]) -> Result<()> {
    for entry in entries.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let tag = entry[0];
        ensure!(
            !tag.is_ascii_lowercase() && tag != b'S',
            "git_driver_declared"
        );
    }
    Ok(())
}
async fn read_local_config<F, Fut>(mut read: F) -> Result<Vec<u8>>
where
    F: FnMut(&'static [&'static str]) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>>>,
{
    // Git accepts only one scope switch; includes and origins belong to each scope.
    let mut bytes = read(&[
        "config",
        "--includes",
        "--list",
        "--show-origin",
        "-z",
        "--local",
    ])
    .await?;
    let enabled = read(&[
        "config",
        "--includes",
        "--local",
        "--type=bool",
        "--default=false",
        "--get",
        "extensions.worktreeConfig",
    ])
    .await?;
    ensure!(
        matches!(enabled.as_slice(), b"true\n" | b"false\n"),
        "invalid worktreeConfig value"
    );
    // Without the extension Git ignores config.worktree and may refuse --worktree.
    if enabled == b"true\n" {
        let path = read(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "config.worktree",
        ])
        .await?;
        let path = Path::new(
            std::str::from_utf8(&path)?
                .strip_suffix('\n')
                .context("Git path missing newline")?,
        );
        ensure!(path.is_absolute(), "worktree config path is not absolute");
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(bytes),
            Ok(metadata) => ensure!(metadata.is_file(), "worktree config is not a regular file"),
            Err(error) => return Err(error.into()),
        }
        bytes.extend(
            read(&[
                "config",
                "--includes",
                "--list",
                "--show-origin",
                "-z",
                "--worktree",
            ])
            .await?,
        );
    }
    Ok(bytes)
}
fn driver_key(key: &str) -> bool {
    key.starts_with("filter.")
        || key == "diff.external"
        || key == "core.attributesfile"
        || (key.starts_with("diff.") && (key.ends_with(".textconv") || key.ends_with(".command")))
        || (key.starts_with("merge.") && key.ends_with(".driver"))
}
fn reject_attributes(bytes: &[u8]) -> Result<()> {
    for line in bytes.split(|b| *b == b'\n') {
        if line
            .iter()
            .find(|b| !b.is_ascii_whitespace())
            .is_none_or(|b| *b == b'#')
        {
            continue;
        }
        for word in line.split(|b| b.is_ascii_whitespace()).skip(1) {
            let word = word
                .strip_prefix(b"-")
                .or_else(|| word.strip_prefix(b"!"))
                .unwrap_or(word);
            let key = word.split(|b| *b == b'=').next().unwrap_or_default();
            ensure!(
                ![
                    b"filter".as_slice(),
                    b"diff",
                    b"merge",
                    b"working-tree-encoding",
                    b"binary",
                    b"ident"
                ]
                .contains(&key),
                "git_driver_declared"
            );
        }
    }
    Ok(())
}
fn scan_attributes(root: &Path) -> Result<()> {
    // Bounded traversal includes ignored and untracked attributes, without following links.
    let mut pending = vec![root.to_owned()];
    let mut count = 0;
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            count += 1;
            ensure!(count <= 100_000, "attribute inventory exceeds bound");
            if entry.file_name() == ".git" {
                continue;
            }
            let meta = std::fs::symlink_metadata(entry.path())?;
            if fold_name(&entry.file_name().to_string_lossy()) == ".gitattributes" {
                reject_attributes(&super::adoption::read_regular(&entry.path(), OUTPUT_BYTES)?)?;
            }
            if meta.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(())
}
pub(crate) fn split_entry(entry: &[u8]) -> Result<(&[u8], &[u8])> {
    let at = entry
        .iter()
        .position(|b| *b == b'\t')
        .context("malformed tree entry")?;
    Ok((&entry[..at], &entry[at + 1..]))
}

#[cfg(test)]
mod tests;
