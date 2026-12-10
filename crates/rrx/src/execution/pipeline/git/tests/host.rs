use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    git: PipelineGit,
    base: String,
    config: PathBuf,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let project = root.join("project");
        std::fs::create_dir(&project).unwrap();
        let git = PipelineGit::new(&project).unwrap();
        git.run(&["init", "-b", "main"]).await.unwrap();
        let tree = git.text(&["mktree"]).await.unwrap();
        let base = String::from_utf8(
            git.invoke(&["commit-tree", &tree], b"base\n", None, true, 4096)
                .await
                .unwrap(),
        )
        .unwrap()
        .trim()
        .to_owned();
        git.run(&["update-ref", "refs/heads/main", &base])
            .await
            .unwrap();
        let task = root.join("task");
        git.run(&[
            "worktree",
            "add",
            "-b",
            "task",
            task.to_str().unwrap(),
            &base,
        ])
        .await
        .unwrap();
        let git = PipelineGit::new(&task).unwrap();
        let git_dir = git
            .text(&["rev-parse", "--absolute-git-dir"])
            .await
            .unwrap();
        Self {
            _dir: dir,
            git,
            base,
            config: PathBuf::from(git_dir).join("config.worktree"),
        }
    }
}

/// A linked worktree without the extension ignores worktree config but still rejects local drivers.
#[tokio::test]
async fn b5_config_linked_without_extension() {
    let f = Fixture::new().await;
    // Git does not read this file without the extension, even if it is malformed.
    std::fs::write(&f.config, b"[invalid\n").unwrap();
    f.git.reject_drivers(&f.base).await.unwrap();
    f.git
        .run(&["config", "--local", "filter.fixture.clean", "false"])
        .await
        .unwrap();
    assert_eq!(
        f.git.reject_drivers(&f.base).await.unwrap_err().to_string(),
        "git_driver_declared"
    );
}

/// An enabled worktree scope rejects drivers declared only through its included config.
#[tokio::test]
async fn b5_config_linked_with_extension() {
    let f = Fixture::new().await;
    // Exercise Git's boolean normalization, not a literal string comparison of config text.
    f.git
        .run(&["config", "--local", "extensions.worktreeConfig", "on"])
        .await
        .unwrap();
    assert!(!f.config.try_exists().unwrap());
    f.git.reject_drivers(&f.base).await.unwrap();
    let included = f.config.with_file_name("driver.inc");
    std::fs::write(&included, b"[filter \"fixture\"]\nclean = false\n").unwrap();
    std::fs::write(&f.config, b"[include]\npath = driver.inc\n").unwrap();
    let local = f
        .git
        .run(&["config", "--includes", "--list", "-z", "--local"])
        .await
        .unwrap();
    assert!(
        !local
            .windows(b"filter.fixture".len())
            .any(|s| s == b"filter.fixture")
    );
    assert_eq!(
        f.git.reject_drivers(&f.base).await.unwrap_err().to_string(),
        "git_driver_declared"
    );
}

/// Default HOME attributes and ignores cannot hide text or untracked changes.
#[tokio::test]
async fn b5_f1_global_attributes() {
    let mut f = Fixture::new().await;
    let home = f._dir.path().join("home");
    std::fs::create_dir_all(home.join(".config/git")).unwrap();
    std::fs::write(home.join(".config/git/attributes"), b"* binary\n").unwrap();
    std::fs::write(home.join(".config/git/ignore"), b"hidden\n").unwrap();
    f.git.home = home.into_os_string();
    std::fs::write(f.git.root().join("hidden"), b"EXAMPLE_SECRET=fixture\n").unwrap();
    assert_eq!(
        f.git
            .run(&["status", "--porcelain=v1", "--ignore-submodules=all"])
            .await
            .unwrap(),
        b"?? hidden\n"
    );
    f.git.run(&["add", "hidden"]).await.unwrap();
    let tree = f.git.text(&["write-tree"]).await.unwrap();
    let commit = String::from_utf8(
        f.git
            .invoke(
                &["commit-tree", &tree, "-p", &f.base],
                b"test\n",
                None,
                true,
                4096,
            )
            .await
            .unwrap(),
    )
    .unwrap();
    // Without --text this also proves that the global binary attribute is disabled.
    let diff = f
        .git
        .run(&[
            "diff-tree",
            "-p",
            "--no-ext-diff",
            "--no-textconv",
            &f.base,
            commit.trim(),
            "--",
        ])
        .await
        .unwrap();
    assert!(crate::execution::pipeline::SecretScanner::additions(&diff).is_err());
}

/// A dangling symbolic pipeline ref is refused even when enumeration omits it.
#[tokio::test]
async fn b5_f1_dangling_symbolic_ref() {
    let f = Fixture::new().await;
    f.git.require_direct_ref("refs/heads/absent").await.unwrap();
    f.git.require_direct_ref("refs/heads/main").await.unwrap();
    f.git
        .run(&[
            "symbolic-ref",
            "refs/heads/rrx/dangling",
            "refs/heads/missing",
        ])
        .await
        .unwrap();
    assert!(
        f.git
            .require_direct_ref("refs/heads/rrx/dangling")
            .await
            .is_err()
    );
}

/// Release observes exact direct branches and sees checkouts in other worktrees.
#[tokio::test]
async fn b9_release_ref_observation() {
    let f = Fixture::new().await;
    let source = f._dir.path().canonicalize().unwrap().join("project");
    let identity = crate::git::repository_identity(&source, "main").unwrap();
    let mut project =
        crate::domain::Project::new("release".into(), source.clone(), identity, "main".into());
    PipelineGit::for_project(&project).await.unwrap();
    project.root = f.git.root().to_owned();
    assert!(PipelineGit::for_project(&project).await.is_err());
    assert_eq!(
        f.git.direct_branch_oid("refs/heads/main").await.unwrap(),
        Some(f.base.clone())
    );
    assert!(f.git.branch_in_use("refs/heads/main").await.unwrap());
    let alias = "refs/heads/rrx/goal/test";
    f.git
        .run(&["symbolic-ref", alias, "refs/heads/main"])
        .await
        .unwrap();
    assert_eq!(f.git.direct_branch_oid(alias).await.unwrap(), None);
    assert_eq!(
        f.git
            .direct_branch_oid("refs/heads/rrx/goal")
            .await
            .unwrap(),
        None
    );
    let broken = f.git.common_dir().await.unwrap().join("refs/heads/broken");
    for contents in ["invalid\n".into(), format!("{}\n", "f".repeat(40))] {
        std::fs::write(&broken, contents).unwrap();
        assert!(f.git.direct_branch_oid("refs/heads/broken").await.is_err());
    }
}

/// A checkout's Git pointer cannot redirect a bound Goal ref update.
#[tokio::test]
async fn b9_release_project_git_binding() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let source = root.join("source");
    let registered = root.join("registered.git");
    let foreign = root.join("foreign.git");
    let fixture = PipelineGit::new(&root).unwrap();
    fixture
        .run(&[
            "init",
            "-b",
            "main",
            "--separate-git-dir",
            registered.to_str().unwrap(),
            source.to_str().unwrap(),
        ])
        .await
        .unwrap();
    fixture
        .run(&["init", "--bare", foreign.to_str().unwrap()])
        .await
        .unwrap();
    let git = PipelineGit::new(&source).unwrap();
    let tree = git.text(&["mktree"]).await.unwrap();
    let base = git
        .invoke(&["commit-tree", &tree], b"fixture\n", None, true, 4096)
        .await
        .unwrap();
    let base = std::str::from_utf8(&base).unwrap().trim();
    git.run(&["update-ref", "refs/heads/main", base])
        .await
        .unwrap();
    let identity = crate::git::repository_identity(&source, "main").unwrap();
    let project =
        crate::domain::Project::new("release".into(), source.clone(), identity, "main".into());
    let bound = PipelineGit::for_project(&project).await.unwrap();
    std::fs::write(
        source.join(".git"),
        format!("gitdir: {}\n", foreign.display()),
    )
    .unwrap();
    let goal = format!("refs/heads/rrx/goal/{}", uuid::Uuid::new_v4());
    assert!(
        bound
            .update_goal_ref(&goal, &"0".repeat(base.len()), base, || async {
                bound.verify_project_repository(&project).await?;
                Ok(true)
            })
            .await
            .unwrap()
    );
    assert_eq!(
        bound.direct_branch_oid(&goal).await.unwrap().as_deref(),
        Some(base)
    );
    assert_eq!(git.direct_branch_oid(&goal).await.unwrap(), None);
}

/// A ref lookup cannot certify a commit whose existing object is unreadable.
#[tokio::test]
async fn b9_release_unreadable_commit() {
    let f = Fixture::new().await;
    let (directory, file) = f.base.split_at(2);
    let object = f
        .git
        .common_dir()
        .await
        .unwrap()
        .join("objects")
        .join(directory)
        .join(file);
    std::fs::remove_file(&object).unwrap();
    std::fs::write(&object, b"corrupt object\n").unwrap();
    assert_eq!(
        f.git
            .text(&["show-ref", "--verify", "--hash", "refs/heads/main"])
            .await
            .unwrap(),
        f.base
    );
    assert!(f.git.direct_branch_oid("refs/heads/main").await.is_err());
}

/// A linked worktree must point back to the exact registered checkout.
#[tokio::test]
async fn b9_release_linked_worktree_binding() {
    let f = Fixture::new().await;
    let root = f._dir.path().canonicalize().unwrap();
    let source = root.join("project");
    let identity = crate::git::repository_identity(&source, "main").unwrap();
    let project = crate::domain::Project::new("release".into(), source, identity, "main".into());
    let project = PipelineGit::for_project(&project).await.unwrap();
    let task = project.for_linked_worktree(f.git.root()).unwrap();
    let sibling = root.join("sibling");
    project
        .run(&[
            "worktree",
            "add",
            "--detach",
            sibling.to_str().unwrap(),
            &f.base,
        ])
        .await
        .unwrap();
    let other = std::fs::read(sibling.join(".git")).unwrap();
    std::fs::write(f.git.root().join(".git"), other).unwrap();
    assert!(project.for_linked_worktree(f.git.root()).is_err());
    assert!(task.verify_worktree_binding().is_err());
    assert_eq!(
        task.text(&["symbolic-ref", "--no-recurse", "HEAD"])
            .await
            .unwrap(),
        "refs/heads/task"
    );
}

/// A timed-out authorization lets Git release an uncommitted ref lock.
#[tokio::test]
async fn b9_release_timeout_aborts_prepared_ref() {
    let f = Fixture::new().await;
    let goal = format!("refs/heads/rrx/goal/{}", uuid::Uuid::new_v4());
    let zero = "0".repeat(f.base.len());
    let error = f
        .git
        .update_goal_ref(&goal, &zero, &f.base, || async {
            std::future::pending::<Result<bool>>().await
        })
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Git ref transaction timed out");
    f.git.verify_ref_before_abort(&goal, &zero).await.unwrap();
    assert_eq!(f.git.direct_branch_oid(&goal).await.unwrap(), None);
}

/// A checkout through a symbolic branch and a detached operation both guard the ref.
#[tokio::test]
async fn b9_release_checked_out_alias_and_detached_operation() {
    let f = Fixture::new().await;
    let goal = "refs/heads/rrx/goal/fixture";
    let alias = "refs/heads/goal-alias";
    f.git.run(&["update-ref", goal, &f.base]).await.unwrap();
    assert!(!f.git.branch_in_use(goal).await.unwrap());
    f.git.run(&["symbolic-ref", alias, goal]).await.unwrap();
    f.git.run(&["symbolic-ref", "HEAD", alias]).await.unwrap();
    assert!(f.git.branch_in_use(goal).await.unwrap());
    f.git
        .run(&["update-ref", "--no-deref", "HEAD", &f.base])
        .await
        .unwrap();
    assert!(!f.git.branch_in_use(goal).await.unwrap());
    let marker = f.config.parent().unwrap().join("BISECT_START");
    std::fs::write(&marker, b"rrx/goal/fixture\n").unwrap();
    assert!(f.git.branch_in_use(goal).await.unwrap());
}

/// An uncommitted writer fences cancellation while leaving the old ref visible.
#[tokio::test]
async fn b9_goal_ref_prepared_transaction() {
    let f = Fixture::new().await;
    let name = format!("refs/heads/rrx/goal/{}", uuid::Uuid::new_v4());
    assert!(
        f.git
            .update_goal_ref(&name, &"0".repeat(f.base.len()), &f.base, || async {
                Ok(true)
            })
            .await
            .unwrap()
    );
    let tree = f.git.text(&["mktree"]).await.unwrap();
    let new = f
        .git
        .invoke(
            &["commit-tree", &tree, "-p", &f.base],
            b"next\n",
            None,
            true,
            4096,
        )
        .await
        .unwrap();
    let new = std::str::from_utf8(&new).unwrap().trim();
    assert!(
        !f.git
            .update_goal_ref(&name, &f.base, new, || async {
                assert_eq!(f.git.direct_branch_oid(&name).await?, Some(f.base.clone()));
                assert!(f.git.verify_ref_before_abort(&name, &f.base).await.is_err());
                Ok(false)
            })
            .await
            .unwrap()
    );
    f.git.verify_ref_before_abort(&name, &f.base).await.unwrap();
    assert!(
        f.git
            .update_goal_ref(&name, &f.base, new, || async { Ok(true) })
            .await
            .unwrap()
    );
    assert_eq!(
        f.git.direct_branch_oid(&name).await.unwrap(),
        Some(new.into())
    );
    assert!(f.git.verify_ref_before_abort(&name, &f.base).await.is_err());
}
