//! Terminal metadata only. The Runtime's execution paths do not consume it.
use super::goals::owner_current;
use super::read::{self, Packed, READ_PAGE_BYTES, ReadAnswer};
use crate::cockpit::limits::COCKPIT_PAGE_DECODE_BYTES;
use crate::domain::{BindingId, Project, ProjectId, ProjectState, now_ms};
use crate::runtime::control::{
    COCKPIT_KEY_BYTES, COCKPIT_PAGE_MAXIMUM, CockpitCursor, CockpitKey, ControlAction,
    ControlRequest, ControlResponse, HumanIngress, Shown, TerminalBinding, TerminalBindingExpected,
    TerminalBindingGoal, TerminalBindingRow, TerminalBindingState, UnavailableReason, Withheld,
};
use crate::state::{Store, decode, read_tx};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, named_params, params};
use std::path::PathBuf;

// Reserve space for row metadata and the cursor in a one-row response.
const TERMINAL_BINDING_BODY_BYTES: usize = READ_PAGE_BYTES / 2;

impl Store {
    pub(crate) fn change_terminal_binding(
        &mut self,
        ingress: &HumanIngress,
        request: &ControlRequest,
    ) -> Result<ControlResponse> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        owner_current(&tx, ingress)?;
        let answer = match &request.action {
            ControlAction::TerminalBindingSet { .. } => set(&tx, &request.action)?,
            ControlAction::TerminalBindingClear { .. } => clear(&tx, &request.action)?,
            _ => anyhow::bail!("terminal binding write required"),
        };
        match answer {
            Ok(response) => {
                tx.commit()?;
                Ok(response)
            }
            Err(reason) => Ok(ControlResponse::Unavailable {
                request_id: request.request_id,
                reason,
            }),
        }
    }

    pub(crate) fn runtime_terminal_bindings(
        &self,
        ingress: &HumanIngress,
        project: Option<ProjectId>,
        after: Option<&CockpitCursor>,
        maximum: usize,
    ) -> Result<ReadAnswer> {
        read::maximum_valid(maximum)?;
        ensure!(
            maximum <= COCKPIT_PAGE_MAXIMUM,
            "cockpit page maximum outside supported range"
        );
        let tx = self.connection.unchecked_transaction()?;
        owner_current(&tx, ingress)?;
        let answer = list(&tx, ingress.identity().1, project, after, maximum)?;
        read::finish(tx, answer)
    }
}

fn project_version(tx: &Transaction<'_>, project: ProjectId) -> Result<Option<u64>> {
    Ok(tx
        .query_row(
            "SELECT version FROM projects WHERE id=?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .optional()?)
}

fn goal_current(
    tx: &Transaction<'_>,
    project: ProjectId,
    goal: &TerminalBindingGoal,
) -> Result<bool> {
    let version: Option<u64> = tx
        .query_row(
            "SELECT version FROM goals WHERE id=?1 AND project_id=?2",
            params![goal.id.to_string(), project.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(version == Some(goal.expected_version))
}

fn live_version(
    tx: &Transaction<'_>,
    id: BindingId,
    project: ProjectId,
    target_key: &str,
) -> Result<Option<u64>> {
    Ok(tx
        .query_row(
            "SELECT version FROM terminal_bindings
             WHERE id=?1 AND state='live' AND project_id=?2 AND target_key=?3",
            params![id.to_string(), project.to_string(), target_key],
            |row| row.get(0),
        )
        .optional()?)
}

fn next_version(version: u64) -> Result<u64> {
    version
        .checked_add(1)
        .filter(|version| i64::try_from(*version).is_ok())
        .context("terminal binding version exhausted")
}

fn set(tx: &Transaction<'_>, action: &ControlAction) -> Result<ReadAnswer> {
    let ControlAction::TerminalBindingSet {
        project,
        expected_project_version,
        goal,
        issue,
        target,
        worktree,
        expected,
    } = action
    else {
        anyhow::bail!("terminal binding set required")
    };
    let Some(current) = read_tx::<Project>(tx, "projects", &project.to_string())? else {
        return Ok(Err(UnavailableReason::TerminalBindingProjectChanged));
    };
    if current.id != *project
        || current.state != ProjectState::Registered
        || current.version != *expected_project_version
        || project_version(tx, *project)? != Some(*expected_project_version)
    {
        return Ok(Err(UnavailableReason::TerminalBindingProjectChanged));
    }
    if let Some(goal) = goal
        && !goal_current(tx, *project, goal)?
    {
        return Ok(Err(UnavailableReason::TerminalBindingGoalChanged));
    }
    let identity = serde_json::from_str::<(PathBuf, Vec<String>)>(&current.repository_identity);
    if !identity.is_ok_and(|(common, roots)| {
        common.as_os_str() == worktree.common_dir.as_os_str() && roots == worktree.base_root_commits
    }) {
        return Ok(Err(UnavailableReason::TerminalBindingRepositoryMismatch));
    }

    let target_key = target.target_key()?;
    let (id, version) = match *expected {
        TerminalBindingExpected::Absent {} => {
            let occupied: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM terminal_bindings WHERE target_key=?1 AND state='live')",
                [&target_key],
                |row| row.get(0),
            )?;
            if occupied {
                return Ok(Err(UnavailableReason::TerminalBindingPreimageChanged));
            }
            (BindingId::new(), 1)
        }
        TerminalBindingExpected::Record { id, version } => {
            if live_version(tx, id, *project, &target_key)? != Some(version) {
                return Ok(Err(UnavailableReason::TerminalBindingPreimageChanged));
            }
            (id, next_version(version)?)
        }
    };
    let now = now_ms();
    let binding = TerminalBinding {
        id,
        version,
        project_id: *project,
        goal: goal.map(|goal| goal.id),
        issue: *issue,
        target: target.clone(),
        worktree: worktree.clone(),
        confirmed_at: now,
        updated_at: now,
        state: TerminalBindingState::Live,
    };
    let body = serde_json::to_string(&binding)?;
    if version == 1 {
        tx.execute(
            "INSERT INTO terminal_bindings(id,project_id,target_key,version,state,body)
             VALUES(?1,?2,?3,?4,'live',?5)",
            params![
                id.to_string(),
                project.to_string(),
                target_key,
                version,
                body
            ],
        )?;
    } else {
        update(tx, &binding, body)?;
    }
    Ok(Ok(changed(&binding)))
}

fn clear(tx: &Transaction<'_>, action: &ControlAction) -> Result<ReadAnswer> {
    let ControlAction::TerminalBindingClear {
        id,
        expected_version,
        expected_target_key,
        project,
        expected_project_version,
        goal,
    } = action
    else {
        anyhow::bail!("terminal binding clear required")
    };
    if live_version(tx, *id, *project, expected_target_key)? != Some(*expected_version) {
        return Ok(Err(UnavailableReason::TerminalBindingPreimageChanged));
    }
    if project_version(tx, *project)? != Some(*expected_project_version) {
        return Ok(Err(UnavailableReason::TerminalBindingProjectChanged));
    }
    let Some(mut binding) = read_tx::<TerminalBinding>(tx, "terminal_bindings", &id.to_string())?
    else {
        return Ok(Err(UnavailableReason::TerminalBindingPreimageChanged));
    };
    if !matches_columns(
        &binding,
        *id,
        *expected_version,
        &project.to_string(),
        expected_target_key,
        "live",
    ) {
        return Ok(Err(UnavailableReason::TerminalBindingPreimageChanged));
    }
    if binding.goal != goal.map(|goal| goal.id) {
        return Ok(Err(UnavailableReason::TerminalBindingGoalChanged));
    }
    if let Some(goal) = goal
        && !goal_current(tx, *project, goal)?
    {
        return Ok(Err(UnavailableReason::TerminalBindingGoalChanged));
    }
    binding.version = next_version(binding.version)?;
    binding.state = TerminalBindingState::Cleared;
    binding.updated_at = now_ms();
    update(tx, &binding, serde_json::to_string(&binding)?)?;
    Ok(Ok(changed(&binding)))
}

fn update(tx: &Transaction<'_>, binding: &TerminalBinding, body: String) -> Result<()> {
    // The preimage is fixed by the same Immediate transaction.
    ensure!(
        tx.execute(
            "UPDATE terminal_bindings SET version=?1,state=?2,body=?3 WHERE id=?4",
            params![
                binding.version,
                binding.state.key(),
                body,
                binding.id.to_string()
            ],
        )? == 1,
        "terminal binding disappeared in its transaction"
    );
    Ok(())
}

fn changed(binding: &TerminalBinding) -> ControlResponse {
    ControlResponse::TerminalBindingChanged {
        id: binding.id,
        version: binding.version,
        state: binding.state,
    }
}

fn matches_columns(
    binding: &TerminalBinding,
    id: BindingId,
    version: u64,
    project: &str,
    target_key: &str,
    state: &str,
) -> bool {
    binding.id == id
        && binding.version == version
        && binding.project_id.to_string() == project
        && binding.state.key() == state
        && binding
            .target
            .target_key()
            .is_ok_and(|key| key == target_key)
}

struct ScanRow {
    key: CockpitKey,
    version: Option<u64>,
    body_bytes: usize,
    target_bytes: usize,
}

struct Candidate {
    key: CockpitKey,
    row: Option<TerminalBindingRow>,
}

fn scan(
    tx: &Transaction<'_>,
    project: Option<&str>,
    after: Option<&str>,
    maximum: usize,
) -> Result<Option<Vec<ScanRow>>> {
    let scope = match (project, after) {
        (Some(_), Some(_)) => {
            "INDEXED BY terminal_bindings_by_project WHERE project_id=:project AND id>:after"
        }
        (Some(_), None) => "INDEXED BY terminal_bindings_by_project WHERE project_id=:project",
        (None, Some(_)) => "WHERE id>:after",
        (None, None) => "",
    };
    let mut statement = tx.prepare(&format!(
        "SELECT CASE WHEN octet_length(id)<=:key_cap THEN id END,
                CASE WHEN typeof(version)='integer' AND version>0 THEN version END,
                octet_length(body), octet_length(target_key)
         FROM terminal_bindings {scope} ORDER BY id LIMIT :limit"
    ))?;
    let key_cap = COCKPIT_KEY_BYTES as i64;
    let limit = maximum as i64 + 1;
    let mut rows = match (project, after) {
        (Some(project), Some(after)) => statement.query(named_params! {
            ":key_cap": key_cap, ":limit": limit, ":project": project, ":after": after
        })?,
        (Some(project), None) => statement.query(named_params! {
            ":key_cap": key_cap, ":limit": limit, ":project": project
        })?,
        (None, Some(after)) => statement.query(named_params! {
            ":key_cap": key_cap, ":limit": limit, ":after": after
        })?,
        (None, None) => statement.query(named_params! {":key_cap": key_cap, ":limit": limit})?,
    };
    let mut scanned = Vec::new();
    while let Some(row) = rows.next()? {
        let Some(key) = row
            .get::<_, String>(0)
            .ok()
            .and_then(|key| CockpitKey::try_from(key).ok())
        else {
            return Ok(None);
        };
        scanned.push(ScanRow {
            key,
            version: row.get(1)?,
            body_bytes: row.get(2)?,
            target_bytes: row.get(3)?,
        });
    }
    Ok(Some(scanned))
}

fn project_row(
    tx: &Transaction<'_>,
    id: BindingId,
    version: u64,
    key: &str,
) -> Result<Shown<TerminalBinding>> {
    let (project, target, state, body): (Option<String>, Option<String>, String, Option<String>) =
        tx.query_row(
            "SELECT CASE WHEN typeof(project_id)='text' AND octet_length(project_id)<=?2 THEN project_id END,
                    CASE WHEN typeof(target_key)='text' AND octet_length(target_key)<=?3 THEN target_key END,
                    state,
                    CASE WHEN typeof(body)='text' AND octet_length(body)<=?3 THEN body END
             FROM terminal_bindings WHERE id=?1",
            params![key, COCKPIT_KEY_BYTES as i64, TERMINAL_BINDING_BODY_BYTES as i64],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
    if let (Some(project), Some(target), Some(body)) = (project, target, body)
        && let Ok(binding) = decode(body)
        && matches_columns(&binding, id, version, &project, &target, &state)
    {
        return Ok(Shown::Value { value: binding });
    }
    Ok(Shown::Withheld {
        reason: Withheld::Invalid,
    })
}

fn list(
    tx: &Transaction<'_>,
    epoch: u64,
    project: Option<ProjectId>,
    after: Option<&CockpitCursor>,
    maximum: usize,
) -> Result<ReadAnswer> {
    if let Some(project) = project {
        ensure!(project_version(tx, project)?.is_some(), "unknown Project");
    }
    let project_key = project.map(|id| id.to_string());
    if let Some(after) = after {
        if after.epoch != epoch {
            return Ok(Err(UnavailableReason::ReadScopeChanged));
        }
        let key = after.after.as_str();
        let present: bool = match &project_key {
            Some(project) => tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM terminal_bindings INDEXED BY terminal_bindings_by_project
                 WHERE project_id=?1 AND id=?2)",
                params![project, key],
                |row| row.get(0),
            )?,
            None => tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM terminal_bindings WHERE id=?1)",
                [key],
                |row| row.get(0),
            )?,
        };
        if !present {
            return Ok(Err(UnavailableReason::ReadCursorInvalid));
        }
    }
    let Some(scanned) = scan(
        tx,
        project_key.as_deref(),
        after.map(|cursor| cursor.after.as_str()),
        maximum,
    )?
    else {
        return Ok(Err(UnavailableReason::ReadKeyUnrepresentable));
    };
    let total = scanned.len();
    let mut candidates = Vec::new();
    let mut fetched = 0;
    for scan in scanned.into_iter().take(maximum) {
        let key = scan.key.as_str();
        let id = key
            .parse::<BindingId>()
            .ok()
            .filter(|id| id.to_string() == key);
        let row = if let (Some(id), Some(version)) = (id, scan.version) {
            let body = if scan.body_bytes > TERMINAL_BINDING_BODY_BYTES
                || scan.target_bytes > TERMINAL_BINDING_BODY_BYTES
            {
                Shown::Withheld {
                    reason: Withheld::TooLarge,
                }
            } else {
                let bytes = scan.body_bytes + scan.target_bytes;
                if fetched + bytes > COCKPIT_PAGE_DECODE_BYTES {
                    break;
                }
                fetched += bytes;
                project_row(tx, id, version, key)?
            };
            Some(TerminalBindingRow { id, version, body })
        } else {
            None
        };
        candidates.push(Candidate { key: scan.key, row });
    }
    let make_page = |rows: &[Candidate], more: bool| ControlResponse::TerminalBindingPage {
        project,
        epoch,
        rows: rows
            .iter()
            .filter_map(|candidate| candidate.row.clone())
            .collect(),
        invalid_rows: rows
            .iter()
            .filter(|candidate| candidate.row.is_none())
            .count() as u32,
        next: rows.last().filter(|_| more).map(|candidate| CockpitCursor {
            epoch,
            after: candidate.key.clone(),
        }),
    };
    let more = candidates.len() < total;
    match read::pack(candidates, more, |rows, more| {
        read::fits(&make_page(rows, more))
    }) {
        Packed::Page(rows, more) => Ok(Ok(make_page(&rows, more))),
        Packed::TooLarge => Ok(Err(UnavailableReason::ReadProjectionTooLarge)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::control::{GhosttyGeneration, TerminalBindingTarget, WorktreeKey};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    };
    use uuid::Uuid;

    fn project(store: &mut Store, name: &str) -> ProjectId {
        let mut project = Project::new(
            name.into(),
            format!("/{name}").into(),
            name.into(),
            "main".into(),
        );
        store.put_project(&mut project).unwrap();
        project.id
    }

    fn binding(project_id: ProjectId, id: u128, state: TerminalBindingState) -> TerminalBinding {
        TerminalBinding {
            id: BindingId(Uuid::from_u128(id)),
            version: 1,
            project_id,
            goal: None,
            issue: None,
            target: TerminalBindingTarget::Ghostty {
                generation: GhosttyGeneration {
                    pid: 2,
                    start_time: (100, 0),
                    executable_path: "/Applications/Example.app/Contents/MacOS/example".into(),
                    version: "1.0".into(),
                },
                terminal_id: format!("terminal-{id}"),
            },
            worktree: WorktreeKey {
                common_dir: "/p/.git".into(),
                git_dir: "/p/.git".into(),
                worktree_root: "/p".into(),
                root_dev: 1,
                root_ino: 2,
                base_root_commits: vec!["a".repeat(40)],
            },
            confirmed_at: 100,
            updated_at: 100,
            state,
        }
    }

    fn insert(store: &Store, binding: &TerminalBinding) -> rusqlite::Result<usize> {
        store.connection.execute(
            "INSERT INTO terminal_bindings(id,project_id,target_key,version,state,body)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                binding.id.to_string(),
                binding.project_id.to_string(),
                binding.target.target_key().unwrap(),
                binding.version,
                binding.state.key(),
                serde_json::to_string(binding).unwrap(),
            ],
        )
    }

    fn read(
        store: &Store,
        project: Option<ProjectId>,
        after: Option<&CockpitCursor>,
        maximum: usize,
    ) -> ReadAnswer {
        let tx = store.connection.unchecked_transaction().unwrap();
        let answer = list(&tx, 1, project, after, maximum).unwrap();
        read::finish(tx, answer).unwrap()
    }

    // T-BIND-CAS mutation: scan the unscoped primary key and filter by Project.
    #[test]
    fn t_bind_cas_project_list_work_ignores_other_projects() {
        let mut store = Store::memory().unwrap();
        let selected = project(&mut store, "selected");
        let foreign = [
            project(&mut store, "foreign-one"),
            project(&mut store, "foreign-two"),
        ];
        let live = binding(selected, 21_001, TerminalBindingState::Live);
        let cleared = binding(selected, 21_002, TerminalBindingState::Cleared);
        insert(&store, &live).unwrap();
        insert(&store, &cleared).unwrap();

        let measure = |after| {
            // Same progress-handler VM step counter as the cockpit page reader tests.
            let steps = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&steps);
            store.connection.progress_handler(
                1,
                Some(move || {
                    counter.fetch_add(1, Relaxed);
                    false
                }),
            );
            let page = read(&store, Some(selected), after, 1).unwrap();
            store.connection.progress_handler(0, None::<fn() -> bool>);
            (page, steps.load(Relaxed))
        };
        let (baseline, first_steps) = measure(None);
        let ControlResponse::TerminalBindingPage { rows, next, .. } = baseline else {
            panic!("terminal binding page");
        };
        assert_eq!(
            rows[0].body,
            Shown::Value {
                value: live.clone()
            }
        );
        let cursor = next.unwrap();
        let (_, second_steps) = measure(Some(&cursor));

        let mut statement = store.connection.prepare(
            "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<20000),
                images AS (
                    SELECT printf('00000000-0000-0000-0000-%012x',n) AS id,
                           CASE n%2 WHEN 0 THEN ?1 ELSE ?2 END AS project_id,
                           printf('foreign-%d',n) AS terminal_id
                    FROM ids
                )
             INSERT INTO terminal_bindings
             SELECT id,project_id,json_set(?3,'$.terminal_id',terminal_id),1,'live',
                    json_set(?4,'$.id',id,'$.project_id',project_id,'$.target.terminal_id',terminal_id)
             FROM images"
        ).unwrap();
        assert_eq!(
            statement
                .execute(params![
                    foreign[0].to_string(),
                    foreign[1].to_string(),
                    live.target.target_key().unwrap(),
                    serde_json::to_string(&live).unwrap(),
                ])
                .unwrap(),
            20_000
        );
        for (after, expected, steps) in [
            (None, live, first_steps),
            (Some(&cursor), cleared, second_steps),
        ] {
            let (page, loaded_steps) = measure(after);
            let ControlResponse::TerminalBindingPage { rows, .. } = page else {
                panic!("terminal binding page");
            };
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].body, Shown::Value { value: expected });
            assert!(
                loaded_steps.abs_diff(steps) <= 8,
                "VM steps grew: {steps} → {loaded_steps}"
            );
        }
    }

    // T-BIND-CAS list mutations: skip the empty raw key, consume lookahead,
    // accept a stale/foreign cursor, or return an oversized/corrupt body.
    #[test]
    fn t_bind_cas_list_consumes_raw_keys_in_scope() {
        let mut store = Store::memory().unwrap();
        let selected = project(&mut store, "selected");
        let foreign = project(&mut store, "foreign");
        let valid = binding(selected, 2, TerminalBindingState::Live);
        let invalid_body = binding(selected, 3, TerminalBindingState::Live);
        let oversized = binding(selected, 4, TerminalBindingState::Cleared);
        let foreign_binding = binding(foreign, 1, TerminalBindingState::Live);
        for binding in [&valid, &invalid_body, &oversized, &foreign_binding] {
            insert(&store, binding).unwrap();
        }
        store
            .connection
            .execute(
                "INSERT INTO terminal_bindings VALUES('',?1,'empty',1,'cleared','{}')",
                [selected.to_string()],
            )
            .unwrap();
        store
            .connection
            .execute(
                "UPDATE terminal_bindings SET body='{}' WHERE id=?1",
                [invalid_body.id.to_string()],
            )
            .unwrap();
        store
            .connection
            .execute(
                "UPDATE terminal_bindings SET body=json_quote(hex(zeroblob(?2))) WHERE id=?1",
                params![oversized.id.to_string(), TERMINAL_BINDING_BODY_BYTES],
            )
            .unwrap();
        let cursor_at = |id: BindingId| CockpitCursor {
            epoch: 1,
            after: CockpitKey::try_from(id.to_string()).unwrap(),
        };
        assert_eq!(
            read(
                &store,
                Some(selected),
                Some(&cursor_at(foreign_binding.id)),
                1
            )
            .unwrap_err(),
            UnavailableReason::ReadCursorInvalid
        );
        let stale = CockpitCursor {
            epoch: 0,
            ..cursor_at(valid.id)
        };
        assert_eq!(
            read(&store, Some(selected), Some(&stale), 1).unwrap_err(),
            UnavailableReason::ReadScopeChanged
        );
        let ControlResponse::TerminalBindingPage {
            rows,
            invalid_rows,
            next,
            ..
        } = read(&store, Some(selected), None, 1).unwrap()
        else {
            panic!("terminal binding page");
        };
        assert_eq!(invalid_rows, 1);
        assert!(rows.is_empty());
        let empty = next.unwrap();
        assert_eq!(empty.after.as_str(), "");

        let ControlResponse::TerminalBindingPage {
            rows,
            invalid_rows,
            next,
            ..
        } = read(&store, Some(selected), Some(&empty), COCKPIT_PAGE_MAXIMUM).unwrap()
        else {
            panic!("terminal binding page");
        };
        assert_eq!(invalid_rows, 0);
        assert!(next.is_none());
        assert_eq!(
            rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [valid.id, invalid_body.id, oversized.id]
        );
        assert_eq!(
            rows[0].body,
            Shown::Value {
                value: valid.clone()
            }
        );
        assert_eq!(
            rows[1].body,
            Shown::Withheld {
                reason: Withheld::Invalid
            }
        );
        assert_eq!(
            rows[2].body,
            Shown::Withheld {
                reason: Withheld::TooLarge
            }
        );

        let ControlResponse::TerminalBindingPage { rows, next, .. } =
            read(&store, None, Some(&empty), 2).unwrap()
        else {
            panic!("terminal binding page");
        };
        assert_eq!(
            rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [foreign_binding.id, valid.id]
        );
        assert_eq!(next, Some(cursor_at(valid.id)));
    }

    // T-BIND-CAS list mutations: omit the response byte check or advance past an unpacked row.
    #[test]
    fn t_bind_cas_list_byte_cut_resumes_at_first_unpacked_row() {
        let mut store = Store::memory().unwrap();
        let project = project(&mut store, "selected");
        let ids = [1, 2, 3];
        for id in ids {
            let mut row = binding(project, id, TerminalBindingState::Live);
            row.worktree.git_dir =
                format!("/{}", "x".repeat(TERMINAL_BINDING_BODY_BYTES * 3 / 4)).into();
            insert(&store, &row).unwrap();
        }
        let first = read(&store, Some(project), None, ids.len()).unwrap();
        assert!(serde_json::to_vec(&first).unwrap().len() <= READ_PAGE_BYTES);
        let ControlResponse::TerminalBindingPage { rows, next, .. } = first else {
            panic!("first binding page");
        };
        assert_eq!(
            rows.iter()
                .map(|row| row.id.0.as_u128())
                .collect::<Vec<_>>(),
            ids[..2]
        );
        let cursor = next.unwrap();
        assert_eq!(
            cursor.after.as_str(),
            BindingId(Uuid::from_u128(ids[1])).to_string()
        );
        let second = read(&store, Some(project), Some(&cursor), ids.len()).unwrap();
        let ControlResponse::TerminalBindingPage { rows, next, .. } = second else {
            panic!("second binding page");
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id.0.as_u128(), ids[2]);
        assert!(next.is_none());
    }

    // T-SCHEMA18 mutations: remove the live target index or make it unique for cleared rows too.
    #[test]
    fn t_schema18_only_live_targets_are_unique_across_projects() {
        let mut store = Store::memory().unwrap();
        let first = project(&mut store, "first");
        let second = project(&mut store, "second");
        let live = binding(first, 1, TerminalBindingState::Live);
        let mut same_target = TerminalBinding {
            id: BindingId(Uuid::from_u128(2)),
            project_id: second,
            ..live.clone()
        };
        insert(&store, &live).unwrap();
        assert_eq!(
            insert(&store, &same_target)
                .unwrap_err()
                .sqlite_error_code(),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        );
        same_target.state = TerminalBindingState::Cleared;
        insert(&store, &same_target).unwrap();
    }
}
