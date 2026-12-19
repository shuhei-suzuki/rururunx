use super::*;
mod b6;
#[cfg(target_os = "macos")]
mod b7;
#[cfg(target_os = "macos")]
mod b8;
#[cfg(target_os = "macos")]
mod d20;
#[cfg(target_os = "macos")]
mod real_cli;
#[cfg(target_os = "macos")]
mod snapshot_budget;
#[cfg(target_os = "macos")]
use crate::config::{AgentConfig, Config, WorkflowClass};
#[cfg(target_os = "macos")]
use crate::execution::verification::{
    AdmittedProfile, Applicability, Category, TestCommand, TestsProfile,
};
#[cfg(target_os = "macos")]
use crate::runtime::{
    Runtime,
    control::{ControlAction, ControlRequest, ControlResponse, HumanIngress},
    goal::*,
};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

#[cfg(target_os = "macos")]
fn step_observation(f: &Fixture, cursor: &PipelineCursor) -> (String, u64) {
    let view = f.store().pipeline_goal_view(f.goal).unwrap();
    let step = view
        .steps
        .iter()
        .find(|s| s.run_id == cursor.run_id && s.seq == cursor.seq && s.attempt == cursor.attempt)
        .expect("test cursor step missing");
    (step.state.clone(), step.version)
}

#[cfg(target_os = "macos")]
async fn launch_ready(
    f: &Fixture,
    runtime: &Runtime,
    cursor: PipelineCursor,
) -> crate::execution::pipeline::LaunchResult {
    use crate::execution::pipeline::LaunchResult;
    let mut waited = false;
    loop {
        let before = step_observation(f, &cursor);
        match runtime.launch_pipeline_test(cursor.clone()).await.unwrap() {
            LaunchResult::Waiting => {
                if step_observation(f, &cursor) != before {
                    return LaunchResult::Waiting;
                }
                assert!(
                    !waited,
                    "launch returned Waiting with a free boundary and unchanged step"
                );
                runtime.wait_pipeline_test_boundary().await;
                waited = true;
            }
            result => return result,
        }
    }
}

/// Death proof requires every observation and zero matching cookie processes.
#[test]
fn b4_death_requires_every_observation() {
    let complete = PipelineDeathEvidence {
        launch_checked: true,
        leader_birth_matched: true,
        leader_exit_observed: true,
        group_kill_delivered: true,
        leader_reaped: true,
        group_empty: true,
        discovery_complete: true,
        matching_processes: 0,
        discovery_attempts: 1,
    };
    complete.validate(true).unwrap();
    for field in [
        "launch_checked",
        "leader_birth_matched",
        "leader_exit_observed",
        "group_kill_delivered",
        "leader_reaped",
        "group_empty",
        "discovery_complete",
        "matching_processes",
    ] {
        let mut broken = serde_json::to_value(&complete).unwrap();
        broken[field] = if field == "matching_processes" {
            json!(1)
        } else {
            json!(false)
        };
        let broken: PipelineDeathEvidence = serde_json::from_value(broken).unwrap();
        assert!(broken.validate(true).is_err(), "{field}");
    }
}

fn historical(path: &Path, version: i64) {
    let mut c = Connection::open(path).unwrap();
    let _permits = register_writer_contract(&c).unwrap();
    if version == 0 {
        return;
    }
    let tx = c.transaction().unwrap();
    if version < BINDING_LAYOUT_VERSION {
        for (introduced, sql) in [
            (1, include_str!("../../schema.sql")),
            (4, include_str!("../../execution.sql")),
            (6, include_str!("../native_results.sql")),
            (7, include_str!("../source_recovery.sql")),
            (8, include_str!("../verification.sql")),
            (9, include_str!("../../runtime/schema.sql")),
        ] {
            if version >= introduced {
                tx.execute_batch(sql).unwrap();
            }
        }
        if version >= 4 {
            tx.execute(
                "INSERT INTO runtime_epoch VALUES(1,?1,0)",
                [Uuid::new_v4().to_string()],
            )
            .unwrap();
            for table in MUTABLE_TABLES {
                let exists: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
                        [table],
                        |row| row.get(0),
                    )
                    .unwrap();
                if exists {
                    super::super::install_table_writer_guards(&tx, version, &[*table]).unwrap();
                }
            }
        }
    } else {
        tx.execute_batch(include_str!("../../schema.sql")).unwrap();
        runtime::install_schema(&tx).unwrap();
        managed_binding::install_schema(&tx).unwrap();
        super::super::install_schema(&tx).unwrap();
        managed_binding::install_retained_guards(&tx).unwrap();
        if version >= 11 {
            install_read_indexes(&tx).unwrap();
        }
        super::super::install_writer_guards_at(&tx, version).unwrap();
        if version >= PIPELINE_LAYOUT_VERSION {
            install_schema(&tx, version).unwrap();
            if version == PIPELINE_LAYOUT_VERSION {
                assert_original_v12_guards(&tx);
            }
        }
    }
    tx.pragma_update(None, "user_version", version).unwrap();
    tx.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    tx.commit().unwrap();
}
fn catalog(c: &Connection) -> Vec<(String, String)> {
    let mut q = c
        .prepare("SELECT name,sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")
        .unwrap();
    q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn assert_original_v12_guards(c: &Connection) {
    let mut query = c.prepare(
        "SELECT name,sql FROM sqlite_schema WHERE type='trigger' AND
         ((name GLOB 'writer_*' AND (tbl_name GLOB 'pipeline_*' OR tbl_name='goal_execution_profiles'))
           OR (name GLOB 'cleanup_writer_*' AND tbl_name='pipeline_test_cleanup')) ORDER BY name",
    ).unwrap();
    let rows = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    // SHA256 of the sorted name/SQL pairs emitted by the v12 installer at 89a8e65f.
    let digest = crate::execution::verification::hash(&serde_json::to_vec(&rows).unwrap());
    assert_eq!(
        digest,
        "f46e4a95aa01485145dc83b227f8ad6d8f4d1b8e25414eedffa0e7811a49c51c"
    );
}
fn upgrade(version: i64, fail: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    historical(&path, version);
    let c = Connection::open(&path).unwrap();
    let before = catalog(&c);
    if fail {
        c.authorizer(Some(move |ctx: AuthContext<'_>| match ctx.action {
            AuthAction::CreateTable {
                table_name: "pipeline_steps",
            }
            | AuthAction::CreateIndex {
                index_name: "pipeline_occupied_slot",
                ..
            } => Authorization::Deny,
            AuthAction::CreateIndex {
                index_name: "terminal_bindings_by_project",
                ..
            } if version == PIPELINE_ISSUE_DISPATCH_VERSION => Authorization::Deny,
            AuthAction::CreateTable {
                table_name: "pipeline_pr_intents",
            } if version == PIPELINE_SLOT_INDEX_VERSION => Authorization::Deny,
            AuthAction::CreateTable {
                table_name: "pipeline_pr_dispatches",
            } if version == PIPELINE_PUBLICATION_VERSION => Authorization::Deny,
            AuthAction::CreateTable {
                table_name: "pipeline_branch_dispatches",
            } if version == crate::state::PIPELINE_PR_DISPATCH_VERSION => Authorization::Deny,
            AuthAction::CreateTable {
                table_name: "pipeline_issue_dispatches",
            } if version == crate::state::PIPELINE_BRANCH_DISPATCH_VERSION => Authorization::Deny,
            _ => Authorization::Allow,
        }));
        let error = Store::initialize(c)
            .err()
            .expect("DDL rejection must abort the upgrade");
        assert_eq!(
            error
                .downcast_ref::<rusqlite::Error>()
                .and_then(rusqlite::Error::sqlite_error_code),
            Some(rusqlite::ErrorCode::AuthorizationForStatementDenied),
            "{error:#}"
        );
        let c = Connection::open(&path).unwrap();
        assert_eq!(catalog(&c), before);
        assert_eq!(
            c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            version
        );
        assert_eq!(
            c.pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))
                .unwrap(),
            if version == 0 { 0 } else { APPLICATION_ID }
        );
    } else {
        let store = Store::initialize(c).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        managed_binding::validate_current_layout(&store.connection).unwrap();
        for table in tables_at(SCHEMA_VERSION) {
            assert_eq!(
                store
                    .connection
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, u64>(0))
                    .unwrap(),
                0
            );
        }
    }
}

// T-SCHEMA18 mutations: omit the reference index, omit a schema path,
// rewrite a retained row, or publish a failed migration outside the transaction.
#[test]
fn t_schema18_all_versions_converge_and_preserve_rows() {
    assert_eq!(SCHEMA_VERSION, 18);
    let dir = tempfile::tempdir().unwrap();
    let reference = Store::memory().unwrap();
    let reference_catalog = catalog(&reference.connection);
    reference
        .connection
        .prepare("SELECT id FROM terminal_bindings INDEXED BY terminal_bindings_by_project WHERE project_id=?1 ORDER BY id")
        .unwrap();
    for version in 0..SCHEMA_VERSION {
        let path = dir.path().join(format!("v{version}.db"));
        historical(&path, version);
        let before = if version == 0 {
            None
        } else {
            let old = Connection::open(&path).unwrap();
            old.create_scalar_function(
                "rrx_writer_contract_version",
                0,
                rusqlite::functions::FunctionFlags::SQLITE_UTF8
                    | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
                move |_| Ok(version),
            )
            .unwrap();
            let mut project = Project::new(
                "retained".into(),
                "/retained".into(),
                "fixture".into(),
                "main".into(),
            );
            project.version = 1;
            let body = serde_json::to_string(&project).unwrap();
            old.execute(
                "INSERT INTO projects(id,root,version,body) VALUES(?1,'/retained',1,?2)",
                params![project.id.to_string(), body],
            )
            .unwrap();
            Some((project.id, body))
        };
        let store = Store::open(&path).unwrap_or_else(|error| panic!("v{version}: {error:#}"));
        assert_eq!(
            store.schema_version().unwrap(),
            SCHEMA_VERSION,
            "v{version}"
        );
        assert_eq!(catalog(&store.connection), reference_catalog, "v{version}");
        managed_binding::validate_current_layout(&store.connection).unwrap();
        if let Some((id, body)) = before {
            let retained: (String, u64, String) = store
                .connection
                .query_row(
                    "SELECT root,version,body FROM projects WHERE id=?1",
                    [id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            assert_eq!(retained, ("/retained".to_owned(), 1, body), "v{version}");
        }
    }
    upgrade(PIPELINE_ISSUE_DISPATCH_VERSION, true);
}

// T-SCHEMA18 mutations: admit a higher schema or retain contract 17 on a writer guard.
#[test]
fn t_schema18_refuses_schema17_open_and_preopened_writer_contract() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let old_version = PIPELINE_ISSUE_DISPATCH_VERSION;
    historical(&path, old_version);
    let old = Connection::open(&path).unwrap();
    old.create_scalar_function(
        "rrx_writer_contract_version",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
        move |_| Ok(old_version),
    )
    .unwrap();
    let mut cached = old
        .prepare("UPDATE runtime_epoch SET epoch=epoch+1")
        .unwrap();
    cached.execute([]).unwrap();
    assert_eq!(
        read_supported_schema(&old, old_version).unwrap(),
        old_version
    );
    let store = Store::open(&path).unwrap();
    assert!(read_supported_schema(&old, old_version).is_err());
    assert!(
        cached
            .execute([])
            .unwrap_err()
            .to_string()
            .contains("incompatible rrx writer contract")
    );
    assert!(
        old.execute(
            "INSERT INTO terminal_bindings(id,project_id,version,state,target_key,body)
             VALUES('b','p',1,'live','target','{}')",
            [],
        )
        .unwrap_err()
        .to_string()
        .contains("incompatible rrx writer contract")
    );
    // Seed through the current contract so UPDATE and DELETE reach their triggers.
    store
        .connection
        .execute("INSERT INTO projects VALUES('p','/p',1,'{}')", [])
        .unwrap();
    store
        .connection
        .execute(
            "INSERT INTO terminal_bindings(id,project_id,version,state,target_key,body)
             VALUES('b','p',1,'live','target','{}')",
            [],
        )
        .unwrap();
    for sql in [
        "UPDATE terminal_bindings SET version=version+1 WHERE id='b'",
        "DELETE FROM terminal_bindings WHERE id='b'",
    ] {
        assert!(
            old.execute(sql, [])
                .unwrap_err()
                .to_string()
                .contains("incompatible rrx writer contract"),
            "{sql}"
        );
    }
}
/// Fresh databases publish the complete pipeline layout atomically.
#[test]
fn b2_upgrade_v0() {
    upgrade(0, false);
}
/// Historical unprotected databases retain the ordered upgrade path.
#[test]
fn b2_upgrade_v9() {
    upgrade(9, false);
}
/// Protected binding layouts gain the pipeline without historical drift.
#[test]
fn b2_upgrade_v10() {
    upgrade(10, false);
}
/// Protected indexed layouts gain the pipeline without legacy classification.
#[test]
fn b2_upgrade_v11() {
    upgrade(11, false);
}
/// A protected v12 is validated and gains the bounded process-slot lookup.
#[test]
fn b2_upgrade_v12() {
    upgrade(PIPELINE_LAYOUT_VERSION, false);
}

/// Existing protected databases gain publication storage atomically.
#[test]
fn b2_upgrade_v13_publication() {
    upgrade(PIPELINE_SLOT_INDEX_VERSION, false);
    upgrade(PIPELINE_SLOT_INDEX_VERSION, true);
}

/// Dispatch storage upgrades the protected approval schema atomically.
#[test]
fn b2_upgrade_v14_dispatch() {
    upgrade(PIPELINE_PUBLICATION_VERSION, false);
    upgrade(PIPELINE_PUBLICATION_VERSION, true);
}

/// A protected v15 migrates to a separate branch dispatch journal atomically.
#[test]
fn b2_upgrade_v15_branch_dispatch() {
    upgrade(crate::state::PIPELINE_PR_DISPATCH_VERSION, false);
    upgrade(crate::state::PIPELINE_PR_DISPATCH_VERSION, true);
}

/// Issue submission can be added or rolled back without altering v16 publish history.
#[test]
fn b2_upgrade_v16_issue_dispatch() {
    upgrade(crate::state::PIPELINE_BRANCH_DISPATCH_VERSION, false);
    upgrade(crate::state::PIPELINE_BRANCH_DISPATCH_VERSION, true);
}

/// A v12 wait survives migration and a v12 writer cannot extend it afterward.
#[test]
fn b2_upgrade_v12_preserves_wait_and_fences_old_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    historical(&path, PIPELINE_LAYOUT_VERSION);
    let old_writer = Connection::open(&path).unwrap();
    old_writer
        .create_scalar_function(
            "rrx_writer_contract_version",
            0,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC
                | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
            |_| Ok(PIPELINE_LAYOUT_VERSION),
        )
        .unwrap();
    old_writer.execute_batch(
        "UPDATE runtime_epoch SET epoch=1 WHERE singleton=1;
         INSERT INTO pipeline_limit_wait(singleton,owner_epoch,version,state,not_before,backoff_ms,body)
         VALUES(1,1,1,'waiting',123456,120000,'{\"epoch\":1,\"version\":1,\"state\":\"waiting\"}');",
    ).unwrap();
    let before = read_wait(&old_writer).unwrap().unwrap();
    let store = Store::open(&path).unwrap();
    assert_eq!(read_wait(&store.connection).unwrap().unwrap(), before);
    let error = old_writer
        .execute(
            "UPDATE pipeline_limit_wait SET version=2,not_before=123457,backoff_ms=240000,
           body=json_set(body,'$.version',2) WHERE singleton=1",
            [],
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("incompatible rrx writer contract"),
        "{error}"
    );
    assert_eq!(read_wait(&store.connection).unwrap().unwrap(), before);
}
/// A failed fresh installation publishes neither tables nor version markers.
#[test]
fn b2_rollback_v0() {
    upgrade(0, true);
}
/// A failed historical upgrade restores its complete original catalog.
#[test]
fn b2_rollback_v9() {
    upgrade(9, true);
}
/// A failed binding upgrade restores the original writer guards and version.
#[test]
fn b2_rollback_v10() {
    upgrade(10, true);
}
/// A failed indexed upgrade retains the original complete indexed layout.
#[test]
fn b2_rollback_v11() {
    upgrade(11, true);
}
/// A failed slot index migration preserves the protected v12 catalog.
#[test]
fn b2_rollback_v12() {
    upgrade(PIPELINE_LAYOUT_VERSION, true);
}

/// Slot checks visit the partial index as terminal history grows.
#[test]
fn b2_slot_occupancy_uses_partial_index() {
    let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
    let mut query = store
        .connection
        .prepare(&format!("EXPLAIN QUERY PLAN {OCCUPIED_SLOT_SQL}"))
        .unwrap();
    let plan = query
        .query_map([], |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
        .join("\n");
    assert!(plan.contains("pipeline_occupied_slot"), "{plan}");
    assert!(
        !plan.lines().any(|line| line == "SCAN pipeline_steps"),
        "{plan}"
    );
}

#[cfg(target_os = "macos")]
struct Fixture {
    config: Config,
    accepted: ControlRequest,
    validated: ValidatedGoalPlan,
    profile: PipelineProfile,
    _dir: tempfile::TempDir,
    owner: std::sync::Arc<RuntimeOwner>,
    ingress: HumanIngress,
    goal: GoalId,
    task: TaskId,
    project: ProjectId,
}
#[cfg(target_os = "macos")]
async fn fixture() -> Fixture {
    fixture_mode(true).await
}
#[cfg(target_os = "macos")]
async fn fixture_mode(pipeline: bool) -> Fixture {
    fixture_with_owner(pipeline, None).await
}
#[cfg(target_os = "macos")]
async fn fixture_with_owner(
    pipeline: bool,
    shared: Option<std::sync::Arc<RuntimeOwner>>,
) -> Fixture {
    fixture_with_modes(pipeline, pipeline, shared).await
}
/// Models startup qualification for tests that stop before CLI execution.
#[cfg(target_os = "macos")]
async fn fixture_with_modeled_qualification(
    commands: Option<Vec<TestCommand>>,
) -> (tempfile::TempDir, Fixture) {
    let dir = tempfile::tempdir().unwrap();
    let owner = RuntimeOwner::open_mode(
        &dir.path().join("state/state.db"),
        crate::config::ExecutionMode::CliPipeline,
    )
    .unwrap();
    let fixture = fixture_with_commands(true, true, Some(owner), None, false, commands).await;
    model_pipeline_qualification(&fixture.owner, &fixture.config);
    (dir, fixture)
}

#[cfg(target_os = "macos")]
fn model_pipeline_qualification(owner: &RuntimeOwner, config: &Config) {
    let config = config.pipeline.as_ref().unwrap();
    let digest = crate::execution::verification::hash(&serde_json::to_vec(config).unwrap());
    owner.store.lock().unwrap().connection.execute(
        "INSERT INTO pipeline_qualifications(owner_epoch,subject,state,version_text,body) VALUES
         (?1,'platform','qualified',NULL,'{}'), (?1,'codex','qualified',?2,?4), (?1,'claude','qualified',?3,?4)",
        params![owner.epoch, config.clis.codex.version, config.clis.claude.version, json!({"config_sha256":digest}).to_string()],
    ).unwrap();
}
#[cfg(target_os = "macos")]
async fn fixture_with_modes(
    pipeline: bool,
    pipeline_owner: bool,
    shared: Option<std::sync::Arc<RuntimeOwner>>,
) -> Fixture {
    fixture_with_service(pipeline, pipeline_owner, shared, None).await
}
#[cfg(target_os = "macos")]
async fn fixture_with_service(
    pipeline: bool,
    pipeline_owner: bool,
    shared: Option<std::sync::Arc<RuntimeOwner>>,
    service: Option<(&Runtime, &Config)>,
) -> Fixture {
    fixture_with_service_and_alias(pipeline, pipeline_owner, shared, service, false).await
}
#[cfg(target_os = "macos")]
async fn fixture_with_service_and_alias(
    pipeline: bool,
    pipeline_owner: bool,
    shared: Option<std::sync::Arc<RuntimeOwner>>,
    service: Option<(&Runtime, &Config)>,
    alias: bool,
) -> Fixture {
    fixture_with_catalog(pipeline, pipeline_owner, shared, service, alias, None).await
}
#[cfg(target_os = "macos")]
async fn fixture_with_catalog(
    pipeline: bool,
    pipeline_owner: bool,
    shared: Option<std::sync::Arc<RuntimeOwner>>,
    service: Option<(&Runtime, &Config)>,
    alias: bool,
    command: Option<TestCommand>,
) -> Fixture {
    fixture_with_commands(
        pipeline,
        pipeline_owner,
        shared,
        service,
        alias,
        command.map(|c| vec![c]),
    )
    .await
}
#[cfg(target_os = "macos")]
async fn fixture_with_commands(
    pipeline: bool,
    pipeline_owner: bool,
    shared: Option<std::sync::Arc<RuntimeOwner>>,
    service: Option<(&Runtime, &Config)>,
    alias: bool,
    commands: Option<Vec<TestCommand>>,
) -> Fixture {
    fixture_build(
        pipeline,
        pipeline_owner,
        shared,
        service,
        alias,
        commands,
        None,
    )
    .await
    .unwrap()
}
#[cfg(target_os = "macos")]
struct FixtureInputs {
    max_fix_rounds: Option<u32>,
    clis: Option<crate::config::PipelineClis>,
    codex_pin: Option<String>,
    claude_pin: Option<String>,
    path_prefix: Vec<std::path::PathBuf>,
    task: TaskDefinition,
    qualification: std::sync::Arc<std::sync::Mutex<Value>>,
}
#[cfg(target_os = "macos")]
async fn fixture_build(
    pipeline: bool,
    pipeline_owner: bool,
    shared: Option<std::sync::Arc<RuntimeOwner>>,
    service: Option<(&Runtime, &Config)>,
    alias: bool,
    commands: Option<Vec<TestCommand>>,
    inputs: Option<FixtureInputs>,
) -> anyhow::Result<Fixture> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("source");
    std::fs::create_dir(&root)?;
    let fresh = shared.is_none();
    let owner = match shared {
        Some(owner) => owner,
        None => RuntimeOwner::open_mode(
            &dir.path().join("state/state.db"),
            if pipeline_owner {
                crate::config::ExecutionMode::CliPipeline
            } else {
                crate::config::ExecutionMode::ManagedNative
            },
        )?,
    };
    let mut config = service
        .map(|(_, config)| config.clone())
        .unwrap_or_default();
    if pipeline_owner && service.is_none() {
        let mut pins = crate::execution::pipeline::test_support::config(&owner, dir.path());
        if let Some(inputs) = &inputs {
            if let Some(clis) = &inputs.clis {
                pins.clis = clis.clone();
            }
            // Set both fake output and expected version before the first qualification.
            if let Some(pin) = &inputs.codex_pin {
                let fake = crate::execution::pipeline::test_support::FakeCli {
                    directory: pins.clis.codex.executable.parent().unwrap().into(),
                    cli: pins.clis.codex.clone(),
                };
                fake.control("version", pin);
                pins.clis.codex.version = pin.clone();
            }
            if let Some(pin) = &inputs.claude_pin {
                let fake = crate::execution::pipeline::test_support::FakeCli {
                    directory: pins.clis.claude.executable.parent().unwrap().into(),
                    cli: pins.clis.claude.clone(),
                };
                fake.control("version", pin);
                pins.clis.claude.version = pin.clone();
            }
            pins.path_prefix = inputs.path_prefix.clone();
        }
        if alias {
            let path = pins.clis.codex.executable.with_file_name("alias");
            std::os::unix::fs::symlink(&pins.clis.codex.executable, &path)?;
            pins.clis.codex.executable = path;
        }
        if fresh {
            let qualified =
                crate::execution::pipeline::test_support::qualify_fixture(&owner, &pins).await;
            if let Some(inputs) = &inputs {
                *inputs.qualification.lock().unwrap() = json!(owner.store.lock().unwrap()
                    .pipeline_qualifications(&owner)?.iter().map(|row| json!({"subject":row.subject,
                        "state":row.state,"version":row.version_text,"reason":row.body.get("reason"),"stage":row.body.get("stage")}))
                    .collect::<Vec<_>>());
            }
            qualified?;
        }
        config.execution.mode = crate::config::ExecutionMode::CliPipeline;
        config.pipeline = Some(pins);
    }
    config.agents.insert(
        "codex".into(),
        AgentConfig {
            provider: Some("codex".into()),
            command: vec!["/usr/bin/true".into()],
            ..Default::default()
        },
    );
    config.agents.insert(
        "claude".into(),
        AgentConfig {
            provider: Some("claude".into()),
            command: vec!["/usr/bin/true".into()],
            ..Default::default()
        },
    );
    let owned_runtime = service
        .is_none()
        .then(|| Runtime::new(owner.clone(), config.clone()))
        .transpose()?;
    let runtime = service
        .map(|(runtime, _)| runtime)
        .or(owned_runtime.as_ref())
        .context("fixture runtime missing")?;
    let (stream, _peer) = tokio::net::UnixStream::pair()?;
    let ingress = HumanIngress::from_connection(runtime, &stream)?;
    // The ingress records identity only. Drain the temporary Runtime's owner custody
    // before returning a fixture that may later hand the owner lock to a daemon.
    if let Some(runtime) = owned_runtime {
        runtime.shutdown().await?;
        drop(runtime);
    }
    let mut store = owner.store.lock().unwrap();
    let mut project = Project::new(
        "pipeline".into(),
        root.canonicalize()?,
        format!("local-{}", Uuid::new_v4()),
        "main".into(),
    );
    store.put_project(&mut project)?;
    let proposal = TestsProfile {
        commands: commands.unwrap_or_else(|| {
            vec![TestCommand {
                id: "test".into(),
                category: Category::Tests,
                program: "/usr/bin/true".into(),
                args: vec![project.id.to_string()],
                cwd: ".".into(),
                timeout_seconds: 1,
                drain_seconds: 1,
                stdout_bytes: 1024,
                stderr_bytes: 1024,
            }]
        }),
        applicability: BTreeMap::from([
            (Category::Tests, Applicability::Required),
            (
                Category::Typecheck,
                Applicability::NotApplicable {
                    reason: "fixture".into(),
                },
            ),
            (
                Category::Lint,
                Applicability::NotApplicable {
                    reason: "fixture".into(),
                },
            ),
            (
                Category::Build,
                Applicability::NotApplicable {
                    reason: "fixture".into(),
                },
            ),
        ]),
    };
    let admitted = AdmittedProfile::admit(proposal)?;
    let digest =
        store.admit_verification_profile(project.id, project.version, owner.epoch, &admitted)?;
    let max_fix_rounds = inputs.as_ref().and_then(|i| i.max_fix_rounds);
    let mut plan = GoalPlan {
        execution: None,
        definition: GoalDefinition {
            title: "goal".into(),
            objective: "objective".into(),
            criteria: vec![CriterionDefinition {
                id: "verified".into(),
                description: "pass".into(),
                evaluator: CriterionEvaluator::RequiredTasksVerified,
            }],
            constraints: vec![],
            non_goals: vec![],
            source_refs: vec![],
        },
        tasks: vec![inputs.map(|i| i.task).unwrap_or(TaskDefinition {
            key: "task".into(),
            title: "task".into(),
            acceptance_criteria: vec!["pass".into()],
            executor: "codex".into(),
            reviewers: vec!["claude".into()],
            workflow: WorkflowClass::Standard,
            risk: RiskClass::R2,
        })],
        dependencies: vec![],
    };
    let mut profile = fixture_profile(digest);
    if let Some(pins) = config.pipeline.as_ref() {
        profile.clis_sha256 = crate::runtime::control::pipeline_clis_digest(pins)?;
    }
    if let Some(max) = max_fix_rounds {
        profile.body["max_fix_rounds"] = json!(max);
    }
    profile.policy_sha256 = profile.policy_digest()?;
    if pipeline {
        plan.execution = Some(profile.body.clone());
    }
    let validated = plan.clone().validate(&config)?;
    let request = ControlRequest {
        request_id: Uuid::new_v4(),
        instance: owner.instance.clone(),
        epoch: owner.epoch,
        action: ControlAction::CreateGoal {
            project: project.id,
            expected_project: project.version,
            plan,
        },
    };
    let response = if pipeline {
        store.pipeline_accept_goal(&ingress, &request, &validated, &profile)?
    } else {
        store.accept_runtime_goal(&ingress, &request, &validated, &"a".repeat(64))?
    };
    let ControlResponse::GoalAccepted { goal, .. } = response else {
        bail!("Goal acceptance failed")
    };
    let task = store
        .tasks(project.id, Some(goal))?
        .first()
        .context("fixture Task missing")?
        .id;
    drop(store);
    Ok(Fixture {
        config,
        accepted: request,
        validated,
        profile,
        _dir: dir,
        owner,
        ingress,
        goal,
        task,
        project: project.id,
    })
}
#[cfg(target_os = "macos")]
impl Fixture {
    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.owner.store.lock().unwrap()
    }
    fn claim(&self) -> String {
        self.claim_in(None)
    }
    fn claim_in(&self, worktree: Option<&Path>) -> String {
        let id = Uuid::new_v4().to_string();
        let run = PipelineRun {
            id: id.clone(),
            kind: "task".into(),
            task_id: Some(self.task),
            goal_id: self.goal,
            project_id: self.project,
            owner_epoch: self.owner.epoch,
            version: 0,
            state: "running".into(),
            round: 0,
            base_commit: "a".repeat(40),
            head_commit: "a".repeat(40),
            worktree: Some(
                worktree
                    .map(|p| p.to_str().unwrap().to_owned())
                    .unwrap_or_else(|| format!("/pipeline/{id}")),
            ),
            branch: Some(format!("rrx/pipeline/{id}")),
            body: json!({}),
        };
        let first = planned(&id, 1, 1, "prepare");
        self.store()
            .pipeline_claim_run(&self.owner, &run, 1, &first, Some(&create_journal(self)))
            .unwrap();
        id
    }
    fn cursor(&self, id: &str) -> PipelineCursor {
        let store = self.store();
        let view = store.pipeline_task_view(self.goal, self.task).unwrap();
        let run = view.runs.iter().find(|r| r.id == id).unwrap();
        let step = view.steps.last().unwrap();
        PipelineCursor {
            run_id: id.into(),
            run_version: run.version,
            seq: step.seq,
            attempt: step.attempt,
            step_version: step.version,
            wait_version: view.provider_wait.map(|w| w.version),
        }
    }
    fn advance_prepare(&self, id: &str) {
        let cursor = self.cursor(id);
        self.store()
            .pipeline_begin_launch(&self.owner, &cursor, None, None, &json!({}))
            .unwrap();
        let create = self
            .store()
            .pipeline_goal_view(self.goal)
            .unwrap()
            .journals
            .into_iter()
            .find(|j| j.kind == "goal_create" && j.state == "pending");
        if let Some(create) = create {
            let cursor = self.cursor(id);
            self.store()
                .pipeline_release_settle(
                    &self.owner,
                    &cursor,
                    &create.id,
                    create.version,
                    &create.new_commit,
                )
                .unwrap();
        }
        let cursor = self.cursor(id);
        self.store()
            .pipeline_adopt(&self.owner, &cursor, &json!({}))
            .unwrap();
    }
    fn process_step(&self, id: &str, kind: &str) {
        self.advance_prepare(id);
        let next = planned(id, 2, 1, kind);
        if kind == "implement" {
            let cursor = self.cursor(id);
            self.store()
                .pipeline_plan_next(&self.owner, &cursor, &next, true)
                .unwrap();
        } else {
            // Other kinds follow an Executor commit or a round decision.
            self.seed_next(id, &next);
        }
    }
    /// Plans a decision-only step so a test of a later boundary can start there.
    fn seed_next(&self, id: &str, next: &PipelineStep) {
        let cursor = self.cursor(id);
        self.store()
            .pipeline_seed_step(&self.owner, &cursor, next)
            .unwrap();
    }
    /// Sets up journal lifecycle tests without running a review round.
    fn seed_release_begin(&self, cursor: &PipelineCursor, journal: &PipelineJournal) -> Result<()> {
        let mut store = self.store();
        let tx = store
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (run, step) = release_start_rows(&tx, &self.owner, cursor)?;
        write_release_intent(&tx, &self.owner, &run, step, journal, json!({}))?;
        tx.commit()?;
        Ok(())
    }
    /// Applies the decision's adoption to the staged last step for later-boundary tests.
    fn adopt_staged(&self, id: &str) {
        let store = self.store();
        let step = store
            .pipeline_task_view(self.goal, self.task)
            .unwrap()
            .steps
            .pop()
            .unwrap();
        assert!(
            step.run_id == id
                && step.state == "exited"
                && step.body["round_result_validated"] == true
        );
        raw_step(&store, &step, self.owner.epoch, "adopted").unwrap();
    }

    fn launching(&self, id: &str, kind: &str) {
        self.process_step(id, kind);
        let cursor = self.cursor(id);
        self.store()
            .pipeline_begin_launch(
                &self.owner,
                &cursor,
                Some("0123456789abcdef"),
                Some(&rrx_process_tracker::launch_mark().unwrap()),
                &json!({}),
            )
            .unwrap();
    }
    fn unknown(&self, id: &str) {
        self.launching(id, "implement");
        let cursor = self.cursor(id);
        self.store()
            .pipeline_record_launch_unknown(&self.owner, &cursor, "lost")
            .unwrap();
    }
}

#[cfg(target_os = "macos")]
mod b4;
mod b5;
#[cfg(target_os = "macos")]
mod b9;
#[cfg(target_os = "macos")]
fn fixture_profile(digest: String) -> PipelineProfile {
    let mut profile = PipelineProfile {
        policy_sha256: String::new(),
        clis_sha256: "b".repeat(64),
        tests_profile_digest: digest,
        body: json!({"max_fix_rounds":2,"max_limit_waits":3,"blocking_severity":"high","task_scopes":{"task":["src/**"]}}),
    };
    profile.policy_sha256 = profile.policy_digest().unwrap();
    profile
}
#[cfg(target_os = "macos")]
fn planned(run: &str, seq: u32, attempt: u32, kind: &str) -> PipelineStep {
    PipelineStep {
        run_id: run.into(),
        seq,
        attempt,
        kind: kind.into(),
        provider: match kind {
            "implement" | "fix" | "confirm" => Some("codex".into()),
            "review" => Some("claude".into()),
            _ => None,
        },
        owner_epoch: 0,
        round: 0,
        state: "planned".into(),
        version: 0,
        cookie: None,
        pid: None,
        birth: None,
        step_base: "a".repeat(40),
        input_sha256: "a".repeat(64),
        result_commit: None,
        result_tree: None,
        body: if kind == "test" {
            json!({"command_id":"test","command_index":0})
        } else {
            json!({})
        },
    }
}
#[cfg(target_os = "macos")]
fn death() -> PipelineDeathEvidence {
    PipelineDeathEvidence {
        launch_checked: true,
        leader_birth_matched: true,
        leader_exit_observed: true,
        group_kill_delivered: true,
        leader_reaped: true,
        group_empty: true,
        discovery_complete: true,
        matching_processes: 0,
        discovery_attempts: 1,
    }
}
#[cfg(target_os = "macos")]
fn raw_step(store: &Store, step: &PipelineStep, epoch: u64, state: &str) -> Result<()> {
    let version = step.version + 1;
    let body = stamped(&step.body, version, state, epoch)?;
    store.connection.execute("UPDATE pipeline_steps SET owner_epoch=?1,version=?2,state=?3,body=?4 WHERE run_id=?5 AND seq=?6 AND attempt=?7",params![epoch,version,state,body,step.run_id,step.seq,step.attempt])?;
    Ok(())
}
#[cfg(target_os = "macos")]
fn recovery(f: &Fixture, id: &str, action: &str) -> PipelineRecoveryRequest {
    PipelineRecoveryRequest {
        request_id: Uuid::new_v4(),
        cursor: f.cursor(id),
        then_action: action.into(),
        reason: "operator decision".into(),
    }
}
#[cfg(target_os = "macos")]
fn recovery_evidence() -> PipelineRecoveryEvidence {
    PipelineRecoveryEvidence {
        discovery_complete: true,
        matching_processes: 0,
        workspace_verified: true,
        journal: None,
        body: json!({}),
        agent_diff: None,
    }
}

#[cfg(target_os = "macos")]
fn complete_task(f: &Fixture) -> String {
    let id = f.claim();
    f.advance_prepare(&id);
    f.seed_next(&id, &planned(&id, 2, 1, "release"));
    let journal = release_journal(f, &id);
    let cursor = f.cursor(&id);
    f.seed_release_begin(&cursor, &journal).unwrap();
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_release_settle(&f.owner, &cursor, &journal.id, 1, &journal.new_commit)
        .unwrap();
    id
}

/// A planned release without an approved round cannot create a journal.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn release_intent_requires_round_approval() {
    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.advance_prepare(&id);
    f.seed_next(&id, &planned(&id, 2, 1, "release"));
    let cursor = f.cursor(&id);
    let journal = release_journal(&f, &id);
    let mut store = f.store();
    let before = store.pipeline_goal_view(f.goal).unwrap();
    assert!(
        store
            .pipeline_release_begin(&f.owner, &cursor, &journal)
            .is_err(),
        "release without review must refuse a journal"
    );
    assert_eq!(
        store
            .pipeline_begin_launch(&f.owner, &cursor, None, None, &json!({}))
            .unwrap_err()
            .to_string(),
        "pipeline_release_intent_required"
    );
    let after = store.pipeline_goal_view(f.goal).unwrap();
    assert_eq!(after.steps, before.steps);
    assert_eq!(after.journals, before.journals);
}
#[cfg(target_os = "macos")]
fn goal_check_run(f: &Fixture) -> PipelineRun {
    complete_task(f);
    goal_check_run_at(f, "a".repeat(40))
}

#[cfg(target_os = "macos")]
fn goal_check_run_at(f: &Fixture, head: String) -> PipelineRun {
    PipelineRun {
        id: Uuid::new_v4().to_string(),
        kind: "goal".into(),
        task_id: None,
        goal_id: f.goal,
        project_id: f.project,
        owner_epoch: 0,
        version: 0,
        state: "running".into(),
        round: 0,
        base_commit: head.clone(),
        head_commit: head,
        worktree: None,
        branch: None,
        body: json!({}),
    }
}

#[cfg(target_os = "macos")]
fn claim_goal_check(f: &Fixture, run: PipelineRun) -> PipelineCursor {
    let mut first = planned(&run.id, 1, 1, "test");
    first.step_base = run.head_commit.clone();
    f.store()
        .pipeline_claim_run(&f.owner, &run, 1, &first, None)
        .unwrap();
    PipelineCursor {
        run_id: run.id,
        run_version: 1,
        seq: 1,
        attempt: 1,
        step_version: 1,
        wait_version: None,
    }
}

#[cfg(target_os = "macos")]
fn exit_goal_check(f: &Fixture, mut cursor: PipelineCursor) -> PipelineCursor {
    f.store()
        .pipeline_begin_launch(
            &f.owner,
            &cursor,
            Some("0123456789abcdef"),
            Some(&rrx_process_tracker::launch_mark().unwrap()),
            &json!({}),
        )
        .unwrap();
    cursor.step_version += 1;
    f.store()
        .pipeline_record_exit(&f.owner, &cursor, &death(), None, &json!({"exit_code":0,"signal":null,"timed_out":false,"overflow":false,"issue":null,"stdout":{"bytes":0,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","complete":true},"stderr":{"bytes":0,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","complete":true}}))
        .unwrap();
    cursor.step_version += 1;
    cursor
}

#[cfg(target_os = "macos")]
fn complete_goal(f: &Fixture) {
    let cursor = exit_goal_check(f, claim_goal_check(f, goal_check_run(f)));
    f.store()
        .pipeline_complete_goal(&f.owner, &cursor, 1, "test")
        .unwrap();
}

#[cfg(target_os = "macos")]
async fn two_goal_checks() -> (tempfile::TempDir, Fixture) {
    let commands = ["test", "second"]
        .map(|id| TestCommand {
            id: id.into(),
            category: Category::Tests,
            program: "/usr/bin/true".into(),
            args: vec![id.into()],
            cwd: ".".into(),
            timeout_seconds: 1,
            drain_seconds: 1,
            stdout_bytes: 1024,
            stderr_bytes: 1024,
        })
        .to_vec();
    fixture_with_modeled_qualification(Some(commands)).await
}

/// A nonfinal Goal test and its cleanup cannot be adopted without its successor.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn goal_check_successor_is_atomic() {
    let (_owner_dir, f) = two_goal_checks().await;
    let first = exit_goal_check(&f, claim_goal_check(&f, goal_check_run(&f)));
    let evidence = json!({"command_id":"test","result":"pass"});
    let mut store = f.store();
    let before = store.pipeline_goal_view(f.goal).unwrap();
    assert!(
        store.pipeline_adopt(&f.owner, &first, &evidence).is_err(),
        "generic adoption must not advance a Goal test"
    );
    store
        .connection
        .authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Insert {
                table_name: "pipeline_steps",
            } => Authorization::Deny,
            _ => Authorization::Allow,
        }));
    assert!(
        store
            .pipeline_advance_goal_test(&f.owner, &first, &evidence)
            .is_err()
    );
    store
        .connection
        .authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
    let after = store.pipeline_goal_view(f.goal).unwrap();
    assert_eq!(after.steps, before.steps);
    assert_eq!(after.pending_cleanup, before.pending_cleanup);

    store
        .pipeline_advance_goal_test(&f.owner, &first, &evidence)
        .unwrap();
    let advanced = store.pipeline_goal_view(f.goal).unwrap();
    let mut steps = advanced.steps.iter().filter(|s| s.run_id == first.run_id);
    let adopted = steps.next().unwrap();
    assert_eq!(adopted.state, "adopted");
    let planned = steps.next().unwrap();
    assert_eq!((planned.seq, planned.attempt), (2, 1));
    assert_eq!(planned.state, "planned");
    assert_eq!(planned.step_base, adopted.step_base);
    assert_eq!(planned.body["command_index"], 1);
    assert_eq!(planned.body["command_id"], "second");
    assert!(steps.next().is_none());
    assert!(advanced.pending_cleanup.iter().any(|receipt| {
        receipt.run_id == first.run_id
            && receipt.seq == first.seq
            && receipt.attempt == first.attempt
    }));
    assert_eq!(
        store.goal(f.goal).unwrap().unwrap().state,
        GoalState::Running
    );
    assert!(
        store
            .pipeline_advance_goal_test(&f.owner, &first, &evidence)
            .is_err()
    );
    let second = PipelineCursor {
        seq: planned.seq,
        attempt: planned.attempt,
        step_version: planned.version,
        ..first
    };
    drop(store);
    let second = exit_goal_check(&f, second);
    let mut store = f.store();
    store
        .pipeline_complete_goal(&f.owner, &second, 1, "second")
        .unwrap();
    assert_eq!(
        store.goal(f.goal).unwrap().unwrap().state,
        GoalState::Completed
    );
}

/// A Goal check requires an ordered prefix of passing commands through completion.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn goal_check_requires_ordered_passes() {
    let (_owner_dir, f) = two_goal_checks().await;
    let run = goal_check_run(&f);
    let mut skipped = planned(&run.id, 1, 1, "test");
    skipped.body = json!({"command_index":1,"command_id":"second"});
    assert!(
        f.store()
            .pipeline_claim_run(&f.owner, &run, 1, &skipped, None)
            .is_err(),
        "claim must refuse a skipped first command"
    );
    let first = exit_goal_check(&f, claim_goal_check(&f, run));
    {
        let mut store = f.store();
        let tx = store.connection.transaction().unwrap();
        let mut step = read_step(&tx, &first.run_id, first.seq, first.attempt).unwrap();
        // Model an intermediate result adopted before successor planning was atomic.
        step.state = "adopted".into();
        step.body["adoption"] = json!({"command_id":"test","result":"pass"});
        write_step(&tx, &f.owner, &step).unwrap();
        tx.commit().unwrap();
        let cursor = PipelineCursor {
            step_version: first.step_version + 1,
            ..first.clone()
        };
        let mut next = planned(&first.run_id, 2, 1, "test");
        assert!(
            store
                .pipeline_plan_next(&f.owner, &cursor, &next, true)
                .is_err(),
            "legacy planning must not repeat the first command"
        );
        next.body = skipped.body;
        store
            .pipeline_plan_next(&f.owner, &cursor, &next, true)
            .unwrap();
    }
    let last = exit_goal_check(
        &f,
        PipelineCursor {
            seq: 2,
            step_version: 1,
            ..first
        },
    );

    let mut store = f.store();
    // Model a legacy writer that adopted a failed command and separately planned the next one.
    store
        .connection
        .execute_batch("DROP TRIGGER pipeline_steps_transition")
        .unwrap();
    store.connection.execute(
        "UPDATE pipeline_steps SET body=json_set(body,'$.exit.exit_code',1,'$.adoption.result','fail')
         WHERE run_id=?1 AND seq=1 AND attempt=1",
        [&last.run_id],
    ).unwrap();
    store
        .pipeline_complete_goal(&f.owner, &last, 1, "second")
        .unwrap();
    let held = read_step(&store.connection, &last.run_id, last.seq, last.attempt).unwrap();
    assert_eq!(held.state, "held");
    assert_eq!(held.body["reason"], "goal_check_sequence_invalid");
    assert_eq!(
        store.goal(f.goal).unwrap().unwrap().state,
        GoalState::Running
    );
    let mut retry = PipelineRecoveryRequest {
        request_id: Uuid::new_v4(),
        cursor: PipelineCursor {
            run_version: read_run(&store.connection, &last.run_id).unwrap().version,
            step_version: held.version,
            ..last
        },
        then_action: "retry".into(),
        reason: "recover an inconsistent Goal check".into(),
    };
    assert_eq!(
        store
            .pipeline_recovery_preflight(&f.owner, &f.ingress, &retry)
            .unwrap_err()
            .to_string(),
        "goal_check_sequence_invalid"
    );
    retry.then_action = "abandon_run".into();
    assert!(
        store
            .pipeline_recovery_preflight(&f.owner, &f.ingress, &retry)
            .is_ok()
    );
}
#[cfg(target_os = "macos")]
fn no_replace(f: &Fixture, table: &str) {
    let store = f.store();
    store
        .connection
        .pragma_update(None, "recursive_triggers", false)
        .unwrap();
    let before: u64 = store
        .connection
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap();
    assert!(before > 0);
    let error = store
        .connection
        .execute(
            &format!("INSERT OR REPLACE INTO {table} SELECT * FROM {table} LIMIT 1"),
            [],
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("pipeline row cannot be replaced"),
        "{table}: {error}"
    );
    assert_eq!(
        store
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, u64>(0))
            .unwrap(),
        before
    );
}
/// Accepted mode records reject replacement with recursive triggers disabled.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_profile_no_replace() {
    let f = fixture().await;
    no_replace(&f, "goal_execution_profiles");
}
/// Run identity cannot be replaced through a conflicting primary key.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_run_no_replace() {
    let f = fixture().await;
    f.claim();
    no_replace(&f, "pipeline_runs");
}
/// Step attempts cannot be replaced through a conflicting primary key.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_step_no_replace() {
    let f = fixture().await;
    f.claim();
    no_replace(&f, "pipeline_steps");
}
/// Operator recovery records reject replacement after their response is stored.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recovery_no_replace() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let request = recovery(&f, &id, "retry");
    f.store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
        .unwrap();
    no_replace(&f, "pipeline_recoveries");
}
/// Ref journals reject replacement after release settlement.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_journal_no_replace() {
    let f = fixture().await;
    f.claim();
    no_replace(&f, "pipeline_ref_journal");
}
/// Epoch qualification records reject replacement of the same subject.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_qualification_no_replace() {
    let f = fixture().await;
    let id = f.claim();
    f.process_step(&id, "implement");
    no_replace(&f, "pipeline_qualifications");
}
/// Goal completion evidence cannot be replaced after completion.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_completion_no_replace() {
    let f = fixture().await;
    complete_goal(&f);
    no_replace(&f, "pipeline_goal_completions");
}
/// The global provider wait cannot be reset by replacing its singleton row.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_wait_no_replace() {
    let f = fixture().await;
    {
        let mut store = f.store();
        let tx = store.connection.transaction().unwrap();
        write_wait(&tx, &f.owner, &initial_wait(&f.owner)).unwrap();
        tx.commit().unwrap();
    }
    no_replace(&f, "pipeline_limit_wait");
}

/// A pipeline claim refuses Goals without an accepted pipeline mode record.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_pipeline_refuses_native_goal() {
    let f = fixture_with_modes(false, true, None).await;
    let id = Uuid::new_v4().to_string();
    let run = PipelineRun {
        id: id.clone(),
        kind: "task".into(),
        task_id: Some(f.task),
        goal_id: f.goal,
        project_id: f.project,
        owner_epoch: 0,
        version: 0,
        state: "running".into(),
        round: 0,
        base_commit: "a".repeat(40),
        head_commit: "a".repeat(40),
        worktree: Some(format!("/pipeline/{id}")),
        branch: Some(format!("rrx/pipeline/{id}")),
        body: json!({}),
    };
    assert!(
        f.store()
            .pipeline_claim_run(
                &f.owner,
                &run,
                1,
                &planned(&id, 1, 1, "prepare"),
                Some(&create_journal(&f))
            )
            .unwrap_err()
            .to_string()
            .contains("ExecutionModeMismatch")
    );
}
/// A terminal step cannot return to a runnable state through raw SQL.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_terminal_step_cannot_restart() {
    let f = fixture().await;
    let id = f.claim();
    f.advance_prepare(&id);
    let store = f.store();
    let step = read_step(&store.connection, &id, 1, 1).unwrap();
    assert!(raw_step(&store, &step, f.owner.epoch, "running").is_err());
}
/// Release settlement preserves terminal journal decisions.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_terminal_journal_cannot_reopen() {
    let f = fixture().await;
    let id = complete_task(&f);
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    let mut journal = tx
        .query_row(
            &format!("SELECT {JOURNAL_COLUMNS} FROM pipeline_ref_journal WHERE run_id=?1"),
            [&id],
            journal_row,
        )
        .unwrap();
    journal.state = "pending".into();
    assert!(write_journal(&tx, &f.owner, &journal).is_err());
}

/// Recovery retry commits its first response once and replays it before stale versions.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recover_retry_replays_once() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let request = recovery(&f, &id, "retry");
    let first = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
        .unwrap();
    let second = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first.next_attempt, Some(2));
    let store = f.store();
    assert_eq!(
        store
            .connection
            .query_row("SELECT count(*) FROM pipeline_recoveries", [], |r| r
                .get::<_, u64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .pipeline_task_view(f.goal, f.task)
            .unwrap()
            .steps
            .len(),
        3
    );
}
/// Recovery abandonment commits its first response once and replays it after termination.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recover_abandon_replays_once() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let request = recovery(&f, &id, "abandon_run");
    let first = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
        .unwrap();
    let second = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first.state, "abandoned");
    assert_eq!(
        f.store()
            .connection
            .query_row("SELECT count(*) FROM pipeline_recoveries", [], |r| r
                .get::<_, u64>(0))
            .unwrap(),
        1
    );
}
/// A recovery with stale independent step version writes no acknowledgement.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recover_stale_step_rolls_back() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let mut request = recovery(&f, &id, "retry");
    request.cursor.step_version -= 1;
    assert!(
        f.store()
            .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
            .is_err()
    );
    assert_eq!(
        f.store()
            .connection
            .query_row("SELECT count(*) FROM pipeline_recoveries", [], |r| r
                .get::<_, u64>(0))
            .unwrap(),
        0
    );
}
/// A live matching process prevents operator recovery even with current versions.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recover_requires_empty_discovery() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let request = recovery(&f, &id, "retry");
    let mut evidence = recovery_evidence();
    evidence.matching_processes = 1;
    assert!(
        f.store()
            .pipeline_recover(&f.owner, &f.ingress, &request, &evidence)
            .is_err()
    );
}
/// Unknown steps cannot become runnable without an operator recovery record.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_unknown_cannot_restart() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let store = f.store();
    let step = store
        .pipeline_task_view(f.goal, f.task)
        .unwrap()
        .steps
        .pop()
        .unwrap();
    assert!(raw_step(&store, &step, f.owner.epoch, "running").is_err());
}
/// Agent steps reject a NULL provider independently of Store validation.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_agent_null_provider_rejected() {
    let f = fixture().await;
    let id = f.claim();
    f.advance_prepare(&id);
    let mut next = planned(&id, 2, 1, "implement");
    next.provider = None;
    let cursor = f.cursor(&id);
    assert!(
        f.store()
            .pipeline_plan_next(&f.owner, &cursor, &next, true)
            .is_err()
    );
}
/// A pipeline run cannot be abandoned while an unknown step may still be alive.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_abandon_rejects_unknown() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    let mut run = read_run(&tx, &id).unwrap();
    run.state = "abandoned".into();
    assert!(write_run(&tx, &f.owner, &run).is_err());
}
/// Native candidate enumeration excludes accepted pipeline Goals.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_native_candidates_exclude_pipeline() {
    let f = fixture().await;
    let page = f
        .store()
        .ready_driver_candidates(&f.owner.instance, f.owner.epoch, None, 4)
        .unwrap();
    assert!(matches!(page,crate::state::CandidatePage::Rows{keys,..} if keys.is_empty()));
}

/// A takeover fences stale step writes at the trigger without invoking the API guard.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_stale_step_trigger_after_takeover() {
    use crate::execution::owner::reopen_owner_for_test;

    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let epoch = f.owner.epoch;
    let path = f.owner.state_path().to_path_buf();
    let goal = f.goal;
    let task = f.task;
    drop(f.ingress);
    let released = std::sync::Arc::downgrade(&f.owner);
    drop(f.owner);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while released.upgrade().is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "owner custody not released"
        );
        tokio::task::yield_now().await;
    }
    let owner = reopen_owner_for_test(&released, || {
        RuntimeOwner::open_mode(&path, crate::config::ExecutionMode::CliPipeline)
    })
    .unwrap();
    assert!(owner.epoch > epoch);
    let mut store = owner.store.lock().unwrap();
    let expected = store.pipeline_takeover_view().unwrap();
    store.pipeline_take_over(&owner, &expected).unwrap();
    let step = store
        .pipeline_task_view(goal, task)
        .unwrap()
        .steps
        .pop()
        .unwrap();
    assert!(
        raw_step(&store, &step, epoch, &step.state)
            .unwrap_err()
            .to_string()
            .contains("pipeline owner retired")
    );
    raw_step(&store, &step, owner.epoch, &step.state).unwrap();
}

#[cfg(target_os = "macos")]
mod b3;
#[cfg(target_os = "macos")]
mod round2;
/// Step versions advance exactly once on every permitted update.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_step_version_is_monotonic() {
    let f = fixture().await;
    let id = f.claim();
    let store = f.store();
    assert!(
        store
            .connection
            .execute(
                "UPDATE pipeline_steps SET version=version WHERE run_id=?1",
                [&id]
            )
            .is_err()
    );
    let step = read_step(&store.connection, &id, 1, 1).unwrap();
    raw_step(&store, &step, f.owner.epoch, "planned").unwrap();
}
/// Run versions advance exactly once on every permitted update.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_run_version_is_monotonic() {
    let f = fixture().await;
    let id = f.claim();
    let mut store = f.store();
    assert!(
        store
            .connection
            .execute(
                "UPDATE pipeline_runs SET version=version WHERE id=?1",
                [&id]
            )
            .is_err()
    );
    let tx = store.connection.transaction().unwrap();
    let run = read_run(&tx, &id).unwrap();
    write_run(&tx, &f.owner, &run).unwrap();
}
/// A held run requires an operator recovery record before becoming running.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_held_run_requires_recovery() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    let mut run = read_run(&tx, &id).unwrap();
    run.state = "running".into();
    assert!(write_run(&tx, &f.owner, &run).is_err());
}
/// A completed task run requires a done release journal in the same transaction.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_task_completion_requires_journal() {
    let f = fixture().await;
    let id = f.claim();
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    let mut run = read_run(&tx, &id).unwrap();
    run.state = "completed".into();
    assert!(write_run(&tx, &f.owner, &run).is_err());
}
/// A new step sequence requires an adopted predecessor.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_step_sequence_requires_adoption() {
    let f = fixture().await;
    let id = f.claim();
    f.advance_prepare(&id);
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    assert!(insert_step(&tx, &f.owner, &planned(&id, 3, 1, "test")).is_err());
}
/// A new attempt requires the previous attempt to be retryable.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_step_attempt_requires_retryable_predecessor() {
    let f = fixture().await;
    let id = f.claim();
    f.advance_prepare(&id);
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    assert!(insert_step(&tx, &f.owner, &planned(&id, 1, 2, "prepare")).is_err());
}
/// A recorded provider outcome cannot be changed after exit classification.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_provider_outcome_is_immutable() {
    let f = fixture().await;
    let id = f.claim();
    f.launching(&id, "implement");
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_record_exit(
            &f.owner,
            &cursor,
            &death(),
            Some("limit"),
            &json!({"exit_code":1}),
        )
        .unwrap();
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    let mut step = read_step(&tx, &id, 2, 1).unwrap();
    step.body["provider_outcome"] = json!("success");
    assert!(write_step(&tx, &f.owner, &step).is_err());
}
#[cfg(target_os = "macos")]
fn initial_wait(owner: &RuntimeOwner) -> PipelineLimitWait {
    PipelineLimitWait {
        owner_epoch: owner.epoch,
        version: 0,
        state: "waiting".into(),
        not_before: 1,
        backoff_ms: 120000,
        probe_run: None,
        probe_seq: None,
        probe_attempt: None,
        body: json!({}),
    }
}
/// Time passage alone cannot clear a provider wait.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_wait_cannot_clear_from_waiting() {
    let f = fixture().await;
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    write_wait(&tx, &f.owner, &initial_wait(&f.owner)).unwrap();
    let mut wait = read_wait(&tx).unwrap().unwrap();
    wait.state = "clear".into();
    wait.backoff_ms = 60000;
    assert!(write_wait(&tx, &f.owner, &wait).is_err());
}
/// A provider wait deadline cannot move backwards.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_wait_deadline_is_monotonic() {
    let f = fixture().await;
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    let mut wait = initial_wait(&f.owner);
    wait.not_before = 10;
    write_wait(&tx, &f.owner, &wait).unwrap();
    let mut wait = read_wait(&tx).unwrap().unwrap();
    wait.not_before = 9;
    wait.backoff_ms *= 2;
    assert!(write_wait(&tx, &f.owner, &wait).is_err());
    wait.not_before = 11;
    write_wait(&tx, &f.owner, &wait).unwrap();
}
/// A probe with a classified known success clears the global provider wait.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_wait_probe_success_clears() {
    let f = fixture().await;
    let id = f.claim();
    f.process_step(&id, "implement");
    {
        let mut store = f.store();
        let tx = store.connection.transaction().unwrap();
        write_wait(&tx, &f.owner, &initial_wait(&f.owner)).unwrap();
        tx.commit().unwrap();
    }
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_begin_launch(
            &f.owner,
            &cursor,
            Some("0123456789abcdef"),
            Some(&rrx_process_tracker::launch_mark().unwrap()),
            &json!({}),
        )
        .unwrap();
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_record_exit(
            &f.owner,
            &cursor,
            &death(),
            Some("success"),
            &json!({"exit_code":0,"signal":null,"timed_out":false,"overflow":false,"issue":null,"stdout":{"bytes":0,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","complete":true},"stderr":{"bytes":0,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","complete":true}}),
        )
        .unwrap();
    assert_eq!(
        f.store()
            .pipeline_mode_inventory()
            .unwrap()
            .provider_wait
            .unwrap()
            .state,
        "clear"
    );
}
/// A limited retry must keep its base and a probe without final output extends the wait.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_wait_probe_other_extends() {
    let (_owner_dir, f) = fixture_with_modeled_qualification(None).await;
    let id = f.claim();
    f.launching(&id, "implement");
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_record_exit(&f.owner, &cursor, &death(), Some("limit"), &json!({}))
        .unwrap();
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_record_limited(&f.owner, &cursor)
        .unwrap();

    let view = f.store().pipeline_task_view(f.goal, f.task).unwrap();
    let wait = view.provider_wait.unwrap();
    let previous = view.steps.last().unwrap();
    let mut retry = planned(&id, 2, 2, "implement");
    retry.step_base = "b".repeat(40);
    let cursor = f.cursor(&id);
    assert_eq!(
        f.store()
            .pipeline_plan_next(&f.owner, &cursor, &retry, true)
            .unwrap_err()
            .to_string(),
        "invalid pipeline retry attempt"
    );
    retry.step_base.clone_from(&previous.step_base);
    f.store()
        .pipeline_plan_next(&f.owner, &cursor, &retry, true)
        .unwrap();

    with_pipeline_clock(wait.not_before, || {
        let cursor = f.cursor(&id);
        assert_eq!(
            f.store()
                .pipeline_begin_launch(
                    &f.owner,
                    &cursor,
                    Some("abcdef0123456789"),
                    Some(&rrx_process_tracker::launch_mark().unwrap()),
                    &json!({}),
                )
                .unwrap(),
            PipelineLaunch::Started
        );
        let cursor = f.cursor(&id);
        f.store()
            .pipeline_finish_step(
                &f.owner,
                &cursor,
                &death(),
                PipelineExit {
                    outcome: Some("other"),
                    evidence: &json!({"exit_code":0,"issue":"last_output_invalid"}),
                    issue: Some("last_output_invalid"),
                },
            )
            .unwrap();
    });
    let view = f.store().pipeline_task_view(f.goal, f.task).unwrap();
    let after = view.provider_wait.unwrap();
    assert_eq!(after.state, "waiting");
    assert_eq!(after.not_before, wait.not_before + wait.backoff_ms);
    assert_eq!(after.backoff_ms, wait.backoff_ms * 2);
    assert_eq!(view.steps.last().unwrap().state, "rejected");
}
/// An unresolved probe cannot be cleared before its recorded successful exit.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_wait_clear_requires_successful_probe() {
    let f = fixture().await;
    let id = f.claim();
    f.process_step(&id, "implement");
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    write_wait(&tx, &f.owner, &initial_wait(&f.owner)).unwrap();
    let mut wait = read_wait(&tx).unwrap().unwrap();
    wait.state = "probing".into();
    wait.probe_run = Some(id);
    wait.probe_seq = Some(2);
    wait.probe_attempt = Some(1);
    write_wait(&tx, &f.owner, &wait).unwrap();
    let mut wait = read_wait(&tx).unwrap().unwrap();
    wait.state = "clear".into();
    wait.backoff_ms = 60000;
    wait.probe_run = None;
    wait.probe_seq = None;
    wait.probe_attempt = None;
    assert!(write_wait(&tx, &f.owner, &wait).is_err());
}
/// An open release journal prevents run abandonment until recovery settles it.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_abandon_requires_closed_journal() {
    let f = fixture().await;
    let id = f.claim();
    f.advance_prepare(&id);
    f.seed_next(&id, &planned(&id, 2, 1, "release"));
    let journal = release_journal(&f, &id);
    let cursor = f.cursor(&id);
    f.seed_release_begin(&cursor, &journal).unwrap();
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    let mut step = read_step(&tx, &id, 2, 1).unwrap();
    step.state = "interrupted".into();
    write_step(&tx, &f.owner, &step).unwrap();
    let mut run = read_run(&tx, &id).unwrap();
    run.state = "abandoned".into();
    assert!(write_run(&tx, &f.owner, &run).is_err());
}
#[cfg(target_os = "macos")]
fn create_journal(f: &Fixture) -> PipelineJournal {
    let mut journal = release_journal(f, "");
    journal.run_id = None;
    journal.kind = "goal_create".into();
    journal.old_commit = "0".repeat(40);
    journal
}
#[cfg(target_os = "macos")]
fn release_journal(f: &Fixture, id: &str) -> PipelineJournal {
    PipelineJournal {
        id: Uuid::new_v4().to_string(),
        goal_id: f.goal,
        project_id: f.project,
        run_id: Some(id.into()),
        kind: "task_release".into(),
        ref_name: format!("refs/heads/rrx/goal/{}", f.goal),
        old_commit: "a".repeat(40),
        new_commit: "a".repeat(40),
        owner_epoch: 0,
        state: "pending".into(),
        version: 0,
        body: json!({}),
    }
}
/// A recovery failure after writing its ack rolls back the entire ordered transaction.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recovery_midwrite_rollback() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let request = recovery(&f, &id, "retry");
    {
        let store = f.store();
        store
            .connection
            .authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
                AuthAction::Insert {
                    table_name: "pipeline_recoveries",
                } => Authorization::Deny,
                _ => Authorization::Allow,
            }));
    }
    assert!(
        f.store()
            .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
            .is_err()
    );
    let store = f.store();
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT count(*) FROM runtime_control_acks WHERE request_id=?1",
                [request.request_id.to_string()],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        0
    );
}
/// Request ID replay requires identical recovery action and arguments.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recovery_replay_checks_identity() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let mut request = recovery(&f, &id, "retry");
    f.store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
        .unwrap();
    request.reason = "changed action".into();
    assert!(
        f.store()
            .pipeline_recover(&f.owner, &f.ingress, &request, &recovery_evidence())
            .is_err()
    );
}
/// Native legacy classification refuses pipeline Goals at its owning gate.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_native_gate_excludes_pipeline() {
    let f = fixture().await;
    assert!(
        f.store()
            .managed_phase_required(&Scope {
                project_id: f.project,
                goal_id: Some(f.goal),
                task_id: Some(f.task)
            })
            .is_err()
    );
}
/// Inventory preserves unknown process evidence without advancing the epoch.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_inventory_is_read_only() {
    let f = fixture().await;
    let id = f.claim();
    f.unknown(&id);
    let before = f.cursor(&id);
    let out = f.store().pipeline_mode_inventory().unwrap();
    assert_eq!(out.pipeline_processes, 1);
    assert_eq!(out.pipeline_cookies, vec!["0123456789abcdef"]);
    assert_eq!(f.cursor(&id).run_version, before.run_version);
}

#[cfg(target_os = "macos")]
fn adopted_implementation(f: &Fixture) -> (String, String) {
    adopt_implementation_at(f, "b".repeat(40))
}

#[cfg(target_os = "macos")]
fn adopt_implementation_at(f: &Fixture, head: String) -> (String, String) {
    let id = f.claim();
    f.launching(&id, "implement");
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_record_exit(
            &f.owner,
            &cursor,
            &death(),
            Some("success"),
            &json!({"exit_code":0,"signal":null,"timed_out":false,"overflow":false,"issue":null,"stdout":{"bytes":0,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","complete":true},"stderr":{"bytes":0,"sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","complete":true}}),
        )
        .unwrap();
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_record_commit(&f.owner, &cursor, &head, &"c".repeat(40), &json!({}))
        .unwrap();
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_adopt(&f.owner, &cursor, &json!({}))
        .unwrap();
    (id, head)
}

#[cfg(target_os = "macos")]
fn held_release(f: &Fixture) -> (String, PipelineJournal) {
    let (id, head) = adopted_implementation(f);
    let mut next = planned(&id, 3, 1, "release");
    next.step_base = head.clone();
    f.seed_next(&id, &next);
    let mut j = release_journal(f, &id);
    j.new_commit = head;
    let cursor = f.cursor(&id);
    f.seed_release_begin(&cursor, &j).unwrap();
    let cursor = f.cursor(&id);
    f.store()
        .pipeline_hold(&f.owner, &cursor, "release_held", None)
        .unwrap();
    (id, j)
}
/// Abandon recovery closes an unapplied release journal before abandoning the run.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recovery_aborts_unapplied_release() {
    let f = fixture().await;
    let (id, j) = held_release(&f);
    let request = recovery(&f, &id, "abandon_run");
    let mut evidence = recovery_evidence();
    evidence.journal = Some(PipelineRecoveryJournal {
        id: j.id.clone(),
        version: 1,
        observed_commit: j.old_commit,
    });
    let response = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &evidence)
        .unwrap();
    assert_eq!(response.state, "abandoned");
    let mut store = f.store();
    let tx = store.connection.transaction().unwrap();
    let mut j = tx
        .query_row(
            &format!("SELECT {JOURNAL_COLUMNS} FROM pipeline_ref_journal WHERE id=?1"),
            [&j.id],
            journal_row,
        )
        .unwrap();
    assert_eq!(j.state, "aborted");
    assert!(write_journal(&tx, &f.owner, &j).is_err());
    j.state = "pending".into();
    assert!(write_journal(&tx, &f.owner, &j).is_err());
}
/// Abandon recovery records an already applied release as completed with stable replay.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recovery_completes_applied_release() {
    let f = fixture().await;
    let (id, j) = held_release(&f);
    let request = recovery(&f, &id, "abandon_run");
    let mut evidence = recovery_evidence();
    evidence.journal = Some(PipelineRecoveryJournal {
        id: j.id,
        version: 1,
        observed_commit: j.new_commit,
    });
    let first = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &evidence)
        .unwrap();
    let second = f
        .store()
        .pipeline_recover(&f.owner, &f.ingress, &request, &evidence)
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first.state, "completed");
    assert!(first.release_applied);
}
/// Recovery refuses an unexpected ref without recording an acknowledgement.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn b2_recovery_refuses_unexpected_ref() {
    let f = fixture().await;
    let (id, j) = held_release(&f);
    let request = recovery(&f, &id, "abandon_run");
    let mut evidence = recovery_evidence();
    evidence.journal = Some(PipelineRecoveryJournal {
        id: j.id,
        version: 1,
        observed_commit: "d".repeat(40),
    });
    assert!(
        f.store()
            .pipeline_recover(&f.owner, &f.ingress, &request, &evidence)
            .is_err()
    );
    assert_eq!(
        f.store()
            .connection
            .query_row(
                "SELECT count(*) FROM runtime_control_acks WHERE request_id=?1",
                [request.request_id.to_string()],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
        0
    );
}

#[cfg(target_os = "macos")]
mod fix1;
#[cfg(target_os = "macos")]
mod fix2;
#[cfg(target_os = "macos")]
mod fix3;

mod portable;
