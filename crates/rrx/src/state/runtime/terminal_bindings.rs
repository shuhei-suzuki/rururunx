//! Terminal metadata only. The Runtime's execution paths do not consume it.
use super::goals::owner_current;
use super::read::{self, Packed, READ_PAGE_BYTES, ReadAnswer};
use crate::cli::transport::REQUEST_BYTES;
use crate::cockpit::limits::COCKPIT_PAGE_DECODE_BYTES;
use crate::domain::{BindingId, Project, ProjectId, ProjectState, now_ms};
use crate::runtime::control::{
    COCKPIT_KEY_BYTES, COCKPIT_PAGE_MAXIMUM, CockpitCursor, CockpitKey, ControlAction,
    ControlRequest, ControlResponse, HumanIngress, Shown, TerminalBinding, TerminalBindingExpected,
    TerminalBindingGoal, TerminalBindingRow, TerminalBindingState, UnavailableReason, Withheld,
};
use crate::state::{Store, decode, read_tx};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, named_params, params};
use std::path::PathBuf;

/// List withholds a stored `target_key` or body above this size as `TooLarge`.
/// It reserves space for row metadata and the cursor in a one-row response.
const TERMINAL_BINDING_BODY_BYTES: usize = READ_PAGE_BYTES / 2;
/// Most a Clear can grow a body: `live` → `cleared` (3 bytes), one more
/// version digit and an `updated_at` of at most 20 characters (19 bytes).
const TERMINAL_BINDING_CLEAR_GROWTH_BYTES: usize = 64;
/// Everything in a Clear request except the escaped `expected_target_key`.
const TERMINAL_BINDING_CLEAR_FRAME_BYTES: usize = 4 * 1024;
/// Largest `target_key` or body a Set stores. Such a binding is listed as a
/// value before and after its Clear, and a Clear naming its key fits the
/// request limit even if every key byte is re-escaped as `\u00XX`.
pub(crate) const TERMINAL_BINDING_SET_BYTES: usize =
    TERMINAL_BINDING_BODY_BYTES - TERMINAL_BINDING_CLEAR_GROWTH_BYTES;
const _: () =
    assert!(6 * TERMINAL_BINDING_SET_BYTES + TERMINAL_BINDING_CLEAR_FRAME_BYTES <= REQUEST_BYTES);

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
    // A stored version that is not a positive integer matches no expectation.
    Ok(tx
        .query_row(
            "SELECT CASE WHEN typeof(version)='integer' AND version>0 THEN version END
             FROM terminal_bindings
             WHERE id=?1 AND state='live' AND project_id=?2 AND target_key=?3",
            params![id.to_string(), project.to_string(), target_key],
            |row| row.get::<_, Option<u64>>(0),
        )
        .optional()?
        .flatten())
}

/// Stored text as a `String`, or `None` for NULL, a non-text value or invalid UTF-8.
fn text(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<String>> {
    use rusqlite::types::ValueRef;
    Ok(match row.get_ref(index)? {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok().map(str::to_owned),
        _ => None,
    })
}

/// The binding's one-row `TerminalBindingList` page fits the response and
/// strict JSON limits, and its body is within the Set bound.
fn listable(binding: &TerminalBinding, body: &str) -> bool {
    let Ok(after) = CockpitKey::try_from(binding.id.to_string()) else {
        return false;
    };
    body.len() <= TERMINAL_BINDING_SET_BYTES
        && read::fits(&ControlResponse::TerminalBindingPage {
            project: Some(binding.project_id),
            epoch: u64::MAX,
            rows: vec![TerminalBindingRow {
                id: binding.id,
                version: binding.version,
                body: Shown::Value {
                    value: binding.clone(),
                },
            }],
            invalid_rows: 0,
            next: Some(CockpitCursor {
                epoch: u64::MAX,
                after,
            }),
        })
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
    if target_key.len() > TERMINAL_BINDING_SET_BYTES {
        return Ok(Err(UnavailableReason::TerminalBindingTooLarge));
    }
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
    // The body embeds the target, so it bounds the stored target_key too.
    if !listable(&binding, &body) {
        return Ok(Err(UnavailableReason::TerminalBindingTooLarge));
    }
    if version == 1 {
        tx.execute(
            "INSERT INTO terminal_bindings(id,project_id,version,state,target_key,body)
             VALUES(?1,?2,?3,'live',?4,?5)",
            params![
                id.to_string(),
                project.to_string(),
                version,
                target_key,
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
    // An unreadable body was never listed as a value, so it is not the confirmed preimage.
    let body = tx
        .query_row(
            "SELECT body FROM terminal_bindings WHERE id=?1",
            [id.to_string()],
            |row| text(row, 0),
        )
        .optional()?
        .flatten();
    let Some(mut binding) = body.and_then(|body| decode::<TerminalBinding>(body).ok()) else {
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

/// Soft-clear every Live binding of `project` in the transaction that removes
/// it: each row becomes Cleared, at the next version when its version is
/// readable, so its target can be bound again and no Live row names a
/// removed Project. A body is rewritten only when it is within the List bound
/// and decodes to the same Live row; any other body stays as stored and the
/// row stays withheld as before.
pub(in crate::state) fn clear_removed_project(
    tx: &Transaction<'_>,
    project: ProjectId,
) -> Result<()> {
    let rows: Vec<(i64, Option<u64>, Option<String>)> = {
        let mut statement = tx.prepare(
            "SELECT rowid, CASE WHEN typeof(version)='integer' AND version>0 THEN version END,
                    CASE WHEN typeof(body)='text' AND octet_length(body)<=?2 THEN body END
             FROM terminal_bindings INDEXED BY terminal_bindings_by_project
             WHERE project_id=?1 AND state='live'",
        )?;
        statement
            .query_map(
                params![project.to_string(), TERMINAL_BINDING_BODY_BYTES as i64],
                |row| Ok((row.get(0)?, row.get(1)?, text(row, 2)?)),
            )?
            .collect::<rusqlite::Result<_>>()?
    };
    let now = now_ms();
    for (rowid, version, body) in rows {
        let next = version.and_then(|version| next_version(version).ok());
        let body = match (
            next,
            body.and_then(|body| decode::<TerminalBinding>(body).ok()),
        ) {
            (Some(next), Some(mut binding))
                if Some(binding.version) == version
                    && binding.project_id == project
                    && binding.state == TerminalBindingState::Live =>
            {
                binding.version = next;
                binding.state = TerminalBindingState::Cleared;
                binding.updated_at = now;
                Some(serde_json::to_string(&binding)?)
            }
            _ => None,
        };
        tx.execute(
            "UPDATE terminal_bindings
             SET version=COALESCE(?2,version), state='cleared', body=COALESCE(?3,body)
             WHERE rowid=?1",
            params![rowid, next, body],
        )?;
    }
    Ok(())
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
    // `version` is stored before every text column. Of the text columns, only
    // an `id` within its bound is loaded; the others are read for their size.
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

/// Every text column of a binding row is text within its bound. `typeof` and
/// `octet_length` read only the record header, so checking this loads no value.
const BINDING_TEXT_BOUNDED: &str = "typeof(project_id)='text' AND octet_length(project_id)<=?2
     AND typeof(state)='text' AND octet_length(state)<=?2
     AND typeof(target_key)='text' AND octet_length(target_key)<=?3
     AND typeof(body)='text' AND octet_length(body)<=?3";

fn project_row(
    tx: &Transaction<'_>,
    id: BindingId,
    version: u64,
    key: &str,
) -> Result<Shown<TerminalBinding>> {
    // Each value is read only when every text column is within its bound, so
    // no read walks the overflow pages of an over-long value stored before it.
    // Stored text that is not valid UTF-8 reads as None, so the row alone is
    // withheld as Invalid (§5.3 step 8) instead of failing the whole list.
    let sql = format!(
        "SELECT CASE WHEN {b} THEN project_id END, CASE WHEN {b} THEN state END,
                CASE WHEN {b} THEN target_key END, CASE WHEN {b} THEN body END
         FROM terminal_bindings WHERE id=?1",
        b = BINDING_TEXT_BOUNDED
    );
    let (project, state, target, body) = tx.query_row(
        &sql,
        params![
            key,
            COCKPIT_KEY_BYTES as i64,
            TERMINAL_BINDING_BODY_BYTES as i64
        ],
        |row| Ok((text(row, 0)?, text(row, 1)?, text(row, 2)?, text(row, 3)?)),
    )?;
    if let (Some(project), Some(state), Some(target), Some(body)) = (project, state, target, body)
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
    // §5.3 step 3: the cursor epoch is checked before any Project or binding row is read.
    if after.is_some_and(|cursor| cursor.epoch != epoch) {
        return Ok(Err(UnavailableReason::ReadScopeChanged));
    }
    if let Some(project) = project {
        ensure!(project_version(tx, project)?.is_some(), "unknown Project");
    }
    let project_key = project.map(|id| id.to_string());
    if let Some(after) = after {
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
            "INSERT INTO terminal_bindings(id,project_id,version,state,target_key,body)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                binding.id.to_string(),
                binding.project_id.to_string(),
                binding.version,
                binding.state.key(),
                binding.target.target_key().unwrap(),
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
             INSERT INTO terminal_bindings(id,project_id,version,state,target_key,body)
             SELECT id,project_id,1,'live',json_set(?3,'$.terminal_id',terminal_id),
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
                "INSERT INTO terminal_bindings(id,project_id,version,state,target_key,body)
                 VALUES('',?1,1,'cleared','empty','{}')",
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

    // Mutations: drop the Clear from the removal transaction, keep the
    // version, leave the body Live, clear another Project's row, or commit
    // the Clear when the removal itself is refused.
    #[test]
    fn project_remove_soft_clears_its_live_bindings_with_a_version_bump() {
        let mut store = Store::memory().unwrap();
        let removed = project(&mut store, "removed");
        let kept = project(&mut store, "kept");
        let live = binding(removed, 1, TerminalBindingState::Live);
        let mut cleared = binding(removed, 2, TerminalBindingState::Cleared);
        cleared.version = 4;
        let other = binding(kept, 3, TerminalBindingState::Live);
        for row in [&live, &cleared, &other] {
            insert(&store, row).unwrap();
        }
        let rows = |store: &Store| list_all(store, None, COCKPIT_PAGE_MAXIMUM).unwrap();
        let before = rows(&store);

        // A refused removal (here: the root changes) commits no Clear.
        let mut project = store
            .projects()
            .unwrap()
            .into_iter()
            .find(|row| row.id == removed)
            .unwrap();
        let mut moved = project.clone();
        moved.state = ProjectState::Removed;
        moved.root = "/elsewhere".into();
        assert!(store.put_project(&mut moved).is_err());
        assert_eq!(rows(&store), before);

        project.state = ProjectState::Removed;
        store.put_project(&mut project).unwrap();
        let after = rows(&store);
        let row = |id: u128| {
            after
                .iter()
                .find(|row| row.id == BindingId(Uuid::from_u128(id)))
                .unwrap()
        };
        let Shown::Value { value } = &row(1).body else {
            panic!("the cleared row stays listable");
        };
        assert_eq!(row(1).version, 2);
        assert_eq!(value.version, 2);
        assert_eq!(value.state, TerminalBindingState::Cleared);
        assert_eq!(row(2).version, 4);
        assert_eq!(row(3), &shown(&other));
        // The target is free: a new Live row for it fits the unique index.
        let rebound = TerminalBinding {
            id: BindingId(Uuid::from_u128(4)),
            project_id: kept,
            ..live
        };
        insert(&store, &rebound).unwrap();
    }

    /// Over-limit sizes of a stored value: just above the List bound, and
    /// several overflow pages more.
    const LONG_BYTES: [usize; 2] = [
        TERMINAL_BINDING_BODY_BYTES + 1,
        4 * TERMINAL_BINDING_BODY_BYTES,
    ];

    /// A SQLite varint (file format §1.6) and its length in bytes.
    fn varint(bytes: &[u8]) -> (u64, usize) {
        let mut value = 0_u64;
        for (at, byte) in bytes.iter().take(8).enumerate() {
            value = (value << 7) | u64::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return (value, at + 1);
            }
        }
        ((value << 8) | u64::from(bytes[8]), 9)
    }

    /// The first overflow page of the record `rowid` in the table b-tree
    /// rooted at `page`, if the record is in that tree (file format §1.6).
    fn first_overflow(
        file: &[u8],
        page_size: usize,
        usable: usize,
        page: usize,
        rowid: u64,
    ) -> Option<usize> {
        let base = (page - 1) * page_size;
        let header = base + if page == 1 { 100 } else { 0 };
        let be16 = |at: usize| usize::from(u16::from_be_bytes([file[at], file[at + 1]]));
        let be32 = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let leaf = match file[header] {
            0x0d => true,
            0x05 => false,
            kind => panic!("page {page} is not a table b-tree page: {kind:#x}"),
        };
        let pointers = header + if leaf { 8 } else { 12 };
        let mut cells = (0..be16(header + 3)).map(|cell| base + be16(pointers + 2 * cell));
        if !leaf {
            // An interior cell starts with its left child; the right-most
            // child follows the page header.
            return cells
                .map(be32)
                .chain([be32(header + 8)])
                .find_map(|child| first_overflow(file, page_size, usable, child, rowid));
        }
        cells.find_map(|at| {
            let (payload, payload_len) = varint(&file[at..]);
            let (key, key_len) = varint(&file[at + payload_len..]);
            (key == rowid).then(|| {
                let payload = usize::try_from(payload).unwrap();
                let max_local = usable - 35;
                assert!(payload > max_local, "record {rowid} has no overflow page");
                let min_local = (usable - 12) * 32 / 255 - 23;
                let local = min_local + (payload - min_local) % (usable - 4);
                let local = if local <= max_local { local } else { min_local };
                be32(at + payload_len + key_len + local)
            })
        })
    }

    /// Zeroes every overflow page of the table record `rowid`, and returns
    /// how many. Index entries keep their own overflow pages. A read that
    /// walks the zeroed chain fails with SQLITE_CORRUPT.
    fn zero_record_overflow(
        path: &std::path::Path,
        page_size: usize,
        root: usize,
        rowid: i64,
    ) -> usize {
        let mut file = std::fs::read(path).unwrap();
        let usable = page_size - usize::from(file[20]);
        let rowid = u64::try_from(rowid).unwrap();
        let mut next = first_overflow(&file, page_size, usable, root, rowid).unwrap();
        let mut zeroed = 0;
        while next != 0 {
            assert!(zeroed < file.len() / page_size, "overflow chain loops");
            let start = (next - 1) * page_size;
            next = u32::from_be_bytes(file[start..start + 4].try_into().unwrap()) as usize;
            file[start..start + page_size].fill(0);
            zeroed += 1;
        }
        std::fs::write(path, file).unwrap();
        zeroed
    }

    /// The rows of every page of a List, following its cursors.
    fn list_all(
        store: &Store,
        project: Option<ProjectId>,
        maximum: usize,
    ) -> Result<Vec<TerminalBindingRow>, UnavailableReason> {
        let mut listed = Vec::new();
        let mut after = None;
        loop {
            let ControlResponse::TerminalBindingPage { rows, next, .. } =
                read(store, project, after.as_ref(), maximum)?
            else {
                panic!("terminal binding page");
            };
            listed.extend(rows);
            match next {
                Some(cursor) => after = Some(cursor),
                None => return Ok(listed),
            }
        }
    }

    fn shown(binding: &TerminalBinding) -> TerminalBindingRow {
        TerminalBindingRow {
            id: binding.id,
            version: binding.version,
            body: Shown::Value {
                value: binding.clone(),
            },
        }
    }

    fn withheld(binding: &TerminalBinding, reason: Withheld) -> TerminalBindingRow {
        TerminalBindingRow {
            id: binding.id,
            version: binding.version,
            body: Shown::Withheld { reason },
        }
    }

    /// Runs `check` on a file Store holding three bindings of one Project.
    /// The middle one (cleared, version 2) stores an over-limit value of
    /// `bytes` bytes in `column`, and every overflow page of its table record
    /// is zeroed. rrx forbids `unsafe`, so SQLite's page counters are out of
    /// reach: a List that walks the chain fails with SQLITE_CORRUPT instead.
    fn with_long_column(
        column: &str,
        bytes: usize,
        check: impl Fn(&Store, ProjectId, [&TerminalBinding; 3]),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bindings.db");
        let mut store = Store::open(&path).unwrap();
        let selected = project(&mut store, "selected");
        let before = binding(selected, 1, TerminalBindingState::Live);
        let mut long = binding(selected, 2, TerminalBindingState::Cleared);
        long.version = 2;
        let after = binding(selected, 3, TerminalBindingState::Live);
        for binding in [&before, &long, &after] {
            insert(&store, binding).unwrap();
        }
        let db = &store.connection;
        let rowid: i64 = db
            .query_row(
                "SELECT rowid FROM terminal_bindings WHERE id=?1",
                [long.id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        let value = "k".repeat(bytes);
        let value = match column {
            "body" => serde_json::to_string(&value).unwrap(),
            _ => value,
        };
        // An over-long `project_id` names no Project.
        db.pragma_update(None, "foreign_keys", false).unwrap();
        db.execute(
            &format!("UPDATE terminal_bindings SET {column}=?2 WHERE rowid=?1"),
            params![rowid, value],
        )
        .unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        let root: usize = db
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE type='table' AND name='terminal_bindings'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let page_size: usize = db
            .pragma_query_value(None, "page_size", |row| row.get(0))
            .unwrap();
        // Every column stored after the value is off the record's first page.
        assert!(bytes > page_size);
        let busy: i64 = db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
            .unwrap();
        assert_eq!(busy, 0);
        drop(store);
        let zeroed = zero_record_overflow(&path, page_size, root, rowid);
        assert!(zeroed * page_size >= bytes / 2, "{zeroed} overflow pages");

        let store = Store::open(&path).unwrap();
        // Negative control: content past the record's first page is unreadable.
        let unreadable = store.connection.query_row(
            "SELECT length(body) FROM terminal_bindings WHERE rowid=?1",
            [rowid],
            |row| row.get::<_, i64>(0),
        );
        assert!(unreadable.is_err());
        check(&store, selected, [&before, &long, &after]);
    }

    // T-BIND-CAS mutation: put `id` before `version` in terminal_bindings.sql.
    #[test]
    fn t_bind_cas_list_reads_no_overflow_page_of_a_long_id() {
        for bytes in LONG_BYTES {
            with_long_column("id", bytes, |store, selected, _| {
                for project in [Some(selected), None] {
                    for maximum in [1, COCKPIT_PAGE_MAXIMUM] {
                        assert_eq!(
                            list_all(store, project, maximum).unwrap_err(),
                            UnavailableReason::ReadKeyUnrepresentable
                        );
                    }
                }
            });
        }
    }

    // T-BIND-CAS mutations: put `project_id` before `version` in
    // terminal_bindings.sql, or read `state`, `target_key` or `body` in
    // `project_row` without the bound of `project_id`.
    #[test]
    fn t_bind_cas_list_reads_no_overflow_page_of_a_long_project_id() {
        for bytes in LONG_BYTES {
            with_long_column(
                "project_id",
                bytes,
                |store, selected, [before, long, after]| {
                    for maximum in [1, COCKPIT_PAGE_MAXIMUM] {
                        assert_eq!(
                            list_all(store, None, maximum).unwrap(),
                            [
                                shown(before),
                                withheld(long, Withheld::Invalid),
                                shown(after),
                            ]
                        );
                        assert_eq!(
                            list_all(store, Some(selected), maximum).unwrap(),
                            [shown(before), shown(after)]
                        );
                    }
                },
            );
        }
    }

    // T-BIND-CAS mutations: put `target_key` before `version` in
    // terminal_bindings.sql, or select the text of an over-limit value.
    #[test]
    fn t_bind_cas_list_reads_no_overflow_page_of_a_long_target_key() {
        for bytes in LONG_BYTES {
            with_long_column(
                "target_key",
                bytes,
                |store, selected, [before, long, after]| {
                    for project in [Some(selected), None] {
                        for maximum in [1, COCKPIT_PAGE_MAXIMUM] {
                            assert_eq!(
                                list_all(store, project, maximum).unwrap(),
                                [
                                    shown(before),
                                    withheld(long, Withheld::TooLarge),
                                    shown(after),
                                ]
                            );
                        }
                    }
                },
            );
        }
    }

    // T-BIND-CAS mutations: put `body` before `version` in
    // terminal_bindings.sql, or select the text of an over-limit value.
    #[test]
    fn t_bind_cas_list_reads_no_overflow_page_of_a_long_body() {
        for bytes in LONG_BYTES {
            with_long_column("body", bytes, |store, selected, [before, long, after]| {
                for project in [Some(selected), None] {
                    for maximum in [1, COCKPIT_PAGE_MAXIMUM] {
                        assert_eq!(
                            list_all(store, project, maximum).unwrap(),
                            [
                                shown(before),
                                withheld(long, Withheld::TooLarge),
                                shown(after),
                            ]
                        );
                    }
                }
            });
        }
    }

    // T-BIND-CAS mutations: read `project_id`, `state`, `target_key` or `body`
    // with `row.get::<String>` (invalid UTF-8 then fails the whole list), or
    // convert stored text with `String::from_utf8_lossy` (the bad body then
    // decodes to a binding with U+FFFD in `git_dir` and is listed as a value).
    #[test]
    fn t_bind_cas_list_withholds_invalid_utf8_rows_alone() {
        let mut store = Store::memory().unwrap();
        let selected = project(&mut store, "selected");
        let mut bad_body = binding(selected, 1, TerminalBindingState::Live);
        bad_body.worktree.git_dir = "/p/INVALID".into();
        let bad_project = binding(selected, 2, TerminalBindingState::Live);
        let bad_state = binding(selected, 3, TerminalBindingState::Live);
        let bad_key = binding(selected, 4, TerminalBindingState::Cleared);
        let valid = binding(selected, 5, TerminalBindingState::Live);
        for binding in [&bad_body, &bad_project, &bad_state, &bad_key, &valid] {
            insert(&store, binding).unwrap();
        }
        let db = &store.connection;
        // The check and foreign key constraints are not what is under test.
        db.pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        // The invalid byte replaces a known string field, so only a strict
        // conversion withholds the row.
        let json = serde_json::to_string(&bad_body).unwrap();
        let (head, tail) = json.split_once("INVALID").unwrap();
        let body = [head.as_bytes(), b"\xff", tail.as_bytes()].concat();
        db.execute(
            "UPDATE terminal_bindings SET body=CAST(?2 AS TEXT) WHERE id=?1",
            params![bad_body.id.to_string(), body],
        )
        .unwrap();
        for (binding, column) in [
            (&bad_project, "project_id"),
            (&bad_state, "state"),
            (&bad_key, "target_key"),
        ] {
            db.execute(
                &format!(
                    "UPDATE terminal_bindings SET {column}=CAST(x'ff' AS TEXT)
                     WHERE id=?1"
                ),
                [binding.id.to_string()],
            )
            .unwrap();
        }
        db.pragma_update(None, "foreign_keys", true).unwrap();
        db.pragma_update(None, "ignore_check_constraints", false)
            .unwrap();
        // Unscoped: the row with a bad `project_id` is in no Project's scope.
        let page = read(&store, None, None, COCKPIT_PAGE_MAXIMUM).unwrap();
        let ControlResponse::TerminalBindingPage {
            rows,
            invalid_rows,
            next,
            ..
        } = page
        else {
            panic!("terminal binding page");
        };
        assert_eq!(invalid_rows, 0);
        assert!(next.is_none());
        assert_eq!(
            rows,
            [
                withheld(&bad_body, Withheld::Invalid),
                withheld(&bad_project, Withheld::Invalid),
                withheld(&bad_state, Withheld::Invalid),
                withheld(&bad_key, Withheld::Invalid),
                shown(&valid),
            ]
        );
    }

    // T-BIND-CAS mutation: make `ensure_utf8` in Store initialization accept
    // any encoding. A UTF-16 Store then opens, and its List measures stored
    // text in UTF-16 bytes while Set measures it in UTF-8 bytes.
    #[test]
    fn t_bind_cas_store_refuses_a_non_utf8_database() {
        for encoding in ["UTF-16le", "UTF-16be"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("state.db");
            let raw = rusqlite::Connection::open(&path).unwrap();
            raw.pragma_update(None, "encoding", encoding).unwrap();
            // The first write fixes the encoding; the database stays empty.
            raw.execute_batch("CREATE TABLE fix(x); DROP TABLE fix;")
                .unwrap();
            drop(raw);
            let error = Store::open(&path).err().expect("a UTF-16 Store opened");
            assert!(format!("{error:#}").contains("text encoding"), "{error:#}");
            let raw = rusqlite::Connection::open(&path).unwrap();
            let stored: String = raw
                .pragma_query_value(None, "encoding", |row| row.get(0))
                .unwrap();
            assert_eq!(stored, encoding);
            let version: i64 = raw
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap();
            assert_eq!(version, 0);
            let objects: i64 = raw
                .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
                .unwrap();
            assert_eq!(objects, 0);
        }
    }

    // T-BIND-CAS mutation: look the Project up (or read a binding row)
    // before comparing the cursor epoch.
    #[test]
    fn t_bind_cas_stale_cursor_is_checked_before_any_row() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        let mut store = Store::memory().unwrap();
        let selected = project(&mut store, "selected");
        let live = binding(selected, 1, TerminalBindingState::Live);
        insert(&store, &live).unwrap();
        let stale = CockpitCursor {
            epoch: 0,
            after: CockpitKey::try_from(live.id.to_string()).unwrap(),
        };
        let db = &store.connection;
        db.authorizer(Some(|context: AuthContext<'_>| match context.action {
            AuthAction::Read { .. } => Authorization::Deny,
            _ => Authorization::Allow,
        }));
        for project in [Some(ProjectId::new()), Some(selected), None] {
            assert_eq!(
                read(&store, project, Some(&stale), 1).unwrap_err(),
                UnavailableReason::ReadScopeChanged,
                "{project:?}"
            );
        }
        db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
    }
}
