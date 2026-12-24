//! Store-only cockpit projection. All queries share the caller's read transaction.
use super::read::{READ_PAGE_BYTES, ReadAnswer};
use crate::cockpit::limits::{
    COCKPIT_BRANCH_BYTES, COCKPIT_GOAL_BODY_BYTES, COCKPIT_GOAL_TASKS, COCKPIT_KEY_BYTES,
    COCKPIT_NAME_BYTES, COCKPIT_PAGE_DECODE_BYTES, COCKPIT_PATH_BYTES, COCKPIT_PHASE_BYTES,
    COCKPIT_PROJECT_BODY_BYTES, COCKPIT_ROOT_COMMITS, COCKPIT_TASK_BODY_BYTES, COCKPIT_TITLE_BYTES,
};
use crate::domain::{
    Goal, GoalId, GoalState, Project, ProjectId, ProjectState, Task, TaskId, TaskState,
};
use crate::project::public_reason;
use crate::runtime::control::{
    CockpitCursor, CockpitGoalFields, CockpitGoalHeader, CockpitGoalRow, CockpitKey,
    CockpitLocationSource, CockpitPhase, CockpitPipelineStep, CockpitPipelineStepState,
    CockpitProjectFields, CockpitProjectRow, CockpitRepositoryIdentity, CockpitState,
    CockpitStateReason, CockpitStatus, CockpitTaskCursor, CockpitTaskFields, CockpitTaskRow,
    ControlResponse, Shown, UnavailableReason, Withheld,
};
use crate::state::decode;
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, Row, Statement, ToSql, Transaction, named_params, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{fmt::Display, path::PathBuf, str::FromStr};

// The SQL texts the readers prepare, with `Scope::scan_sql`, `goal_run_sql`
// and `task_run_sql`. T-A-WORK explains these same texts.
const PROJECT_EXISTS_SQL: &str = "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)";
const GOAL_CURSOR_SQL: &str = "SELECT EXISTS(SELECT 1 FROM goals WHERE id=?2
     AND CASE WHEN octet_length(project_id)<=?3 THEN project_id=?1 END)";
const TASK_CURSOR_SQL: &str = "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1
     AND CASE WHEN octet_length(goal_id)<=?4 AND octet_length(project_id)<=?4
              THEN goal_id=?2 AND project_id=?3 END)";
const PROJECT_FIELDS_SQL: &str = "SELECT CASE WHEN octet_length(root)<=?2 THEN root END,
        CASE WHEN octet_length(body)<=?3 THEN body END
 FROM projects WHERE id=?1
   AND octet_length(root)<=?2 AND octet_length(body)<=?3";
const GOAL_BODY_SQL: &str = "SELECT CASE WHEN octet_length(body)<=?3 THEN body END
 FROM goals WHERE id=?1
   AND CASE WHEN octet_length(project_id)<=?4 THEN project_id=?2 END";
const TASK_GOAL_SQL: &str = "SELECT CASE WHEN typeof(version)='integer' THEN version END,
        octet_length(body)
 FROM goals WHERE id=?1
   AND CASE WHEN octet_length(project_id)<=?3 THEN project_id=?2 END";
/// Sizes the Task keys of a Goal before any of them is sorted or compared.
const TASK_INVENTORY_SQL: &str = "SELECT count(*), max(key_bytes) FROM (
     SELECT octet_length(id) AS key_bytes FROM tasks INDEXED BY tasks_by_goal
     WHERE goal_id=?1 LIMIT ?2
 )";
const TASK_SIZES_SQL: &str = "SELECT CASE WHEN typeof(version)='integer' THEN version END,
        octet_length(body), typeof(issue) IN ('null','integer'),
        CASE WHEN typeof(issue)='integer' THEN issue END
 FROM tasks WHERE id=?1";
const TASK_BODY_SQL: &str = "SELECT CASE WHEN octet_length(body)<=?2 THEN body END
 FROM tasks WHERE id=?1";
const GOAL_FLAGS_SQL: &str = "SELECT EXISTS(SELECT 1 FROM goal_authority WHERE goal_id=?1),
        EXISTS(SELECT 1 FROM goal_execution_profiles WHERE goal_id=?1)";
/// kind and state are read only behind the sizes of the columns before
/// them, so a corrupt step row cannot make the probe read its overflow.
const PIPELINE_STEP_SQL: &str = "SELECT CASE WHEN typeof(seq)='integer'
             AND typeof(attempt)='integer' AND octet_length(kind)<=?2 THEN kind END,
        CASE WHEN typeof(seq)='integer' AND typeof(attempt)='integer'
             AND octet_length(kind)<=?2 AND ifnull(octet_length(provider),0)<=?2
             AND typeof(owner_epoch)='integer' AND typeof(round)='integer'
             AND octet_length(state)<=?2 THEN state END
 FROM pipeline_steps WHERE run_id=?1 ORDER BY seq DESC, attempt DESC LIMIT 1";

#[derive(Clone, Copy)]
enum Scope {
    Projects,
    Goals(ProjectId),
    Tasks(ProjectId, GoalId),
}

impl Scope {
    fn select(self) -> &'static str {
        match self {
            Self::Projects => "FROM projects",
            Self::Goals(_) => "FROM goals INDEXED BY goals_by_project WHERE project_id=:project",
            // The CASE keeps a corrupt, long project_id from being compared.
            Self::Tasks(_, _) => {
                "FROM tasks INDEXED BY tasks_by_goal WHERE goal_id=:goal
                 AND CASE WHEN octet_length(project_id)<=:key_cap THEN project_id=:project END"
            }
        }
    }

    fn cursor_exists(self, tx: &Transaction<'_>, key: &CockpitKey) -> Result<bool> {
        let key = key.as_str();
        let present = match self {
            Self::Projects => tx.query_row(PROJECT_EXISTS_SQL, [key], |row| row.get(0))?,
            Self::Goals(project) => tx.query_row(
                GOAL_CURSOR_SQL,
                params![project.to_string(), key, COCKPIT_KEY_BYTES as i64],
                |row| row.get(0),
            )?,
            Self::Tasks(project, goal) => tx.query_row(
                TASK_CURSOR_SQL,
                params![
                    key,
                    goal.to_string(),
                    project.to_string(),
                    COCKPIT_KEY_BYTES as i64
                ],
                |row| row.get(0),
            )?,
        };
        Ok(present)
    }

    /// The scan of one page and its lookahead row, after a cursor or not.
    fn scan_sql(self, after: bool) -> String {
        let columns = match self {
            Self::Projects => {
                ", CASE WHEN octet_length(id)<=:key_cap AND octet_length(root)<=:root_cap
                         AND typeof(version)='integer' THEN version END,
                   octet_length(body), octet_length(root)"
            }
            Self::Goals(_) => {
                ", CASE WHEN octet_length(id)<=:key_cap AND typeof(version)='integer'
                         THEN version END, octet_length(body)"
            }
            Self::Tasks(_, _) => "",
        };
        let seek = match (self, after) {
            (_, false) => "",
            (Self::Projects, true) => " WHERE id>:after",
            (_, true) => " AND id>:after",
        };
        // SQLite may materialise a long index key while positioning at the
        // first row, seeking a continuation, or comparing keys in the scan.
        // Writers only produce typed IDs. This same-UID corruption residual
        // does not apply to bodies or to root and run location columns.
        format!(
            "SELECT CASE WHEN octet_length(id)<=:key_cap THEN id END{columns} {}{seek} ORDER BY id LIMIT :count",
            self.select(),
        )
    }

    fn scan(
        self,
        tx: &Transaction<'_>,
        after: Option<&CockpitKey>,
        maximum: usize,
    ) -> Result<Vec<Scanned>> {
        let mut statement = tx.prepare(&self.scan_sql(after.is_some()))?;
        bind(&mut statement, ":key_cap", COCKPIT_KEY_BYTES as i64)?;
        bind(&mut statement, ":count", maximum as i64 + 1)?;
        if let Some(after) = after {
            bind(&mut statement, ":after", after.as_str())?;
        }
        match self {
            Self::Projects => bind(&mut statement, ":root_cap", COCKPIT_PATH_BYTES as i64)?,
            Self::Goals(project) => bind(&mut statement, ":project", project.to_string())?,
            Self::Tasks(project, goal) => {
                bind(&mut statement, ":project", project.to_string())?;
                bind(&mut statement, ":goal", goal.to_string())?;
            }
        }
        let mut rows = statement.raw_query();
        let mut scanned = Vec::new();
        while let Some(row) = rows.next()? {
            let key = row
                .get::<_, String>(0)
                .ok()
                .and_then(|key| CockpitKey::try_from(key).ok());
            let metadata = if matches!(self, Self::Tasks(_, _)) || key.is_none() {
                None
            } else {
                Some(Metadata {
                    version: positive_version(row, 1)?,
                    body_bytes: row.get(2)?,
                    root_bytes: match self {
                        Self::Projects => row.get(3)?,
                        _ => 0,
                    },
                })
            };
            let unrepresentable = key.is_none();
            scanned.push(Scanned { key, metadata });
            if unrepresentable {
                break;
            }
        }
        Ok(scanned)
    }
}

fn bind(statement: &mut Statement<'_>, name: &str, value: impl ToSql) -> Result<()> {
    let index = statement
        .parameter_index(name)?
        .context("missing scan parameter")?;
    statement.raw_bind_parameter(index, value)?;
    Ok(())
}

struct Scanned {
    key: Option<CockpitKey>,
    metadata: Option<Metadata>,
}

struct Metadata {
    version: Option<u64>,
    body_bytes: usize,
    root_bytes: usize,
}

fn positive_version(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<u64>> {
    Ok(row
        .get::<_, Option<i64>>(column)?
        .and_then(|version| u64::try_from(version).ok().filter(|version| *version > 0)))
}

fn canonical_id<T: FromStr + Display>(key: &CockpitKey) -> Option<T> {
    let id: T = key.as_str().parse().ok()?;
    (id.to_string() == key.as_str()).then_some(id)
}

fn cursor_refusal(
    tx: &Transaction<'_>,
    scope: Scope,
    current: (u64, Option<u64>),
    after: Option<(u64, Option<u64>, &CockpitKey)>,
) -> Result<Option<UnavailableReason>> {
    let Some((epoch, goal_version, key)) = after else {
        return Ok(None);
    };
    if (epoch, goal_version) != current {
        return Ok(Some(UnavailableReason::ReadScopeChanged));
    }
    Ok((!scope.cursor_exists(tx, key)?).then_some(UnavailableReason::ReadCursorInvalid))
}

enum Candidate<T> {
    Invalid,
    Filtered,
    Row(T),
    DecodeLimit,
}

fn pack_page<T: Serialize>(
    scanned: Vec<Scanned>,
    maximum: usize,
    mut project_row: impl FnMut(&CockpitKey, Option<Metadata>, &mut usize) -> Result<Candidate<T>>,
    page: impl Fn(Vec<T>, u32, Option<CockpitKey>) -> ControlResponse,
) -> Result<ReadAnswer> {
    if scanned.iter().any(|row| row.key.is_none()) {
        return Ok(Err(UnavailableReason::ReadKeyUnrepresentable));
    }
    let total = scanned.len();
    let mut fetched = 0;
    let mut rows = Vec::new();
    let mut rows_bytes = 0;
    let mut invalid = 0;
    let mut next = None;
    for (index, scanned) in scanned.into_iter().take(maximum).enumerate() {
        let key = scanned.key.context("missing scanned key")?;
        let (row, invalid_row) = match project_row(&key, scanned.metadata, &mut fetched)? {
            Candidate::Invalid => (None, 1),
            Candidate::Filtered => (None, 0),
            Candidate::DecodeLimit => break,
            Candidate::Row(row) => (Some(row), 0),
        };
        // The final candidate of a final page is tested with next = null.
        // Otherwise reserve the actual cursor, including any escaped key bytes.
        let cursor = (index + 1 < total).then_some(key);
        let envelope = page(Vec::new(), invalid + invalid_row, cursor.clone());
        let row_bytes = match &row {
            Some(row) => serde_json::to_vec(row)?.len() + usize::from(!rows.is_empty()),
            None => 0,
        };
        if serde_json::to_vec(&envelope)?.len() + rows_bytes + row_bytes > READ_PAGE_BYTES {
            break;
        }
        rows.extend(row);
        rows_bytes += row_bytes;
        next = cursor;
        invalid += invalid_row;
        if index + 1 == total {
            return Ok(Ok(page(rows, invalid, None)));
        }
    }
    if total != 0 && next.is_none() {
        return Ok(Err(UnavailableReason::ReadProjectionTooLarge));
    }
    Ok(Ok(page(rows, invalid, next)))
}

#[derive(PartialEq, Eq)]
enum Admission {
    Fetch,
    Withhold,
    EndPage,
}

fn admit(size: &Metadata, body_cap: usize, fetched: &mut usize) -> Admission {
    if size.body_bytes > body_cap {
        return Admission::Withhold;
    }
    let bytes = size.body_bytes + size.root_bytes;
    if bytes > COCKPIT_PAGE_DECODE_BYTES - *fetched {
        return Admission::EndPage;
    }
    *fetched += bytes;
    Admission::Fetch
}

fn value<T>(value: T) -> Shown<T> {
    Shown::Value { value }
}

fn withheld<T>(reason: Withheld) -> Shown<T> {
    Shown::Withheld { reason }
}

fn bounded<T>(text: String, cap: usize, show: impl FnOnce(String) -> Shown<T>) -> Shown<T> {
    if text.len() > cap {
        withheld(Withheld::TooLarge)
    } else {
        show(text)
    }
}

fn path(path: PathBuf) -> Shown<PathBuf> {
    let Some(text) = path.to_str() else {
        return withheld(Withheld::Invalid);
    };
    if text.len() > COCKPIT_PATH_BYTES {
        withheld(Withheld::TooLarge)
    } else if !path.is_absolute() {
        withheld(Withheld::Invalid)
    } else {
        value(path)
    }
}

fn branch(branch: String) -> Shown<String> {
    bounded(branch, COCKPIT_BRANCH_BYTES, |branch| {
        if branch.bytes().any(|byte| byte.is_ascii_control()) {
            withheld(Withheld::Invalid)
        } else {
            value(branch)
        }
    })
}

fn optional<T, U>(stored: Option<T>, project: impl FnOnce(T) -> Shown<U>) -> Shown<U> {
    stored.map_or(Shown::Absent {}, project)
}

fn repository(stored: &str) -> Shown<CockpitRepositoryIdentity> {
    let Ok((common_dir, base_root_commits)) =
        serde_json::from_str::<(PathBuf, Vec<String>)>(stored)
    else {
        return withheld(Withheld::Invalid);
    };
    if base_root_commits.is_empty()
        || base_root_commits.len() > COCKPIT_ROOT_COMMITS
        || base_root_commits.windows(2).any(|pair| pair[0] > pair[1])
        || base_root_commits.iter().any(|commit| {
            !matches!(commit.len(), 40 | 64)
                || !commit
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    {
        return withheld(Withheld::Invalid);
    }
    match path(common_dir) {
        Shown::Value { value: common_dir } => value(CockpitRepositoryIdentity {
            common_dir,
            base_root_commits,
        }),
        Shown::Withheld { reason } => withheld(reason),
        Shown::Absent {} => withheld(Withheld::Invalid),
    }
}

fn decode_body<T: DeserializeOwned>(text: Option<String>, extra_bytes: usize) -> Option<T> {
    #[cfg(test)]
    if let Some(body) = &text {
        tests::count_body(body.len() + extra_bytes);
    }
    let _ = extra_bytes;
    decode(text?).ok()
}

fn text(row: &Row<'_>, column: usize) -> Option<String> {
    row.get::<_, Option<String>>(column).ok().flatten()
}

pub(super) fn projects(
    tx: &Transaction<'_>,
    epoch: u64,
    after: Option<&CockpitCursor>,
    maximum: usize,
) -> Result<ReadAnswer> {
    let scope = Scope::Projects;
    if let Some(reason) = cursor_refusal(
        tx,
        scope,
        (epoch, None),
        after.map(|cursor| (cursor.epoch, None, &cursor.after)),
    )? {
        return Ok(Err(reason));
    }
    let scanned = scope.scan(tx, after.map(|cursor| &cursor.after), maximum)?;
    pack_page(
        scanned,
        maximum,
        |key, size, fetched| project_row(tx, key, size.context("missing Project sizes")?, fetched),
        |rows, invalid_rows, next| ControlResponse::CockpitProjectPage {
            epoch,
            rows,
            invalid_rows,
            next: next.map(|after| CockpitCursor { epoch, after }),
        },
    )
}

fn project_row(
    tx: &Transaction<'_>,
    key: &CockpitKey,
    size: Metadata,
    fetched: &mut usize,
) -> Result<Candidate<CockpitProjectRow>> {
    let Some(id) = canonical_id::<ProjectId>(key) else {
        return Ok(Candidate::Invalid);
    };
    // A non-inline version follows root in the SQLite record, so its exact
    // value cannot be read without the oversized root's overflow chain. The
    // row is counted as invalid and consumed; no part of it is returned.
    if size.root_bytes > COCKPIT_PATH_BYTES {
        return Ok(Candidate::Invalid);
    }
    let Some(version) = size.version else {
        return Ok(Candidate::Invalid);
    };
    let body = match admit(&size, COCKPIT_PROJECT_BODY_BYTES, fetched) {
        Admission::EndPage => return Ok(Candidate::DecodeLimit),
        Admission::Withhold => withheld(Withheld::TooLarge),
        Admission::Fetch => {
            let (root, body) = tx.query_row(
                PROJECT_FIELDS_SQL,
                params![
                    key.as_str(),
                    COCKPIT_PATH_BYTES as i64,
                    COCKPIT_PROJECT_BODY_BYTES as i64
                ],
                |row| Ok((text(row, 0), text(row, 1))),
            )?;
            let project = decode_body::<Project>(body, root.as_ref().map_or(0, String::len))
                .filter(|project| {
                    root.is_some()
                        && project.root.to_str() == root.as_deref()
                        && project.id == id
                        && project.version == version
                });
            match project {
                Some(project) if project.state == ProjectState::Removed => {
                    return Ok(Candidate::Filtered);
                }
                Some(project) => value(CockpitProjectFields {
                    name: bounded(project.name, COCKPIT_NAME_BYTES, value),
                    state: project.state,
                    blocked_reason: project.blocked_reason.as_deref().map(public_reason),
                    root: path(project.root),
                    worktree_root: path(project.worktree_root),
                    base_branch: branch(project.base_branch),
                    repository: repository(&project.repository_identity),
                    updated_at: project.updated_at,
                }),
                None => withheld(Withheld::Invalid),
            }
        }
    };
    Ok(Candidate::Row(CockpitProjectRow { id, version, body }))
}

pub(super) fn goals(
    tx: &Transaction<'_>,
    epoch: u64,
    project: ProjectId,
    after: Option<&CockpitCursor>,
    maximum: usize,
) -> Result<ReadAnswer> {
    let scope = Scope::Goals(project);
    if after.is_some_and(|cursor| cursor.epoch != epoch) {
        return Ok(Err(UnavailableReason::ReadScopeChanged));
    }
    let exists: bool = tx.query_row(PROJECT_EXISTS_SQL, [project.to_string()], |row| row.get(0))?;
    ensure!(exists, "unknown Project");
    if let Some(after) = after
        && !scope.cursor_exists(tx, &after.after)?
    {
        return Ok(Err(UnavailableReason::ReadCursorInvalid));
    }
    let scanned = scope.scan(tx, after.map(|cursor| &cursor.after), maximum)?;
    pack_page(
        scanned,
        maximum,
        |key, size, fetched| {
            goal_row(
                tx,
                project,
                key,
                size.context("missing Goal sizes")?,
                fetched,
            )
        },
        |rows, invalid_rows, next| ControlResponse::CockpitGoalPage {
            project,
            epoch,
            rows,
            invalid_rows,
            next: next.map(|after| CockpitCursor { epoch, after }),
        },
    )
}

fn goal_body(
    tx: &Transaction<'_>,
    project: ProjectId,
    id: GoalId,
    version: u64,
) -> Result<Option<Goal>> {
    let body = tx.query_row(
        GOAL_BODY_SQL,
        params![
            id.to_string(),
            project.to_string(),
            COCKPIT_GOAL_BODY_BYTES as i64,
            COCKPIT_KEY_BYTES as i64
        ],
        |row| Ok(text(row, 0)),
    )?;
    Ok(decode_body::<Goal>(body, 0)
        .filter(|goal| goal.id == id && goal.project_id == project && goal.version == version))
}

fn goal_row(
    tx: &Transaction<'_>,
    project: ProjectId,
    key: &CockpitKey,
    size: Metadata,
    fetched: &mut usize,
) -> Result<Candidate<CockpitGoalRow>> {
    let (Some(id), Some(version)) = (canonical_id::<GoalId>(key), size.version) else {
        return Ok(Candidate::Invalid);
    };
    let body = match admit(&size, COCKPIT_GOAL_BODY_BYTES, fetched) {
        Admission::EndPage => return Ok(Candidate::DecodeLimit),
        Admission::Withhold => withheld(Withheld::TooLarge),
        Admission::Fetch => match goal_body(tx, project, id, version)? {
            Some(goal) => {
                let (accepted, pipeline, status) = goal_status(tx, &goal)?;
                value(CockpitGoalFields {
                    title: bounded(goal.title, COCKPIT_TITLE_BYTES, value),
                    state: goal.state,
                    accepted,
                    pipeline,
                    status,
                    updated_at: goal.updated_at,
                })
            }
            None => withheld(Withheld::Invalid),
        },
    };
    Ok(Candidate::Row(CockpitGoalRow { id, version, body }))
}

pub(super) fn tasks(
    tx: &Transaction<'_>,
    epoch: u64,
    project: ProjectId,
    goal: GoalId,
    after: Option<&CockpitTaskCursor>,
    maximum: usize,
) -> Result<ReadAnswer> {
    let (version, goal_bytes) = tx
        .query_row(
            TASK_GOAL_SQL,
            params![
                goal.to_string(),
                project.to_string(),
                COCKPIT_KEY_BYTES as i64
            ],
            |row| Ok((positive_version(row, 0)?, row.get::<_, usize>(1)?)),
        )
        .optional()?
        .context("unknown Goal in Project")?;
    let goal_version = version.context("invalid stored Goal version")?;
    let scope = Scope::Tasks(project, goal);
    if let Some(reason) = cursor_refusal(
        tx,
        scope,
        (epoch, Some(goal_version)),
        after.map(|cursor| (cursor.epoch, Some(cursor.goal_version), &cursor.after)),
    )? {
        return Ok(Err(reason));
    }
    // The composite foreign key makes goal_id determine project_id. Reading
    // project_id here would seek past a corrupt, long Task key in the record
    // before its length had been checked.
    let (count, max_key): (usize, Option<usize>) = tx.query_row(
        TASK_INVENTORY_SQL,
        params![goal.to_string(), COCKPIT_GOAL_TASKS as i64 + 1],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if count > COCKPIT_GOAL_TASKS {
        return Ok(Err(UnavailableReason::ReadProjectionTooLarge));
    }
    if max_key.is_some_and(|bytes| bytes > COCKPIT_KEY_BYTES) {
        return Ok(Err(UnavailableReason::ReadKeyUnrepresentable));
    }
    let header = goal_header(tx, project, goal, goal_version, goal_bytes)?;
    let scanned = scope.scan(tx, after.map(|cursor| &cursor.after), maximum)?;
    pack_page(
        scanned,
        maximum,
        |key, _, fetched| task_row(tx, project, goal, &header, key, fetched),
        |rows, invalid_rows, next| ControlResponse::CockpitTaskPage {
            project,
            goal,
            epoch,
            goal_version,
            header,
            rows,
            invalid_rows,
            next: next.map(|after| CockpitTaskCursor {
                epoch,
                goal_version,
                after,
            }),
        },
    )
}

fn goal_header(
    tx: &Transaction<'_>,
    project: ProjectId,
    id: GoalId,
    version: u64,
    size: usize,
) -> Result<CockpitGoalHeader> {
    if size > COCKPIT_GOAL_BODY_BYTES {
        return Ok(CockpitGoalHeader::Unreadable {
            reason: Withheld::TooLarge,
        });
    }
    let Some(goal) = goal_body(tx, project, id, version)? else {
        return Ok(CockpitGoalHeader::Unreadable {
            reason: Withheld::Invalid,
        });
    };
    let (accepted, pipeline, status) = goal_status(tx, &goal)?;
    Ok(CockpitGoalHeader::Readable {
        state: goal.state,
        accepted,
        pipeline,
        status,
    })
}

fn task_row(
    tx: &Transaction<'_>,
    project: ProjectId,
    goal: GoalId,
    header: &CockpitGoalHeader,
    key: &CockpitKey,
    fetched: &mut usize,
) -> Result<Candidate<CockpitTaskRow>> {
    let Some(id) = canonical_id::<TaskId>(key) else {
        return Ok(Candidate::Invalid);
    };
    let (size, issue_ok, issue) = tx.query_row(TASK_SIZES_SQL, [key.as_str()], |row| {
        Ok((
            Metadata {
                version: positive_version(row, 0)?,
                body_bytes: row.get(1)?,
                root_bytes: 0,
            },
            row.get::<_, bool>(2)?,
            row.get::<_, Option<i64>>(3)?,
        ))
    })?;
    let Some(version) = size.version else {
        return Ok(Candidate::Invalid);
    };
    let body = match admit(&size, COCKPIT_TASK_BODY_BYTES, fetched) {
        Admission::EndPage => return Ok(Candidate::DecodeLimit),
        Admission::Withhold => withheld(Withheld::TooLarge),
        Admission::Fetch => {
            let issue = match issue.map(u64::try_from).transpose() {
                Ok(issue) if issue_ok => issue,
                _ => {
                    return Ok(Candidate::Row(CockpitTaskRow {
                        id,
                        version,
                        body: withheld(Withheld::Invalid),
                    }));
                }
            };
            let body = tx.query_row(
                TASK_BODY_SQL,
                params![key.as_str(), COCKPIT_TASK_BODY_BYTES as i64],
                |row| Ok(text(row, 0)),
            )?;
            let task = decode_body::<Task>(body, 0).filter(|task| {
                task.issue == issue
                    && task.id == id
                    && task.project_id == project
                    && task.goal_id == goal
                    && task.version == version
            });
            match task {
                Some(task) => value(task_fields(tx, header, task)?),
                None => withheld(Withheld::Invalid),
            }
        }
    };
    Ok(Candidate::Row(CockpitTaskRow { id, version, body }))
}

#[derive(Clone, Copy)]
enum RunState {
    Running,
    Held,
    Completed,
    Abandoned,
    Invalid,
}

impl RunState {
    fn read(state: &str) -> Self {
        match state {
            "running" => Self::Running,
            "held" => Self::Held,
            "completed" => Self::Completed,
            "abandoned" => Self::Abandoned,
            _ => Self::Invalid,
        }
    }
}

#[derive(Clone, Copy)]
enum RunStatus {
    Absent,
    Mismatch,
    Scoped(RunState),
}

fn classified(reason: CockpitStateReason) -> CockpitState {
    use CockpitStateReason::*;
    let status = match reason {
        GoalWaitingHuman | TaskWaitingHuman | TaskWaitingApproval | PipelineHeld => {
            CockpitStatus::WaitingForHuman
        }
        GoalRunning | TaskWorking | PipelineRunning => CockpitStatus::Active,
        GoalCompleted | GoalCancelled | GoalPaused | TaskCompleted | TaskCancelled | TaskMerged
        | PipelineCompleted | PipelineAbandoned => CockpitStatus::Stopped,
        GoalFailed | TaskFailed => CockpitStatus::Failed,
        GoalUnreadable
        | GoalNotAccepted
        | GoalNotRunning
        | GoalBlocked
        | TaskStateNotClassified
        | PipelineRunMismatch => CockpitStatus::Unknown,
    };
    CockpitState { status, reason }
}

fn goal_status(tx: &Transaction<'_>, goal: &Goal) -> Result<(bool, bool, CockpitState)> {
    let goal_id = goal.id.to_string();
    let (accepted, pipeline) = tx.query_row(GOAL_FLAGS_SQL, [&goal_id], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    let run = tx
        .query_row(
            &goal_run_sql(),
            named_params! {
                ":goal": &goal_id, ":project": goal.project_id.to_string(),
                ":key_cap": COCKPIT_KEY_BYTES as i64, ":word_cap": COCKPIT_PHASE_BYTES as i64,
            },
            |row| Ok((row.get::<_, Option<bool>>(0)?, text(row, 1))),
        )
        .optional()?;
    let run = match run {
        None => RunStatus::Absent,
        Some((Some(true), Some(state))) if pipeline => RunStatus::Scoped(RunState::read(&state)),
        Some(_) => RunStatus::Mismatch,
    };
    Ok((
        accepted,
        pipeline,
        classified(goal_reason(goal.state, accepted, run)),
    ))
}

fn goal_reason(state: GoalState, accepted: bool, run: RunStatus) -> CockpitStateReason {
    use CockpitStateReason::*;
    if state == GoalState::WaitingHuman {
        return GoalWaitingHuman;
    }
    match run {
        RunStatus::Mismatch | RunStatus::Scoped(RunState::Invalid) => return PipelineRunMismatch,
        RunStatus::Scoped(RunState::Held) => return PipelineHeld,
        RunStatus::Absent | RunStatus::Scoped(_) => {}
    }
    match state {
        GoalState::WaitingHuman => GoalWaitingHuman,
        GoalState::Completed => GoalCompleted,
        GoalState::Cancelled => GoalCancelled,
        GoalState::Paused => GoalPaused,
        GoalState::Failed => GoalFailed,
        _ if !accepted => GoalNotAccepted,
        GoalState::Analyzing | GoalState::Running => GoalRunning,
        GoalState::Created => GoalNotRunning,
        GoalState::Blocked => GoalBlocked,
    }
}

fn goal_running(state: GoalState) -> bool {
    matches!(state, GoalState::Analyzing | GoalState::Running)
}

fn task_reason(
    header: &CockpitGoalHeader,
    stored: TaskState,
    run: RunStatus,
) -> CockpitStateReason {
    use CockpitStateReason::*;
    let CockpitGoalHeader::Readable {
        state, accepted, ..
    } = *header
    else {
        return GoalUnreadable;
    };
    match run {
        RunStatus::Mismatch | RunStatus::Scoped(RunState::Invalid) => return PipelineRunMismatch,
        RunStatus::Scoped(RunState::Held) => return PipelineHeld,
        RunStatus::Scoped(RunState::Completed) => return PipelineCompleted,
        RunStatus::Scoped(RunState::Abandoned) => return PipelineAbandoned,
        RunStatus::Scoped(RunState::Running) if !accepted => return GoalNotAccepted,
        RunStatus::Scoped(RunState::Running) if !goal_running(state) => return GoalNotRunning,
        RunStatus::Scoped(RunState::Running) => return PipelineRunning,
        RunStatus::Absent => {}
    }
    match stored {
        TaskState::WaitingHuman => TaskWaitingHuman,
        TaskState::WaitingApproval => TaskWaitingApproval,
        TaskState::Failed => TaskFailed,
        TaskState::Completed => TaskCompleted,
        TaskState::Merged => TaskMerged,
        TaskState::Cancelled => TaskCancelled,
        _ if !accepted => GoalNotAccepted,
        _ if !goal_running(state) => GoalNotRunning,
        TaskState::Consulting
        | TaskState::Planning
        | TaskState::Implementing
        | TaskState::Testing
        | TaskState::Reviewing
        | TaskState::Fixing => TaskWorking,
        TaskState::Created
        | TaskState::WaitingReview
        | TaskState::WaitingQuota
        | TaskState::WaitingCapacity
        | TaskState::WaitingResource
        | TaskState::ReadyForPr
        | TaskState::PrCreated => TaskStateNotClassified,
    }
}

enum TaskRun {
    Absent,
    Mismatch,
    Scoped {
        id: String,
        state: RunState,
        worktree: Shown<PathBuf>,
        branch: Shown<String>,
    },
}

fn bounded_column<T>(
    row: &Row<'_>,
    column: usize,
    cap: usize,
    project: impl FnOnce(String) -> Shown<T>,
) -> rusqlite::Result<Shown<T>> {
    Ok(match row.get::<_, Option<usize>>(column + 1)? {
        None => Shown::Absent {},
        Some(size) if size > cap => withheld(Withheld::TooLarge),
        Some(_) => text(row, column).map_or_else(|| withheld(Withheld::Invalid), project),
    })
}

/// Every `pipeline_runs` column stored before `state` has a bounded size, so
/// later columns can be read without a long value's overflow pages. Keys
/// longer than `COCKPIT_KEY_BYTES` make the run a mismatch, never read.
const RUN_HEAD: &str = "octet_length(id)<=:key_cap AND ifnull(octet_length(task_id),0)<=:key_cap
     AND octet_length(goal_id)<=:key_cap AND octet_length(project_id)<=:key_cap
     AND typeof(owner_epoch)='integer' AND typeof(version)='integer'";

/// The columns between `state` and `worktree` are bounded as well.
const RUN_LOCATION: &str = "octet_length(state)<=:word_cap AND typeof(round)='integer'
     AND octet_length(base_commit)<=:key_cap AND octet_length(head_commit)<=:key_cap";

/// The Goal run probe. Scope equality is decided in SQL behind the size
/// guard, so a foreign key of any length is never materialised to report a
/// mismatch.
fn goal_run_sql() -> String {
    format!(
        "SELECT CASE WHEN {RUN_HEAD} THEN project_id=:project END,
                CASE WHEN {RUN_HEAD} AND octet_length(state)<=:word_cap THEN state END
         FROM pipeline_runs WHERE goal_id=:goal AND kind='goal'"
    )
}

/// The Task run probe. Even a non-pipeline Goal can have a stray run: the
/// probe goes by the partial unique index for mismatch, and gates all
/// location text on scope equality, which SQL decides behind the size guard.
fn task_run_sql() -> String {
    format!(
        "SELECT CASE WHEN {RUN_HEAD} THEN id END,
                CASE WHEN {RUN_HEAD} THEN project_id=:project AND goal_id=:goal END,
                CASE WHEN {RUN_HEAD} AND octet_length(state)<=:word_cap THEN state END,
                CASE WHEN :pipeline AND {RUN_HEAD} AND project_id=:project AND goal_id=:goal
                     AND {RUN_LOCATION} AND octet_length(worktree)<=:path_cap
                     THEN worktree END,
                octet_length(worktree),
                CASE WHEN :pipeline AND {RUN_HEAD} AND project_id=:project AND goal_id=:goal
                     AND {RUN_LOCATION} AND octet_length(worktree)<=:path_cap
                     AND octet_length(branch)<=:branch_cap THEN branch END,
                octet_length(branch)
         FROM pipeline_runs WHERE task_id=:task AND kind='task'"
    )
}

fn task_run(tx: &Transaction<'_>, task: &Task, pipeline: bool) -> Result<TaskRun> {
    let run = tx
        .query_row(
            &task_run_sql(),
            named_params! {
                ":task": task.id.to_string(), ":project": task.project_id.to_string(),
                ":goal": task.goal_id.to_string(), ":pipeline": pipeline,
                ":key_cap": COCKPIT_KEY_BYTES as i64, ":word_cap": COCKPIT_PHASE_BYTES as i64,
                ":path_cap": COCKPIT_PATH_BYTES as i64, ":branch_cap": COCKPIT_BRANCH_BYTES as i64,
            },
            |row| {
                let (Some(id), Some(true), Some(state)) =
                    (text(row, 0), row.get::<_, Option<bool>>(1)?, text(row, 2))
                else {
                    return Ok(TaskRun::Mismatch);
                };
                if !pipeline {
                    return Ok(TaskRun::Mismatch);
                }
                let worktree =
                    bounded_column(row, 3, COCKPIT_PATH_BYTES, |text| path(PathBuf::from(text)))?;
                // Branch follows worktree in the SQLite record. Even a
                // short branch can require the oversized worktree's pages.
                let branch = if matches!(
                    worktree,
                    Shown::Withheld {
                        reason: Withheld::TooLarge
                    }
                ) {
                    withheld(Withheld::TooLarge)
                } else {
                    bounded_column(row, 5, COCKPIT_BRANCH_BYTES, branch)?
                };
                Ok(TaskRun::Scoped {
                    id,
                    state: RunState::read(&state),
                    worktree,
                    branch,
                })
            },
        )
        .optional()?;
    Ok(run.unwrap_or(TaskRun::Absent))
}

fn pipeline_phase(tx: &Transaction<'_>, run: &str) -> Result<Shown<CockpitPhase>> {
    let step = tx
        .query_row(
            PIPELINE_STEP_SQL,
            params![run, COCKPIT_PHASE_BYTES as i64],
            |row| Ok((text(row, 0), text(row, 1))),
        )
        .optional()?;
    let Some((kind, state)) = step else {
        return Ok(Shown::Absent {});
    };
    let phase = kind.zip(state).and_then(|(kind, state)| {
        Some(CockpitPhase::PipelineStep {
            kind: serde_json::from_value::<CockpitPipelineStep>(serde_json::Value::String(kind))
                .ok()?,
            state: serde_json::from_value::<CockpitPipelineStepState>(serde_json::Value::String(
                state,
            ))
            .ok()?,
        })
    });
    Ok(phase.map_or_else(|| withheld(Withheld::Invalid), value))
}

fn task_fields(
    tx: &Transaction<'_>,
    header: &CockpitGoalHeader,
    task: Task,
) -> Result<CockpitTaskFields> {
    let run = match header {
        CockpitGoalHeader::Readable { pipeline, .. } => task_run(tx, &task, *pipeline)?,
        CockpitGoalHeader::Unreadable { .. } => TaskRun::Absent,
    };
    let stored_state = task.state;
    let (run_status, phase, worktree, branch, location_source) = match run {
        TaskRun::Scoped {
            id,
            state,
            worktree,
            branch,
        } => (
            RunStatus::Scoped(state),
            pipeline_phase(tx, &id)?,
            worktree,
            branch,
            CockpitLocationSource::PipelineRun,
        ),
        run => (
            if matches!(run, TaskRun::Mismatch) {
                RunStatus::Mismatch
            } else {
                RunStatus::Absent
            },
            optional(task.phase, |name| {
                bounded(name, COCKPIT_PHASE_BYTES, |name| {
                    value(CockpitPhase::Stored { name })
                })
            }),
            optional(task.worktree, path),
            optional(task.branch, branch),
            CockpitLocationSource::TaskRecord,
        ),
    };
    Ok(CockpitTaskFields {
        stored_state,
        status: classified(task_reason(header, stored_state, run_status)),
        phase,
        title: bounded(task.title, COCKPIT_TITLE_BYTES, value),
        issue: task.issue,
        worktree,
        branch,
        location_source,
        updated_at: task.updated_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cockpit::limits::COCKPIT_PAGE_MAXIMUM;
    use crate::state::Store;
    use rusqlite::Connection;
    use serde_json::{Value, json};
    use std::{
        cell::Cell,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering::Relaxed},
        },
    };
    use uuid::Uuid;

    const EPOCH: u64 = 7;
    const VERSION: u64 = 1;
    const LARGE_FACTOR: usize = 64;
    const NOISE_ROWS: i64 = 20_000;
    const PRIVATE: &str = "cockpit-private-fixture-marker";
    const PRIVATE_LIMIT: usize = 439_956_127;

    thread_local! {
        static BODIES: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }

    pub(super) fn count_body(bytes: usize) {
        let (count, total) = BODIES.get();
        BODIES.set((count + 1, total + bytes));
    }

    impl Store {
        pub(crate) fn cockpit_test_fingerprint(&self) -> (u64, u64, u64, Vec<String>) {
            let db = &self.connection;
            let tables = db
                .prepare("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            let mut contents = Vec::new();
            for table in tables {
                let mut query = db
                    .prepare(&format!("SELECT * FROM \"{}\"", table.replace('"', "\"\"")))
                    .unwrap();
                let columns = query.column_count();
                let mut rows = query
                    .query_map([], |row| {
                        (0..columns)
                            .map(|i| row.get_ref(i).map(|v| format!("{v:?}")))
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap();
                rows.sort();
                contents.push(format!("{table} {rows:?}"));
            }
            (
                db.total_changes(),
                db.query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
                    .unwrap(),
                db.query_row(
                    "SELECT epoch FROM runtime_epoch WHERE singleton=1",
                    [],
                    |r| r.get(0),
                )
                .unwrap(),
                contents,
            )
        }
    }

    fn ordered_key(number: u128) -> String {
        Uuid::from_u128(number).to_string()
    }

    fn project(number: u128) -> Project {
        let mut project = Project::new(
            "project".into(),
            format!("/cockpit-fixture/{number}").into(),
            json!(["/cockpit-fixture/common", ["a".repeat(40)]]).to_string(),
            "main".into(),
        );
        project.id = ProjectId(Uuid::from_u128(number));
        project.version = VERSION;
        project
    }

    fn goal(project: ProjectId, number: u128) -> Goal {
        let mut goal = Goal::new(project, "objective".into(), vec![]);
        goal.id = GoalId(Uuid::from_u128(number));
        goal.title = "Goal title".into();
        goal.version = VERSION;
        goal
    }

    fn task(goal: &Goal, number: u128) -> Task {
        let mut task = Task::new(
            goal.project_id,
            goal.id,
            "Task title".into(),
            "worker".into(),
        );
        task.id = TaskId(Uuid::from_u128(number));
        task.version = VERSION;
        task.issue = Some(42);
        task
    }

    fn insert_project(db: &Connection, project: &Project) {
        db.execute(
            "INSERT INTO projects VALUES(?1,?2,?3,?4)",
            params![
                project.id.to_string(),
                project.root.to_str(),
                project.version,
                serde_json::to_string(project).unwrap()
            ],
        )
        .unwrap();
    }

    fn insert_goal(db: &Connection, goal: &Goal) {
        db.execute(
            "INSERT INTO goals VALUES(?1,?2,?3,?4)",
            params![
                goal.id.to_string(),
                goal.project_id.to_string(),
                goal.version,
                serde_json::to_string(goal).unwrap()
            ],
        )
        .unwrap();
    }

    fn insert_task(db: &Connection, task: &Task) {
        db.execute(
            "INSERT INTO tasks VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                task.id.to_string(),
                task.project_id.to_string(),
                task.goal_id.to_string(),
                task.issue,
                task.version,
                serde_json::to_string(task).unwrap()
            ],
        )
        .unwrap();
    }

    fn seed(db: &Connection) -> Goal {
        let project = project(10);
        insert_project(db, &project);
        let goal = goal(project.id, 10);
        insert_goal(db, &goal);
        insert_task(db, &task(&goal, 10));
        goal
    }

    fn read(db: &Connection, scope: Scope, after: Option<&str>, maximum: usize) -> ReadAnswer {
        try_read(db, scope, after, maximum).unwrap()
    }

    fn try_read(
        db: &Connection,
        scope: Scope,
        after: Option<&str>,
        maximum: usize,
    ) -> Result<ReadAnswer> {
        let tx = db.unchecked_transaction()?;
        let after = after.map(|key| CockpitKey::try_from(key.to_owned()).unwrap());
        let answer = match scope {
            Scope::Projects => projects(
                &tx,
                EPOCH,
                after
                    .map(|after| CockpitCursor {
                        epoch: EPOCH,
                        after,
                    })
                    .as_ref(),
                maximum,
            ),
            Scope::Goals(project) => goals(
                &tx,
                EPOCH,
                project,
                after
                    .map(|after| CockpitCursor {
                        epoch: EPOCH,
                        after,
                    })
                    .as_ref(),
                maximum,
            ),
            Scope::Tasks(project, goal) => tasks(
                &tx,
                EPOCH,
                project,
                goal,
                after
                    .map(|after| CockpitTaskCursor {
                        epoch: EPOCH,
                        goal_version: VERSION,
                        after,
                    })
                    .as_ref(),
                maximum,
            ),
        }?;
        tx.commit()?;
        Ok(answer)
    }

    fn page(response: ControlResponse) -> (Vec<String>, u32, Option<String>) {
        assert!(serde_json::to_vec(&response).unwrap().len() <= READ_PAGE_BYTES);
        match response {
            ControlResponse::CockpitProjectPage {
                rows,
                invalid_rows,
                next,
                ..
            } => (
                rows.iter().map(|row| row.id.to_string()).collect(),
                invalid_rows,
                next.map(|next| next.after.as_str().to_owned()),
            ),
            ControlResponse::CockpitGoalPage {
                rows,
                invalid_rows,
                next,
                ..
            } => (
                rows.iter().map(|row| row.id.to_string()).collect(),
                invalid_rows,
                next.map(|next| next.after.as_str().to_owned()),
            ),
            ControlResponse::CockpitTaskPage {
                rows,
                invalid_rows,
                next,
                ..
            } => (
                rows.iter().map(|row| row.id.to_string()).collect(),
                invalid_rows,
                next.map(|next| next.after.as_str().to_owned()),
            ),
            response => panic!("unexpected page {response:?}"),
        }
    }

    fn table(scope: Scope) -> &'static str {
        match scope {
            Scope::Projects => "projects",
            Scope::Goals(_) => "goals",
            Scope::Tasks(_, _) => "tasks",
        }
    }

    fn invalid(db: &Connection, scope: Scope, key: &str, version: &dyn ToSql) {
        match scope {
            Scope::Projects => db.execute(
                "INSERT INTO projects VALUES(?1,?2,?3,'{}')",
                params![key, format!("/invalid/{key}"), version],
            ),
            Scope::Goals(project) => db.execute(
                "INSERT INTO goals VALUES(?1,?2,?3,'{}')",
                params![key, project.to_string(), version],
            ),
            Scope::Tasks(project, goal) => db.execute(
                "INSERT INTO tasks VALUES(?1,?2,?3,NULL,?4,'{}')",
                params![key, project.to_string(), goal.to_string(), version],
            ),
        }
        .unwrap();
    }

    fn chain(db: &Connection, scope: Scope, maximum: usize, limit: usize) -> (Vec<String>, u32) {
        let mut ids = Vec::new();
        let mut invalid = 0;
        let mut after = None;
        for _ in 0..limit {
            let (rows, invalid_rows, next) =
                page(read(db, scope, after.as_deref(), maximum).unwrap());
            assert!(next.is_none() || next != after);
            ids.extend(rows);
            invalid += invalid_rows;
            if next.is_none() {
                return (ids, invalid);
            }
            after = next;
        }
        panic!("chain failed to terminate");
    }

    // T-A-PAGE mutations: use id > '' on page one, >= on continuation,
    // count lookahead, advance to the last scanned key, or stop at an invalid row.
    #[test]
    fn t_a_page_raw_order_and_single_candidate_pages() {
        let store = Store::memory().unwrap();
        let db = &store.connection;
        let g = seed(db);
        insert_project(db, &project(20));
        insert_goal(db, &goal(g.project_id, 20));
        insert_task(db, &task(&g, 20));
        for scope in [
            Scope::Projects,
            Scope::Goals(g.project_id),
            Scope::Tasks(g.project_id, g.id),
        ] {
            invalid(db, scope, "", &1i64);
            invalid(db, scope, &ordered_key(1), &"x");
            assert_eq!(
                page(read(db, scope, None, 1).unwrap()),
                (vec![], 1, Some(String::new()))
            );
            assert_eq!(
                page(read(db, scope, Some(""), 1).unwrap()),
                (vec![], 1, Some(ordered_key(1)))
            );
            assert_eq!(
                page(read(db, scope, Some(&ordered_key(1)), 1).unwrap()),
                (vec![ordered_key(10)], 0, Some(ordered_key(10)))
            );
            assert_eq!(
                page(read(db, scope, Some(&ordered_key(10)), 1).unwrap()),
                (vec![ordered_key(20)], 0, None)
            );
            invalid(db, scope, &ordered_key(11), &1.5f64);
            invalid(db, scope, &ordered_key(0xab).to_uppercase(), &1i64);
            invalid(db, scope, "non-UUID", &1i64);
            invalid(db, scope, &"z".repeat(COCKPIT_KEY_BYTES), &1i64);
            for maximum in [1, 7, COCKPIT_PAGE_MAXIMUM] {
                assert_eq!(
                    chain(db, scope, maximum, 8),
                    (vec![ordered_key(10), ordered_key(20)], 6)
                );
            }
        }
        let mut removed = project(15);
        removed.state = ProjectState::Removed;
        for number in 15..20 {
            removed.id = ProjectId(Uuid::from_u128(number));
            removed.root = format!("/removed/{number}").into();
            insert_project(db, &removed);
        }
        assert_eq!(
            chain(db, Scope::Projects, 1, 14),
            (vec![ordered_key(10), ordered_key(20)], 6)
        );
        invalid(
            db,
            Scope::Tasks(g.project_id, g.id),
            &"z".repeat(COCKPIT_KEY_BYTES + 1),
            &1i64,
        );
        assert!(matches!(
            read(db, Scope::Tasks(g.project_id, g.id), None, 1),
            Err(UnavailableReason::ReadKeyUnrepresentable)
        ));
        assert!(read(db, Scope::Goals(g.project_id), None, 1).is_ok());
        invalid(
            db,
            Scope::Goals(g.project_id),
            &"z".repeat(COCKPIT_KEY_BYTES + 1),
            &1i64,
        );
        assert!(matches!(
            read(db, Scope::Goals(g.project_id), None, COCKPIT_PAGE_MAXIMUM),
            Err(UnavailableReason::ReadKeyUnrepresentable)
        ));
        assert!(read(db, Scope::Goals(ProjectId(Uuid::from_u128(20))), None, 1).is_ok());
    }

    fn escape_path(tag: &str) -> PathBuf {
        format!(
            "/{tag}{}",
            "\u{1}".repeat(COCKPIT_PATH_BYTES - 1 - tag.len())
        )
        .into()
    }

    // T-A-PAGE mutation: drop the final candidate without lookahead or resume past an unfit candidate.
    #[test]
    fn t_a_page_final_candidate_and_byte_cuts() {
        let store = Store::memory().unwrap();
        let db = &store.connection;
        let mut number = 1;
        loop {
            let mut p = project(number);
            p.root = escape_path(&number.to_string());
            p.worktree_root = escape_path("");
            // Two escaped paths are sufficient to exceed a page with a
            // small number of rows while keeping each stored body admissible.
            insert_project(db, &p);
            let (ids, invalid, next) =
                page(read(db, Scope::Projects, None, COCKPIT_PAGE_MAXIMUM).unwrap());
            assert_eq!(invalid, 0);
            if next.is_some() {
                assert_eq!(ids.len() as u128 + 1, number);
                assert_eq!(next.as_deref(), Some(ordered_key(number - 1).as_str()));
                assert_eq!(
                    page(read(db, Scope::Projects, next.as_deref(), COCKPIT_PAGE_MAXIMUM).unwrap()),
                    (vec![ordered_key(number)], 0, None)
                );
                for maximum in [1, 7, COCKPIT_PAGE_MAXIMUM] {
                    assert_eq!(
                        chain(db, Scope::Projects, maximum, COCKPIT_PAGE_MAXIMUM).0,
                        (1..=number).map(ordered_key).collect::<Vec<_>>()
                    );
                }
                break;
            }
            assert_eq!(ids.last(), Some(&ordered_key(number)));
            number += 1;
            assert!(number <= COCKPIT_PAGE_MAXIMUM as u128);
        }

        let parent = ProjectId(Uuid::from_u128(1));
        for number in 1..=3 {
            let mut g = goal(parent, number);
            g.objective = "g".repeat(COCKPIT_PAGE_DECODE_BYTES / 2);
            insert_goal(db, &g);
        }
        let (ids, _, next) =
            page(read(db, Scope::Goals(parent), None, COCKPIT_PAGE_MAXIMUM).unwrap());
        assert_eq!(ids, [ordered_key(1)]);
        assert_eq!(next, Some(ordered_key(1)));
        assert_eq!(
            chain(db, Scope::Goals(parent), COCKPIT_PAGE_MAXIMUM, 4).0,
            (1..=3).map(ordered_key).collect::<Vec<_>>()
        );

        let task_goal = goal(parent, 4);
        insert_goal(db, &task_goal);
        let task_scope = Scope::Tasks(parent, task_goal.id);
        let mut number = 1;
        loop {
            let mut task = task(&task_goal, number);
            task.worktree = Some(escape_path(&number.to_string()));
            task.title = "\u{1}".repeat(COCKPIT_TITLE_BYTES);
            insert_task(db, &task);
            let (ids, invalid, next) =
                page(read(db, task_scope, None, COCKPIT_PAGE_MAXIMUM).unwrap());
            assert_eq!(invalid, 0);
            if next.is_some() {
                assert_eq!(ids.len() as u128 + 1, number);
                assert_eq!(next, Some(ordered_key(number - 1)));
                assert_eq!(
                    page(read(db, task_scope, next.as_deref(), COCKPIT_PAGE_MAXIMUM).unwrap()),
                    (vec![ordered_key(number)], 0, None)
                );
                break;
            }
            assert_eq!(ids.last(), Some(&ordered_key(number)));
            number += 1;
            assert!(number <= COCKPIT_PAGE_MAXIMUM as u128);
        }
    }

    // T-A-SCOPE mutation: omit the Goal version, epoch, or in-scope key check.
    #[test]
    fn t_a_scope_refuses_stale_and_foreign_cursor() {
        let store = Store::memory().unwrap();
        let db = &store.connection;
        let g = seed(db);
        let foreign = project(20);
        insert_project(db, &foreign);
        let other = goal(foreign.id, 20);
        insert_goal(db, &other);
        insert_task(db, &task(&other, 20));
        let changes = db.total_changes();
        let tx = db.unchecked_transaction().unwrap();
        let key = CockpitKey::try_from(ordered_key(10)).unwrap();
        let stale_epoch = CockpitCursor {
            epoch: EPOCH + 1,
            after: key.clone(),
        };
        assert!(matches!(
            projects(&tx, EPOCH, Some(&stale_epoch), 1).unwrap(),
            Err(UnavailableReason::ReadScopeChanged)
        ));
        assert!(matches!(
            goals(&tx, EPOCH, g.project_id, Some(&stale_epoch), 1).unwrap(),
            Err(UnavailableReason::ReadScopeChanged)
        ));
        let stale_goal = CockpitTaskCursor {
            epoch: EPOCH,
            goal_version: VERSION + 1,
            after: key,
        };
        assert!(matches!(
            tasks(&tx, EPOCH, g.project_id, g.id, Some(&stale_goal), 1).unwrap(),
            Err(UnavailableReason::ReadScopeChanged)
        ));
        assert!(tasks(&tx, EPOCH, foreign.id, g.id, None, 1).is_err());
        tx.commit().unwrap();
        for key in [ordered_key(20), "unknown key".into()] {
            assert!(matches!(
                read(db, Scope::Goals(g.project_id), Some(&key), 1),
                Err(UnavailableReason::ReadCursorInvalid)
            ));
            assert!(matches!(
                read(db, Scope::Tasks(g.project_id, g.id), Some(&key), 1),
                Err(UnavailableReason::ReadCursorInvalid)
            ));
        }
        assert_eq!(db.total_changes(), changes);
    }

    fn project_bodies(response: ControlResponse) -> Vec<Shown<CockpitProjectFields>> {
        let ControlResponse::CockpitProjectPage { rows, .. } = response else {
            panic!("expected Project page");
        };
        rows.into_iter().map(|row| row.body).collect()
    }

    fn task_bodies(response: ControlResponse) -> Vec<Shown<CockpitTaskFields>> {
        let ControlResponse::CockpitTaskPage { rows, .. } = response else {
            panic!("expected Task page");
        };
        rows.into_iter().map(|row| row.body).collect()
    }

    fn replace_body(db: &Connection, scope: Scope, key: &str, body: &str) {
        db.execute(
            &format!("UPDATE {} SET body=?1 WHERE id=?2", table(scope)),
            params![body, key],
        )
        .unwrap();
    }

    // T-A-BOUND mutations: remove a field/body cap or skip Project root equality.
    #[test]
    fn t_a_bound_body_fields_identity_and_worst_case_wire_bytes() {
        let store = Store::memory().unwrap();
        let db = &store.connection;
        let mut p = project(1);
        p.root = escape_path("root");
        p.worktree_root = escape_path("worktree");
        p.name = "\u{1}".repeat(COCKPIT_NAME_BYTES);
        p.base_branch = "x".repeat(COCKPIT_BRANCH_BYTES);
        let roots = (0..COCKPIT_ROOT_COMMITS)
            .map(|i| format!("{i:064x}"))
            .collect::<Vec<_>>();
        p.repository_identity = json!([escape_path("git"), roots]).to_string();
        // The on-disk identity is JSON nested in JSON. Use a direct DTO
        // below for its largest projected representation.
        let repo = std::mem::replace(
            &mut p.repository_identity,
            json!(["/synthetic/git", roots]).to_string(),
        );
        insert_project(db, &p);
        let projects_scope = Scope::Projects;
        let shown = |db| project_bodies(read(db, projects_scope, None, 1).unwrap()).remove(0);
        let Shown::Value { value: mut fields } = shown(db) else {
            panic!("bounded Project");
        };
        assert!(matches!(fields.name, Shown::Value { .. }));
        assert!(matches!(fields.root, Shown::Value { .. }));
        assert!(matches!(fields.worktree_root, Shown::Value { .. }));
        fields.repository = repository(&repo);
        assert!(matches!(fields.repository, Shown::Value { .. }));
        let page = ControlResponse::CockpitProjectPage {
            epoch: u64::MAX,
            rows: vec![CockpitProjectRow {
                id: p.id,
                version: u64::MAX,
                body: value(fields),
            }],
            invalid_rows: u32::MAX,
            next: Some(CockpitCursor {
                epoch: u64::MAX,
                after: CockpitKey::try_from("\u{1}".repeat(COCKPIT_KEY_BYTES)).unwrap(),
            }),
        };
        assert!(serde_json::to_vec(&page).unwrap().len() <= READ_PAGE_BYTES);

        let valid_root = p.root.clone();
        let g = goal(p.id, 1);
        insert_goal(db, &g);
        let mut t = task(&g, 1);
        t.title = "\u{1}".repeat(COCKPIT_TITLE_BYTES);
        t.phase = Some("\u{1}".repeat(COCKPIT_PHASE_BYTES));
        t.worktree = Some(escape_path("task"));
        t.branch = Some("x".repeat(COCKPIT_BRANCH_BYTES));
        insert_task(db, &t);
        let task_scope = Scope::Tasks(p.id, g.id);
        let response = read(db, task_scope, None, 1).unwrap();
        assert!(serde_json::to_vec(&response).unwrap().len() <= READ_PAGE_BYTES);
        let Shown::Value { value: fields } = task_bodies(response).remove(0) else {
            panic!("bounded Task");
        };
        assert!(matches!(fields.title, Shown::Value { .. }));
        assert!(matches!(fields.phase, Shown::Value { .. }));
        assert!(matches!(fields.worktree, Shown::Value { .. }));
        assert!(matches!(fields.branch, Shown::Value { .. }));
        let task_key = t.id.to_string();
        t.title = "T".repeat(COCKPIT_TASK_BODY_BYTES / 2);
        replace_body(
            db,
            task_scope,
            &task_key,
            &serde_json::to_string(&t).unwrap(),
        );
        let response = read(db, task_scope, None, 1).unwrap();
        assert!(serde_json::to_vec(&response).unwrap().len() <= READ_PAGE_BYTES);
        let Shown::Value { value: fields } = task_bodies(response).remove(0) else {
            panic!("Task with long title");
        };
        assert_eq!(fields.title, withheld(Withheld::TooLarge));
        assert_eq!(fields.issue, t.issue);
        t.issue = None;
        replace_body(
            db,
            task_scope,
            &task_key,
            &serde_json::to_string(&t).unwrap(),
        );
        assert_eq!(
            task_bodies(read(db, task_scope, None, 1).unwrap()),
            [withheld(Withheld::Invalid)]
        );

        let project_key = p.id.to_string();
        p.root = "/stored-in-body-only".into();
        replace_body(
            db,
            projects_scope,
            &project_key,
            &serde_json::to_string(&p).unwrap(),
        );
        assert_eq!(shown(db), withheld(Withheld::Invalid));
        p.root = valid_root;
        p.name.push('x');
        p.base_branch = "bad\u{7f}".into();
        p.worktree_root = "relative/worktree".into();
        for identity in [
            "invalid JSON".to_string(),
            json!(["relative/common", ["a".repeat(40)]]).to_string(),
            json!(["/common", Vec::<String>::new()]).to_string(),
            json!(["/common", ["b".repeat(40), "a".repeat(40)]]).to_string(),
            json!(["/common", vec!["a".repeat(40); COCKPIT_ROOT_COMMITS + 1]]).to_string(),
            json!(["/common", ["g".repeat(40)]]).to_string(),
        ] {
            p.repository_identity = identity;
            replace_body(
                db,
                projects_scope,
                &project_key,
                &serde_json::to_string(&p).unwrap(),
            );
            let Shown::Value { value: fields } = shown(db) else {
                panic!("individual fields");
            };
            assert_eq!(fields.repository, withheld(Withheld::Invalid));
            assert_eq!(fields.name, withheld(Withheld::TooLarge));
            assert_eq!(fields.base_branch, withheld(Withheld::Invalid));
            assert_eq!(fields.worktree_root, withheld(Withheld::Invalid));
            assert!(matches!(fields.root, Shown::Value { .. }));
        }

        insert_project(db, &project(2));
        let body = json!("x".repeat(COCKPIT_PROJECT_BODY_BYTES)).to_string();
        replace_body(db, projects_scope, &project_key, &body);
        assert_eq!(shown(db), withheld(Withheld::TooLarge));
        assert_eq!(
            chain(db, projects_scope, 1, 3).0,
            [ordered_key(1), ordered_key(2)]
        );
    }

    // T-A-TYPES mutation: extract JSON id/version through SQLite instead of typed serde.
    #[test]
    fn t_a_types_duplicate_id_boolean_version_and_oversized_removed() {
        let store = Store::memory().unwrap();
        let db = &store.connection;
        let g = seed(db);
        let task_scope = Scope::Tasks(g.project_id, g.id);
        let t = task(&g, 10);
        let mut body = serde_json::to_value(&t).unwrap();
        body["version"] = true.into();
        let duplicate = format!(
            "{{\"id\":\"{}\",{}",
            t.id,
            &serde_json::to_string(&t).unwrap()[1..]
        );
        for body in [body.to_string(), duplicate] {
            replace_body(db, task_scope, &t.id.to_string(), &body);
            assert_eq!(
                task_bodies(read(db, task_scope, None, 1).unwrap()),
                [withheld(Withheld::Invalid)]
            );
        }
        let mut p = project(10);
        p.state = ProjectState::Removed;
        replace_body(
            db,
            Scope::Projects,
            &p.id.to_string(),
            &serde_json::to_string(&p).unwrap(),
        );
        assert!(project_bodies(read(db, Scope::Projects, None, 1).unwrap()).is_empty());
        p.environment_refs = vec!["e".repeat(COCKPIT_PROJECT_BODY_BYTES)];
        replace_body(
            db,
            Scope::Projects,
            &p.id.to_string(),
            &serde_json::to_string(&p).unwrap(),
        );
        assert_eq!(
            project_bodies(read(db, Scope::Projects, None, 1).unwrap()),
            [withheld(Withheld::TooLarge)]
        );
    }

    // T-A-STATE mutations: Created => active, held outranks GoalWaitingHuman,
    // match a run across scopes, or omit the accepted/running condition.
    #[test]
    fn t_a_state_precedence_and_exhaustive_stored_states() {
        use CockpitStateReason as R;
        use CockpitStatus as S;
        let goal_cases = [
            (GoalState::Created, R::GoalNotRunning, R::GoalNotAccepted),
            (GoalState::Analyzing, R::GoalRunning, R::GoalNotAccepted),
            (GoalState::Running, R::GoalRunning, R::GoalNotAccepted),
            (
                GoalState::WaitingHuman,
                R::GoalWaitingHuman,
                R::GoalWaitingHuman,
            ),
            (GoalState::Paused, R::GoalPaused, R::GoalPaused),
            (GoalState::Blocked, R::GoalBlocked, R::GoalNotAccepted),
            (GoalState::Completed, R::GoalCompleted, R::GoalCompleted),
            (GoalState::Cancelled, R::GoalCancelled, R::GoalCancelled),
            (GoalState::Failed, R::GoalFailed, R::GoalFailed),
        ];
        let states = [
            RunState::Running,
            RunState::Held,
            RunState::Completed,
            RunState::Abandoned,
            RunState::Invalid,
        ];
        let runs = [
            RunStatus::Absent,
            RunStatus::Mismatch,
            RunStatus::Scoped(RunState::Running),
            RunStatus::Scoped(RunState::Held),
            RunStatus::Scoped(RunState::Completed),
            RunStatus::Scoped(RunState::Abandoned),
        ];
        for (state, accepted_reason, proposed_reason) in goal_cases {
            for accepted in [false, true] {
                for pipeline in [false, true] {
                    for run in runs {
                        let scope = match run {
                            RunStatus::Scoped(_) if !pipeline => RunStatus::Mismatch,
                            other => other,
                        };
                        let reason = if state == GoalState::WaitingHuman {
                            R::GoalWaitingHuman
                        } else if matches!(scope, RunStatus::Mismatch) {
                            R::PipelineRunMismatch
                        } else if matches!(scope, RunStatus::Scoped(RunState::Held)) {
                            R::PipelineHeld
                        } else if accepted {
                            accepted_reason
                        } else {
                            proposed_reason
                        };
                        assert_eq!(goal_reason(state, accepted, scope), reason);
                    }
                }
            }
        }
        let task_cases = [
            (TaskState::Created, R::TaskStateNotClassified, false),
            (TaskState::Consulting, R::TaskWorking, false),
            (TaskState::Planning, R::TaskWorking, false),
            (TaskState::Implementing, R::TaskWorking, false),
            (TaskState::Testing, R::TaskWorking, false),
            (TaskState::Reviewing, R::TaskWorking, false),
            (TaskState::Fixing, R::TaskWorking, false),
            (TaskState::WaitingApproval, R::TaskWaitingApproval, true),
            (TaskState::WaitingHuman, R::TaskWaitingHuman, true),
            (TaskState::WaitingReview, R::TaskStateNotClassified, false),
            (TaskState::WaitingQuota, R::TaskStateNotClassified, false),
            (TaskState::WaitingCapacity, R::TaskStateNotClassified, false),
            (TaskState::WaitingResource, R::TaskStateNotClassified, false),
            (TaskState::ReadyForPr, R::TaskStateNotClassified, false),
            (TaskState::PrCreated, R::TaskStateNotClassified, false),
            (TaskState::Merged, R::TaskMerged, true),
            (TaskState::Failed, R::TaskFailed, true),
            (TaskState::Completed, R::TaskCompleted, true),
            (TaskState::Cancelled, R::TaskCancelled, true),
        ];
        for (stored, running_reason, independent) in task_cases {
            let unreadable = CockpitGoalHeader::Unreadable {
                reason: Withheld::Invalid,
            };
            for run in runs {
                assert_eq!(task_reason(&unreadable, stored, run), R::GoalUnreadable);
            }
            for (state, _, _) in goal_cases {
                let running = [GoalState::Analyzing, GoalState::Running].contains(&state);
                for accepted in [false, true] {
                    let header = CockpitGoalHeader::Readable {
                        state,
                        accepted,
                        pipeline: true,
                        status: classified(R::GoalRunning),
                    };
                    let absent = if independent {
                        running_reason
                    } else if !accepted {
                        R::GoalNotAccepted
                    } else if !running {
                        R::GoalNotRunning
                    } else {
                        running_reason
                    };
                    assert_eq!(task_reason(&header, stored, RunStatus::Absent), absent);
                    assert_eq!(
                        task_reason(&header, stored, RunStatus::Mismatch),
                        R::PipelineRunMismatch
                    );
                    for (run, reason) in states.into_iter().zip([
                        if !accepted {
                            R::GoalNotAccepted
                        } else if !running {
                            R::GoalNotRunning
                        } else {
                            R::PipelineRunning
                        },
                        R::PipelineHeld,
                        R::PipelineCompleted,
                        R::PipelineAbandoned,
                        R::PipelineRunMismatch,
                    ]) {
                        assert_eq!(task_reason(&header, stored, RunStatus::Scoped(run)), reason);
                    }
                }
            }
        }
        for (status, reasons) in [
            (
                S::WaitingForHuman,
                &[
                    R::GoalWaitingHuman,
                    R::TaskWaitingHuman,
                    R::TaskWaitingApproval,
                    R::PipelineHeld,
                ][..],
            ),
            (
                S::Active,
                &[R::GoalRunning, R::TaskWorking, R::PipelineRunning],
            ),
            (
                S::Stopped,
                &[
                    R::GoalCompleted,
                    R::GoalCancelled,
                    R::GoalPaused,
                    R::TaskCompleted,
                    R::TaskCancelled,
                    R::TaskMerged,
                    R::PipelineCompleted,
                    R::PipelineAbandoned,
                ],
            ),
            (S::Failed, &[R::GoalFailed, R::TaskFailed]),
            (
                S::Unknown,
                &[
                    R::GoalUnreadable,
                    R::GoalNotAccepted,
                    R::GoalNotRunning,
                    R::GoalBlocked,
                    R::TaskStateNotClassified,
                    R::PipelineRunMismatch,
                ],
            ),
        ] {
            for &reason in reasons {
                assert_eq!(classified(reason), CockpitState { status, reason });
            }
        }
    }

    fn key_paths(value: &Value, path: &str, seen: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    let child = format!("{path}/{key}");
                    seen.insert(child.clone());
                    key_paths(value, &child, seen);
                }
            }
            Value::Array(values) => {
                for value in values {
                    key_paths(value, path, seen);
                }
            }
            _ => {}
        }
    }

    fn model_pipeline(db: &Connection, goal: &Goal, epoch: u64) {
        let digest = format!("{:064x}", goal.project_id.0.as_u128());
        db.execute(
            "INSERT OR IGNORE INTO verification_profiles VALUES(?1,?2,'{}')",
            params![goal.project_id.to_string(), digest],
        )
        .unwrap();
        db.execute(
            "INSERT INTO goal_execution_profiles VALUES(?1,?2,'cli_pipeline',?3,?3,?3,?4,'{}')",
            params![
                goal.id.to_string(),
                goal.project_id.to_string(),
                digest,
                epoch
            ],
        )
        .unwrap();
    }

    fn model_run(db: &Connection, g: &Goal, epoch: u64, task: &str, worktree: &str, branch: &str) {
        let run = format!("fixture-run-{task}");
        db.execute(
            "INSERT INTO pipeline_runs VALUES(?1,'task',?2,?3,?4,?5,1,'running',0,?6,?6,?7,?8,
              json_object('id',?1,'version',1,'state','running','epoch',?5,'private',?9))",
            params![
                run,
                task,
                g.id.to_string(),
                g.project_id.to_string(),
                epoch,
                "a".repeat(40),
                worktree,
                branch,
                PRIVATE
            ],
        )
        .unwrap();
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Work {
        steps: usize,
        bodies: usize,
        bytes: usize,
    }

    /// VM steps may differ by a small constant when distinct keys sit at
    /// different B-tree positions; content reads must not differ at all.
    const STEP_SLACK: usize = 8;

    fn assert_same_work(actual: &Work, baseline: &Work) {
        assert_eq!(
            (actual.bodies, actual.bytes),
            (baseline.bodies, baseline.bytes),
            "content reads changed with value size"
        );
        assert!(
            actual.steps.abs_diff(baseline.steps) <= STEP_SLACK,
            "VM steps grew with value size: {actual:?} vs {baseline:?}"
        );
    }

    fn measure(db: &Connection, read: impl FnOnce() -> ReadAnswer) -> (ReadAnswer, Work) {
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&steps);
        BODIES.set((0, 0));
        db.progress_handler(
            1,
            Some(move || {
                counter.fetch_add(1, Relaxed);
                false
            }),
        );
        let response = read();
        db.progress_handler(0, None::<fn() -> bool>);
        let (bodies, bytes) = BODIES.get();
        (
            response,
            Work {
                steps: steps.load(Relaxed),
                bodies,
                bytes,
            },
        )
    }

    fn encoded(answer: ReadAnswer) -> Vec<u8> {
        serde_json::to_vec(&answer.unwrap()).unwrap()
    }

    // T-A-WORK / T-A-STATE mutations: drop a scope seek, move the inventory
    // limit outside the aggregate, or read Workflow, wait, or scheduler facts.
    #[test]
    fn t_a_work_scoped_index_progress_and_decode_counts() {
        let mut store = Store::memory().unwrap();
        let (_, epoch) = store.begin_execution_epoch().unwrap();
        let db = &store.connection;
        let g = seed(db);
        let other = project(20);
        insert_project(db, &other);
        let foreign = goal(other.id, 20);
        insert_goal(db, &foreign);
        let foreign_task = task(&foreign, 20);
        insert_task(db, &foreign_task);
        model_pipeline(db, &g, epoch);
        let scope = Scope::Tasks(g.project_id, g.id);
        let goals_scope = Scope::Goals(g.project_id);
        let task_key = ordered_key(10);
        let before_task = encoded(read(db, scope, None, 1));
        model_run(
            db,
            &g,
            epoch,
            "missing-task",
            "/fixture-missing",
            "fixture-missing",
        );
        model_run(
            db,
            &g,
            epoch,
            &foreign_task.id.to_string(),
            "/fixture-foreign",
            "fixture-foreign",
        );
        let (stray_runs, before_task_work) = measure(db, || read(db, scope, None, 1));
        assert_eq!(encoded(stray_runs), before_task);
        let (before_goal, before_goal_work) = measure(db, || read(db, goals_scope, None, 1));
        let before_project = encoded(read(db, Scope::Projects, None, 1));

        let tx = db.unchecked_transaction().unwrap();
        tx.execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<?2)
             INSERT INTO goals SELECT printf('foreign-goal-%08d',x),?1,1,'{}' FROM n",
            params![other.id.to_string(), NOISE_ROWS],
        )
        .unwrap();
        tx.execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<?3)
             INSERT INTO tasks SELECT printf('foreign-task-%08d',x),?1,?2,NULL,1,'{}' FROM n",
            params![other.id.to_string(), foreign.id.to_string(), NOISE_ROWS],
        )
        .unwrap();
        tx.execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<?4)
             INSERT INTO audit(project_id,goal_id,task_id,kind,at,data)
             SELECT ?1,?2,?3,'workflow.wait',x,json_object('marker',?5) FROM n",
            params![
                g.project_id.to_string(),
                g.id.to_string(),
                task_key,
                NOISE_ROWS,
                PRIVATE
            ],
        )
        .unwrap();
        tx.execute(
            "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<?3)
             INSERT INTO pipeline_runs
             SELECT printf('run-%08d',x),'task',printf('missing-task-%08d',x),?2,?1,?4,1,'running',0,?5,?5,
                    printf('/foreign-worktree-%08d',x),printf('foreign-branch-%08d',x),
                    json_object('id',printf('run-%08d',x),'version',1,'state','running','epoch',?4)
             FROM n",
            params![other.id.to_string(), foreign.id.to_string(), NOISE_ROWS, epoch, "a".repeat(40)],
        ).unwrap();
        tx.execute(
            "INSERT INTO records VALUES('workflow-fixture','workflow',?1,?2,?3,1,?4),
              ('session-fixture','session',?1,?2,?3,1,json_object('native_ref',?5))",
            params![
                g.project_id.to_string(),
                g.id.to_string(),
                task_key,
                json!({"private":PRIVATE, "body":"w".repeat(2 * COCKPIT_TASK_BODY_BYTES)})
                    .to_string(),
                PRIVATE
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO scheduler_tasks VALUES(?1,?2,?3,1,?4,0)",
            params![
                task_key,
                g.id.to_string(),
                g.project_id.to_string(),
                PRIVATE
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO quota_pools(provider,account_key) VALUES('codex',?1)",
            [PRIVATE],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO quota_windows VALUES('codex',?1,'bucket',0,json_object('marker',?1))",
            [PRIVATE],
        )
        .unwrap();
        tx.commit().unwrap();

        deny_reads_outside_readers(db);
        let (after_task, after_task_work) = measure(db, || read(db, scope, None, 1));
        let (after_goal, after_goal_work) = measure(db, || read(db, goals_scope, None, 1));
        assert_eq!(encoded(after_task), before_task);
        assert_eq!(encoded(after_goal), encoded(before_goal));
        assert_eq!(encoded(read(db, Scope::Projects, None, 1)), before_project);
        allow_all_reads(db);
        assert_eq!(after_task_work, before_task_work);
        assert_eq!(after_goal_work, before_goal_work);
        assert_eq!(after_task_work.bodies, 2);
        assert!(after_task_work.bytes <= COCKPIT_GOAL_BODY_BYTES + COCKPIT_PAGE_DECODE_BYTES);
        assert_eq!(after_goal_work.bodies, 1);
        assert!(after_goal_work.bytes <= COCKPIT_PAGE_DECODE_BYTES);

        let insert_inventory = |start, end| {
            db.execute(
                "WITH RECURSIVE n(x) AS (SELECT ?3 UNION ALL SELECT x+1 FROM n WHERE x<?4)
                 INSERT INTO tasks SELECT printf('inventory-%08d',x),?1,?2,NULL,1,'{}' FROM n",
                params![g.project_id.to_string(), g.id.to_string(), start, end],
            )
            .unwrap();
        };
        insert_inventory(1, COCKPIT_GOAL_TASKS as i64);
        let (answer, first) = measure(db, || read(db, scope, None, 1));
        assert!(matches!(
            answer,
            Err(UnavailableReason::ReadProjectionTooLarge)
        ));
        insert_inventory(
            COCKPIT_GOAL_TASKS as i64 + 1,
            2 * COCKPIT_GOAL_TASKS as i64 - 1,
        );
        let (answer, second) = measure(db, || read(db, scope, None, 1));
        assert!(matches!(
            answer,
            Err(UnavailableReason::ReadProjectionTooLarge)
        ));
        assert_eq!(first, second);
        assert_eq!(second.bodies, 0);
    }

    fn insert_step(db: &Connection, run: &str, (seq, attempt): (u32, u32), kind: &str, epoch: u64) {
        db.execute(
            "INSERT INTO pipeline_steps VALUES(?1,?2,?3,?4,?5,?6,0,'planned',1,NULL,NULL,NULL,?7,?8,
                NULL,NULL,json_object('version',1,'state','planned','epoch',?6))",
            params![
                run,
                seq,
                attempt,
                kind,
                (kind == "implement").then_some("codex"),
                epoch,
                "a".repeat(40),
                "b".repeat(64)
            ],
        )
        .unwrap();
    }

    fn move_step(db: &Connection, run: &str, (seq, attempt): (u32, u32), state: &str) {
        db.execute(
            "UPDATE pipeline_steps SET state=?4, version=version+1,
                body=json_object('version',version+1,'state',?4,'epoch',owner_epoch)
             WHERE run_id=?1 AND seq=?2 AND attempt=?3",
            params![run, seq, attempt, state],
        )
        .unwrap();
    }

    // T-A-STATE mutations: treat a run keyed by the Task as scope-equal,
    // drop the Project comparison (a run of this Goal under another Project),
    // drop the Goal comparison (a run of another Goal of this Project), or
    // use a run for a native Goal. Each case checks status, phase and
    // location, for the Task run and for the Goal run.
    #[test]
    fn t_a_state_run_scope_checked_at_the_store() {
        let other_project = ProjectId(Uuid::from_u128(20));
        let other_goal = GoalId(Uuid::from_u128(20));
        for (pipeline, project_matches, goal_matches) in [
            (false, true, true),
            (true, true, false),
            (true, false, true),
            (true, true, true),
        ] {
            let mut store = Store::memory().unwrap();
            let (_, epoch) = store.begin_execution_epoch().unwrap();
            let db = &store.connection;
            let g = seed(db);
            if pipeline {
                model_pipeline(db, &g, epoch);
            }
            // A run outside the scope exists only through direct writes.
            db.pragma_update(None, "foreign_keys", false).unwrap();
            let run_goal = if goal_matches { g.id } else { other_goal };
            let run_project = if project_matches {
                g.project_id
            } else {
                other_project
            };
            let (run_goal, run_project) = (run_goal.to_string(), run_project.to_string());
            let run_scope = (run_goal.as_str(), run_project.as_str());
            let task_key = ordered_key(10);
            insert_run(
                db,
                "task-run",
                Some(task_key.as_str()),
                run_scope,
                epoch,
                Some(("/run/path", "run/path")),
            );
            insert_step(db, "task-run", (1, 1), "prepare", epoch);
            insert_run(db, "goal-run", None, run_scope, epoch, None);
            let scoped = pipeline && project_matches && goal_matches;

            let scope = Scope::Tasks(g.project_id, g.id);
            let response = read(db, scope, None, 1).unwrap();
            let ControlResponse::CockpitTaskPage { header, .. } = &response else {
                panic!("Task page");
            };
            let CockpitGoalHeader::Readable { status, .. } = *header else {
                panic!("readable Goal header");
            };
            let Shown::Value { value: fields } = task_bodies(response).remove(0) else {
                panic!("readable task");
            };
            // The Goal run is found by `goal_id` (`pipeline_run_per_goal`),
            // so a run of another Goal is no run of this Goal: its header
            // has no run and reaches "not accepted" (§5.7 Goal row 7).
            let reason = |no_mismatch: bool| {
                if no_mismatch {
                    CockpitStateReason::GoalNotAccepted
                } else {
                    CockpitStateReason::PipelineRunMismatch
                }
            };
            let (task_reason, goal_reason) = (reason(scoped), reason(scoped || !goal_matches));
            assert_eq!(fields.status.reason, task_reason);
            assert_eq!(status.reason, goal_reason);
            let goal_page =
                serde_json::to_value(read(db, Scope::Goals(g.project_id), None, 1).unwrap())
                    .unwrap();
            assert_eq!(
                goal_page["rows"][0]["body"]["value"]["status"],
                serde_json::to_value(status).unwrap()
            );
            if scoped {
                assert_eq!(fields.location_source, CockpitLocationSource::PipelineRun);
                assert_eq!(
                    fields.phase,
                    value(CockpitPhase::PipelineStep {
                        kind: CockpitPipelineStep::Prepare,
                        state: CockpitPipelineStepState::Planned,
                    })
                );
                assert_eq!(fields.worktree, value(PathBuf::from("/run/path")));
            } else {
                assert_eq!(fields.location_source, CockpitLocationSource::TaskRecord);
                assert_eq!(fields.phase, Shown::Absent {});
                assert_eq!(fields.worktree, Shown::Absent {});
            }
        }
    }

    // T-A-PIPE mutations: order steps by attempt before seq, or by seq
    // with attempts ascending. The latest seq wins over a later attempt of
    // an earlier seq, and the latest attempt wins within a seq.
    #[test]
    fn t_a_pipe_latest_seq_then_attempt_decides_the_phase() {
        let mut store = Store::memory().unwrap();
        let (_, epoch) = store.begin_execution_epoch().unwrap();
        let db = &store.connection;
        let g = seed(db);
        model_pipeline(db, &g, epoch);
        let task_key = ordered_key(10);
        model_run(db, &g, epoch, &task_key, "/run/path", "run/path");
        let run = format!("fixture-run-{task_key}");
        let phase = |db: &Connection| {
            let Shown::Value { value: fields } =
                task_bodies(read(db, Scope::Tasks(g.project_id, g.id), None, 1).unwrap()).remove(0)
            else {
                panic!("readable task");
            };
            fields.phase
        };
        let step = |kind, state| value(CockpitPhase::PipelineStep { kind, state });
        // seq 1: attempt 1 interrupted, attempt 2 adopted.
        insert_step(db, &run, (1, 1), "prepare", epoch);
        move_step(db, &run, (1, 1), "running");
        move_step(db, &run, (1, 1), "interrupted");
        insert_step(db, &run, (1, 2), "prepare", epoch);
        move_step(db, &run, (1, 2), "running");
        move_step(db, &run, (1, 2), "adopted");
        assert_eq!(
            phase(db),
            step(
                CockpitPipelineStep::Prepare,
                CockpitPipelineStepState::Adopted
            )
        );
        // seq 2 attempt 1 outranks seq 1 attempt 2.
        insert_step(db, &run, (2, 1), "implement", epoch);
        assert_eq!(
            phase(db),
            step(
                CockpitPipelineStep::Implement,
                CockpitPipelineStepState::Planned
            )
        );
        // seq 2 attempt 2 outranks seq 2 attempt 1.
        move_step(db, &run, (2, 1), "abandoned");
        insert_step(db, &run, (2, 2), "implement", epoch);
        assert_eq!(
            phase(db),
            step(
                CockpitPipelineStep::Implement,
                CockpitPipelineStepState::Planned
            )
        );
        move_step(db, &run, (2, 2), "held");
        assert_eq!(
            phase(db),
            step(
                CockpitPipelineStep::Implement,
                CockpitPipelineStepState::Held
            )
        );
    }

    // T-A-WORK mutations: read body/root/run paths in the scan, replace
    // octet_length with length(CAST(...)), or sort Task keys before sizing.
    #[test]
    fn t_a_work_content_free_sizes_on_file_backed_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("size-test.db")).unwrap();
        let db = &store.connection;
        let version: String = db
            .query_row("SELECT sqlite_version()", [], |row| row.get(0))
            .unwrap();
        let parts = version
            .split('.')
            .map(|part| part.parse::<u32>().unwrap())
            .collect::<Vec<_>>();
        assert!(
            parts.as_slice() >= [3, 43, 0].as_slice(),
            "SQLite {version}"
        );
        let g = seed(db);
        let first_key = ordered_key(1);
        insert_project(db, &project(1));
        insert_goal(db, &goal(g.project_id, 1));
        insert_task(db, &task(&g, 1));
        let source = include_str!("cockpit.rs")
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap();
        let compact = |sql: &str| {
            sql.split_whitespace()
                .collect::<String>()
                .to_ascii_lowercase()
        };
        assert!(!compact(source).contains("length(cast("));
        assert!(!compact(source).contains("notindexed"));
        let scan_columns = source
            .split("let columns = match self")
            .nth(1)
            .unwrap()
            .split("let seek")
            .next()
            .unwrap();
        let scan_columns = compact(scan_columns)
            .replace("octet_length(body)", "")
            .replace("octet_length(root)", "");
        for materialized in [",root", ",body", "thenroot", "thenbody"] {
            assert!(!scan_columns.contains(materialized));
        }
        let tasks_reader = source
            .split("pub(super) fn tasks(")
            .nth(1)
            .unwrap()
            .split("fn goal_header(")
            .next()
            .unwrap();
        assert!(
            tasks_reader.find("TASK_INVENTORY_SQL").unwrap()
                < tasks_reader.find("scope.scan(").unwrap(),
            "Task key sizing must precede the sort",
        );
        // VM steps alone do not count overflow pages. Check the actual
        // Column flags used to read lengths without materialising values.
        let sizes = |sql: &str| {
            let mut explain = db.prepare(&format!("EXPLAIN {sql}")).unwrap();
            explain
                .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, u8>(6)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        let metadata = sizes("SELECT octet_length(body),octet_length(root) FROM projects");
        let negative = sizes("SELECT length(CAST(body AS BLOB)),root FROM projects");
        let header_columns = |ops: &[(String, u8)]| {
            ops.iter()
                .filter(|(op, flags)| op == "Column" && flags & 0xc0 != 0)
                .count()
        };
        assert!(header_columns(&metadata) > header_columns(&negative));

        let fill_body = |scope, key: &str, bytes: usize| {
            db.execute(
                &format!(
                    "UPDATE {} SET body='\"' || printf('%0*d',?1,0) || '\"' WHERE id=?2",
                    table(scope)
                ),
                params![bytes as i64, key],
            )
            .unwrap();
        };
        let make_oversized_body = |scope, key: &str, cap: usize| {
            let mut previous = None;
            for bytes in [cap, LARGE_FACTOR * cap] {
                fill_body(scope, key, bytes);
                let (first, lookahead_work) = measure(db, || read(db, scope, None, 1));
                assert_eq!(
                    page(first.unwrap()),
                    (vec![first_key.clone()], 0, Some(first_key.clone()))
                );
                let (answer, work) = measure(db, || read(db, scope, Some(&first_key), 1));
                let json = serde_json::to_value(answer.unwrap()).unwrap();
                assert_eq!(
                    json["rows"][0]["body"],
                    json!({"is":"withheld","reason":"too_large"})
                );
                assert_eq!(
                    work.bodies,
                    usize::from(matches!(scope, Scope::Tasks(_, _)))
                );
                let counts = (lookahead_work, work);
                if let Some(expected) = &previous {
                    assert_eq!(&counts, expected);
                }
                previous = Some(counts);
            }
        };
        make_oversized_body(
            Scope::Projects,
            &ordered_key(10),
            COCKPIT_PROJECT_BODY_BYTES,
        );
        make_oversized_body(
            Scope::Tasks(g.project_id, g.id),
            &ordered_key(10),
            COCKPIT_TASK_BODY_BYTES,
        );
        make_oversized_body(
            Scope::Goals(g.project_id),
            &ordered_key(10),
            COCKPIT_GOAL_BODY_BYTES,
        );
    }

    // T-A-WORK mutations: read root or run paths before length checks, refuse
    // the whole Projects scope for one long root instead of counting the row
    // invalid, or materialise and sort an oversized Task key before the
    // inventory check.
    #[test]
    fn t_a_work_root_run_paths_and_long_index_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("path-test.db")).unwrap();
        let (_, epoch) = store.begin_execution_epoch().unwrap();
        let db = &store.connection;
        let g = seed(db);
        insert_project(db, &project(20));
        let root = |bytes| format!("/{}", "r".repeat(bytes));
        let mut baseline_root = None;
        for bytes in [COCKPIT_PATH_BYTES, LARGE_FACTOR * COCKPIT_PATH_BYTES] {
            db.execute(
                "UPDATE projects SET root=?1,version=42 WHERE id=?2",
                params![root(bytes), g.project_id.to_string()],
            )
            .unwrap();
            // The long-root row is consumed as invalid; the next row follows.
            let (answer, work) = measure(db, || read(db, Scope::Projects, None, 1));
            assert_eq!(
                page(answer.unwrap()),
                (vec![], 1, Some(g.project_id.to_string()))
            );
            assert_eq!(
                page(read(db, Scope::Projects, Some(&g.project_id.to_string()), 1).unwrap()),
                (vec![ordered_key(20)], 0, None)
            );
            assert_eq!(work.bodies, 0);
            if let Some(expected) = &baseline_root {
                assert_eq!(&work, expected);
            }
            baseline_root = Some(work);
        }
        db.execute("DELETE FROM projects WHERE id=?1", [ordered_key(20)])
            .unwrap();
        model_pipeline(db, &g, epoch);
        let other = goal(g.project_id, 20);
        insert_goal(db, &other);
        insert_task(db, &task(&other, 20));
        model_pipeline(db, &other, epoch);
        // Measure paths independently, with the other location column small.
        let another = goal(g.project_id, 30);
        insert_goal(db, &another);
        insert_task(db, &task(&another, 30));
        model_pipeline(db, &another, epoch);
        let fourth = goal(g.project_id, 40);
        insert_goal(db, &fourth);
        insert_task(db, &task(&fourth, 40));
        model_pipeline(db, &fourth, epoch);
        for (small, large, path_is_large) in [(&g, &other, true), (&another, &fourth, false)] {
            let mut baseline_run = None;
            for (goal, factor) in [(small, 1), (large, LARGE_FACTOR)] {
                let key = goal.id.to_string();
                let worktree = if path_is_large {
                    format!("/{key}{}", "w".repeat(factor * COCKPIT_PATH_BYTES))
                } else {
                    format!("/{key}")
                };
                let branch = if path_is_large {
                    key.clone()
                } else {
                    format!("{key}{}", "b".repeat(factor * COCKPIT_BRANCH_BYTES))
                };
                model_run(db, goal, epoch, &key, &worktree, &branch);
                let scope = Scope::Tasks(goal.project_id, goal.id);
                let (answer, work) = measure(db, || read(db, scope, None, 1));
                let Shown::Value { value: fields } = task_bodies(answer.unwrap()).remove(0) else {
                    panic!("projected Task");
                };
                assert_eq!(fields.location_source, CockpitLocationSource::PipelineRun);
                if path_is_large {
                    assert_eq!(fields.worktree, withheld(Withheld::TooLarge));
                    assert_eq!(fields.branch, withheld(Withheld::TooLarge));
                } else {
                    assert_eq!(fields.worktree, value(PathBuf::from(worktree)));
                    assert_eq!(fields.branch, withheld(Withheld::TooLarge));
                }
                if let Some(expected) = &baseline_run {
                    assert_same_work(&work, expected);
                }
                baseline_run = Some(work);
            }
        }

        for key_size in [COCKPIT_KEY_BYTES + 1, LARGE_FACTOR * COCKPIT_KEY_BYTES] {
            let key = "z".repeat(key_size);
            let task_scope = Scope::Tasks(g.project_id, g.id);
            invalid(db, task_scope, &key, &1i64);
            let (answer, work) = measure(db, || read(db, task_scope, None, 1));
            assert!(matches!(
                answer,
                Err(UnavailableReason::ReadKeyUnrepresentable)
            ));
            assert_eq!(
                work.bodies, 0,
                "Task inventory must refuse before the header"
            );
            db.execute("DELETE FROM tasks WHERE id=?1", [&key]).unwrap();
            invalid(db, Scope::Projects, &key, &1i64);
            for (after, maximum) in [(None, 1), (Some(ordered_key(10)), COCKPIT_PAGE_MAXIMUM)] {
                let (answer, work) =
                    measure(db, || read(db, Scope::Projects, after.as_deref(), maximum));
                assert!(matches!(
                    answer,
                    Err(UnavailableReason::ReadKeyUnrepresentable)
                ));
                assert_eq!(
                    work.bodies, 0,
                    "no body fetched for a long key, including lookahead"
                );
            }
            db.execute("DELETE FROM projects WHERE id=?1", [&key])
                .unwrap();
        }
    }

    /// Tables whose b-trees (with their indexes) the readers may visit.
    const READER_TABLES: [&str; 7] = [
        "projects",
        "goals",
        "tasks",
        "goal_authority",
        "goal_execution_profiles",
        "pipeline_runs",
        "pipeline_steps",
    ];

    /// Deny every read of a table outside `READER_TABLES` on this connection.
    fn deny_reads_outside_readers(db: &Connection) {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        db.authorizer(Some(|context: AuthContext<'_>| match context.action {
            AuthAction::Read { table_name, .. } if !READER_TABLES.contains(&table_name) => {
                Authorization::Deny
            }
            _ => Authorization::Allow,
        }));
    }

    fn allow_all_reads(db: &Connection) {
        use rusqlite::hooks::{AuthContext, Authorization};
        db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
    }

    /// SQLite's `OP_Column` flags (sqliteInt.h) for a value read only for
    /// `typeof()` or `octet_length()`. Such a read takes the type and size
    /// from the record header and loads none of the content, so it needs no
    /// overflow page of the value. `octet_length()` sets
    /// `OPFLAG_BYTELENARG`, which is `OPFLAG_LENGTHARG | OPFLAG_TYPEOFARG`;
    /// `length()` alone (`OPFLAG_LENGTHARG`) counts characters and loads text.
    const OPFLAG_LENGTHARG: i64 = 0x40;
    const OPFLAG_TYPEOFARG: i64 = 0x80;
    const OPFLAG_BYTELENARG: i64 = OPFLAG_LENGTHARG | OPFLAG_TYPEOFARG;
    /// Comparison flags (sqliteInt.h): jump when an operand is NULL, and
    /// compare NULL as a value (`IS`).
    const SQLITE_JUMPIFNULL: i64 = 0x10;
    const SQLITE_NULLEQ: i64 = 0x80;
    /// Conditional jumps to P2 that compare the registers P1 and P3: each
    /// jumps when `r[P3] <op> r[P1]`.
    const COMPARE_JUMPS: [&str; 6] = ["Lt", "Le", "Gt", "Ge", "Eq", "Ne"];
    /// Conditional jumps to P2 that test the register P1.
    const TEST_JUMPS: [&str; 4] = ["If", "IfNot", "IsNull", "NotNull"];
    /// Other opcodes that either jump to P2 or fall through.
    const OTHER_JUMPS: &[&str] = &[
        "DecrJumpZero",
        "ElseEq",
        "Filter",
        "Found",
        "IdxGE",
        "IdxGT",
        "IdxLE",
        "IdxLT",
        "IfEmpty",
        "IfNoHope",
        "IfNotOpen",
        "IfNotZero",
        "IfNullRow",
        "IfPos",
        "IfSizeBetween",
        "IsType",
        "Last",
        "MustBeInt",
        "Next",
        "NoConflict",
        "NotExists",
        "NotFound",
        "Once",
        "Prev",
        "Rewind",
        "RowSetRead",
        "RowSetTest",
        "SeekGE",
        "SeekGT",
        "SeekLE",
        "SeekLT",
        "SeekRowid",
        "SeekScan",
        "Sort",
        "SorterNext",
        "SorterSort",
    ];
    /// Opcodes that put rows in order: a sorter, or a b-tree built to sort.
    const SORTS: [&str; 3] = ["OpenEphemeral", "SorterOpen", "Sort"];
    /// Comparison affinity (sqliteInt.h): the low bits of a comparison's P5.
    /// A TEXT comparison compares a size as text, so no cap decides it.
    const SQLITE_AFF_MASK: i64 = 0x47;
    const SQLITE_AFF_TEXT: i64 = 0x42;
    /// How each opcode the walk accepts writes registers (vdbe.c). An
    /// opcode on none of these lists, nor handled by `writes` itself, is
    /// unknown: the probe reports it, since neither its writes nor its
    /// jumps are known. Which of them jump is decided by `successors`.
    ///
    /// Opcodes that write no register.
    const NO_WRITES: &[&str] = &[
        "Close",
        "ColumnsUsed",
        "Compare",
        "CursorHint",
        "DeferredSeek",
        "Delete",
        "ElseEq",
        "EndCoroutine",
        "Eq",
        "Explain",
        "Filter",
        "FinishSeek",
        "Found",
        "Ge",
        "Goto",
        "Gt",
        "Halt",
        "IdxGE",
        "IdxGT",
        "IdxLE",
        "IdxLT",
        "If",
        "IfEmpty",
        "IfNoHope",
        "IfNot",
        "IfNotOpen",
        "IfSizeBetween",
        "Init",
        "IsNull",
        "IsType",
        "Jump",
        "Last",
        "Le",
        "Lt",
        "Ne",
        "Next",
        "NoConflict",
        "Noop",
        "NotExists",
        "NotFound",
        "NotNull",
        "NullRow",
        "Once",
        "OpenEphemeral",
        "OpenPseudo",
        "OpenRead",
        "Prev",
        "ReleaseReg",
        "ReopenIdx",
        "ResultRow",
        "Return",
        "Rewind",
        "SeekEnd",
        "SeekGE",
        "SeekGT",
        "SeekLE",
        "SeekLT",
        "SeekRowid",
        "SeekScan",
        "Sort",
        "SorterInsert",
        "SorterNext",
        "SorterOpen",
        "SorterSort",
        "TableLock",
        "Transaction",
        "IdxInsert",
    ];
    /// Opcodes that overwrite the register P1, P2 or P3.
    const OVER_P1: &[&str] = &["CollSeq", "Gosub", "InitCoroutine", "SoftNull", "Yield"];
    const OVER_P2: &[&str] = &[
        "BitNot",
        "Blob",
        "Count",
        "IdxRowid",
        "Int64",
        "Integer",
        "Not",
        "Real",
        "Rowid",
        "Sequence",
        "SorterData",
        "String",
        "String8",
        "Variable",
        "ZeroOrNull",
    ];
    const OVER_P3: &[&str] = &[
        "Add",
        "AggValue",
        "And",
        "BitAnd",
        "BitOr",
        "Column",
        "Concat",
        "Divide",
        "Function",
        "Multiply",
        "Offset",
        "Or",
        "PureFunc",
        "Remainder",
        "ShiftLeft",
        "ShiftRight",
        "Subtract",
    ];
    /// Opcodes that change the register P1 or P3 in place, or only on some
    /// paths: what was loaded into it may still be there.
    const REWRITE_P1: &[&str] = &[
        "AddImm",
        "AggFinal",
        "Cast",
        "DecrJumpZero",
        "IfNotZero",
        "IfPos",
        "MustBeInt",
        "RealAffinity",
        "RowSetTest",
    ];
    const REWRITE_P3: &[&str] = &["AggStep", "IfNullRow"];
    /// Overwrites that compute P3 from the registers P1 and P2, or P2 from
    /// P1: a loaded value in an input is carried to the output. Each is on
    /// `OVER_P3` or `OVER_P2`, as the walk test checks.
    const COMPUTES_P3: &[&str] = &[
        "Add",
        "And",
        "BitAnd",
        "BitOr",
        "Concat",
        "Divide",
        "Multiply",
        "Or",
        "Remainder",
        "ShiftLeft",
        "ShiftRight",
        "Subtract",
    ];
    const COMPUTES_P2: &[&str] = &["BitNot", "Not"];
    /// Overwrites of P3 or P2 that carry no value of a register: a load, a
    /// constant, a count or a result checked where its inputs are given.
    /// With `COMPUTES_P3` and `COMPUTES_P2` they split `OVER_P3` and
    /// `OVER_P2`, as the walk test checks, so a new overwrite must be put on
    /// one side.
    const FRESH_P3: &[&str] = &["AggValue", "Column", "Function", "Offset", "PureFunc"];
    const FRESH_P2: &[&str] = &[
        "Blob",
        "Count",
        "IdxRowid",
        "Int64",
        "Integer",
        "Real",
        "Rowid",
        "Sequence",
        "SorterData",
        "String",
        "String8",
        "Variable",
        "ZeroOrNull",
    ];
    /// Opcodes `writes` handles itself; its arms apply to these only. Each
    /// opcode is on exactly one of the write lists, as the walk test checks.
    const WRITES_OWN: &[&str] = &[
        "Null",
        "BeginSubrtn",
        "Copy",
        "SCopy",
        "IntCopy",
        "Affinity",
        "MakeRecord",
        "RowSetRead",
    ];
    /// How each opcode the walk accepts continues: opcodes that only go on to
    /// the next address. The jumps are `COMPARE_JUMPS`, `TEST_JUMPS`,
    /// `OTHER_JUMPS` and `SPECIAL_FLOW`. `writes` knows an opcode only if
    /// it has a flow class, and the walk test checks that each opcode is on
    /// exactly one flow list and that the opcodes with a flow class are
    /// exactly those with a write class.
    const NEXT_ONLY: &[&str] = &[
        "Add",
        "AddImm",
        "Affinity",
        "AggFinal",
        "AggStep",
        "AggValue",
        "And",
        "BeginSubrtn",
        "BitAnd",
        "BitNot",
        "BitOr",
        "Blob",
        "Cast",
        "Close",
        "CollSeq",
        "Column",
        "ColumnsUsed",
        "Compare",
        "Concat",
        "Copy",
        "Count",
        "CursorHint",
        "DeferredSeek",
        "Delete",
        "Divide",
        "Explain",
        "FinishSeek",
        "Function",
        "IdxInsert",
        "IdxRowid",
        "Int64",
        "IntCopy",
        "Integer",
        "MakeRecord",
        "Multiply",
        "Noop",
        "Not",
        "Null",
        "NullRow",
        "Offset",
        "OpenEphemeral",
        "OpenPseudo",
        "OpenRead",
        "Or",
        "PureFunc",
        "Real",
        "RealAffinity",
        "ReleaseReg",
        "Remainder",
        "ReopenIdx",
        "ResultRow",
        "Rowid",
        "SCopy",
        "SeekEnd",
        "Sequence",
        "ShiftLeft",
        "ShiftRight",
        "SoftNull",
        "SorterData",
        "SorterInsert",
        "SorterOpen",
        "String",
        "String8",
        "Subtract",
        "TableLock",
        "Transaction",
        "Variable",
        "ZeroOrNull",
    ];
    /// Opcodes `successors` handles itself; its named arms apply to these
    /// only.
    const SPECIAL_FLOW: &[&str] = &[
        "Halt",
        "Goto",
        "Init",
        "Gosub",
        "Jump",
        "Return",
        "InitCoroutine",
        "Yield",
        "EndCoroutine",
    ];

    /// Whether the walk knows how `opcode` continues: the one gate of
    /// `writes`, so an opcode is known only with a flow class.
    fn flows(opcode: &str) -> bool {
        NEXT_ONLY.contains(&opcode)
            || SPECIAL_FLOW.contains(&opcode)
            || COMPARE_JUMPS.contains(&opcode)
            || TEST_JUMPS.contains(&opcode)
            || OTHER_JUMPS.contains(&opcode)
    }
    /// The `pipeline_runs` keys stored before `state`, sized by `RUN_HEAD`.
    const RUN_KEYS: &[&str] = &["id", "task_id", "goal_id", "project_id"];
    const RUN_STATE: &[&str] = &["id", "task_id", "goal_id", "project_id", "state"];
    /// Every unbounded `pipeline_runs` column stored up to `worktree`.
    const RUN_WORKTREE: &[&str] = &[
        "id",
        "task_id",
        "goal_id",
        "project_id",
        "state",
        "base_commit",
        "head_commit",
        "worktree",
    ];
    const RUN_BRANCH: &[&str] = &[
        "id",
        "task_id",
        "goal_id",
        "project_id",
        "state",
        "base_commit",
        "head_commit",
        "worktree",
        "branch",
    ];
    /// The cap parameter of each capped column of the run probes.
    const GOAL_RUN_CAPS: &[(&str, &str)] = &[
        ("id", ":key_cap"),
        ("task_id", ":key_cap"),
        ("goal_id", ":key_cap"),
        ("project_id", ":key_cap"),
        ("state", ":word_cap"),
    ];
    const TASK_RUN_CAPS: &[(&str, &str)] = &[
        ("id", ":key_cap"),
        ("task_id", ":key_cap"),
        ("goal_id", ":key_cap"),
        ("project_id", ":key_cap"),
        ("state", ":word_cap"),
        ("base_commit", ":key_cap"),
        ("head_commit", ":key_cap"),
        ("worktree", ":path_cap"),
        ("branch", ":branch_cap"),
    ];

    #[derive(Clone)]
    struct Op {
        opcode: String,
        p1: i64,
        p2: i64,
        p3: i64,
        p4: Option<String>,
        p5: i64,
    }

    impl Op {
        /// The function an `OP_Function` calls, as `EXPLAIN` shows its P4
        /// (`name(arguments)`).
        fn function(&self) -> Option<&str> {
            self.p4.as_deref()?.split_once('(').map(|(name, _)| name)
        }

        /// The number of arguments of an `OP_Function`, from its P4; `None`
        /// when P4 does not give a count of zero or more.
        fn arguments(&self) -> Option<i64> {
            let (_, rest) = self.p4.as_deref()?.split_once('(')?;
            let count: i64 = rest.strip_suffix(')')?.parse().ok()?;
            (count >= 0).then_some(count)
        }
    }

    /// One `OP_Column` on a b-tree of a table: its address, whether it reads
    /// only the size (or type), and the register it writes.
    struct ColumnRead {
        at: usize,
        table: String,
        column: String,
        /// Loads none of the content: `octet_length()` or `typeof()`.
        sized: bool,
        /// Yields the size in bytes: `octet_length()`.
        bytes: bool,
        register: i64,
    }

    /// The table and the column names of each b-tree cursor a program opens
    /// (`Some("")` for an index's rowid, `None` for an expression column).
    type Cursors = std::collections::BTreeMap<i64, (String, Vec<Option<String>>)>;

    /// A reader's SQL text and what its bytecode may read of `table`.
    #[derive(Clone)]
    struct Probe {
        what: &'static str,
        sql: String,
        table: &'static str,
        /// A column, and the columns whose sizes guard every read of its value.
        guarded: &'static [(&'static str, &'static [&'static str])],
        /// Columns read, and read only for their size.
        sized_only: &'static [&'static str],
        /// Columns whose value is never read.
        no_values: &'static [&'static str],
        /// Whether the program may sort.
        sorts: bool,
        /// Whether the program must read only indexes, never a table b-tree.
        index_only: bool,
        /// Each column a guard names, and the parameter (`:name` or `?N`)
        /// bound to its cap: a size test of the column decides only against
        /// that parameter.
        caps: &'static [(&'static str, &'static str)],
    }

    impl Probe {
        fn new(what: &'static str, sql: impl Into<String>, table: &'static str) -> Self {
            Self {
                what,
                sql: sql.into(),
                table,
                guarded: &[],
                sized_only: &[],
                no_values: &[],
                index_only: false,
                sorts: false,
                caps: &[],
            }
        }
    }

    /// The bytecode of `sql`, and the name of each of its parameters (the
    /// first is parameter 1): `:name` for a named one, `?N` for a numbered.
    fn explain(db: &Connection, sql: &str) -> (Vec<Op>, Vec<Option<String>>) {
        let mut statement = db.prepare(&format!("EXPLAIN {sql}")).unwrap();
        let names = (1..=statement.parameter_count())
            .map(|index| statement.parameter_name(index).map(String::from))
            .collect();
        // EXPLAIN only compiles the statement; its parameters stay unbound (NULL).
        let unbound = vec![rusqlite::types::Null; statement.parameter_count()];
        let ops = statement.query_map(rusqlite::params_from_iter(unbound), |row| {
            let p4 = match row.get::<_, rusqlite::types::Value>(5)? {
                rusqlite::types::Value::Text(text) => Some(text),
                rusqlite::types::Value::Integer(number) => Some(number.to_string()),
                _ => None,
            };
            Ok(Op {
                opcode: row.get(1)?,
                p1: row.get(2)?,
                p2: row.get(3)?,
                p3: row.get(4)?,
                p4,
                p5: row.get(6)?,
            })
        });
        let ops = ops.unwrap().collect::<rusqlite::Result<_>>().unwrap();
        (ops, names)
    }

    fn names(db: &Connection, sql: &str, name: &str) -> Vec<Option<String>> {
        let mut statement = db.prepare(sql).unwrap();
        let rows = statement.query_map([name], |row| row.get(0)).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn cursors(db: &Connection, ops: &[Op]) -> Cursors {
        ops.iter()
            .filter(|op| matches!(op.opcode.as_str(), "OpenRead" | "ReopenIdx"))
            .map(|op| {
                let (kind, name, table): (String, String, String) = db
                    .query_row(
                        "SELECT type, name, tbl_name FROM sqlite_schema WHERE rootpage=?1",
                        [op.p2],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .unwrap();
                // An index names its rowid '' (no column has that name) and
                // an expression column NULL.
                let columns = if kind == "index" {
                    "SELECT CASE WHEN cid=-1 THEN '' ELSE name END \
                     FROM pragma_index_xinfo(?1) ORDER BY seqno"
                } else {
                    "SELECT name FROM pragma_table_info(?1) ORDER BY cid"
                };
                (op.p1, (table, names(db, columns, &name)))
            })
            .collect()
    }

    /// Every `OP_Column` of the program on a table or index cursor. Sorter
    /// and pseudo cursors only read rows the program built from these.
    fn column_reads(db: &Connection, ops: &[Op]) -> Vec<ColumnRead> {
        let cursors = cursors(db, ops);
        let mut reads = Vec::new();
        for (at, op) in ops.iter().enumerate() {
            if op.opcode != "Column" {
                continue;
            }
            let Some((table, columns)) = cursors.get(&op.p1) else {
                continue;
            };
            let Some(Some(column)) = columns.get(op.p2 as usize) else {
                continue;
            };
            let flags = op.p5 & OPFLAG_BYTELENARG;
            reads.push(ColumnRead {
                at,
                table: table.clone(),
                column: column.clone(),
                sized: flags == OPFLAG_BYTELENARG || flags == OPFLAG_TYPEOFARG,
                bytes: flags == OPFLAG_BYTELENARG,
                register: op.p3,
            });
        }
        reads
    }

    fn reads_of<'a>(reads: &'a [ColumnRead], table: &str, column: &str) -> Vec<&'a ColumnRead> {
        reads
            .iter()
            .filter(|read| read.table == table && read.column == column)
            .collect()
    }

    type Registers = std::collections::BTreeSet<i64>;

    /// What some registers hold, on every path into one address, for one
    /// capped column: the output of its length-only read (`length`), one
    /// `octet_length` of that (`size`, its size in bytes), NULL, or its cap
    /// parameter as bound, unchanged by any arithmetic (`cap`, the only
    /// operand a size test may decide against); and, on some path, its
    /// loaded value or a value computed from it (`value`).
    #[derive(Clone, Default, PartialEq, Eq)]
    struct Holds {
        length: Registers,
        size: Registers,
        null: Registers,
        value: Registers,
        cap: Registers,
    }

    impl Holds {
        /// What holds on both of two paths that meet.
        fn join(&self, other: &Self) -> Self {
            Self {
                length: self.length.intersection(&other.length).copied().collect(),
                size: self.size.intersection(&other.size).copied().collect(),
                null: self.null.intersection(&other.null).copied().collect(),
                value: self.value.union(&other.value).copied().collect(),
                cap: self.cap.intersection(&other.cap).copied().collect(),
            }
        }
    }

    /// The registers an opcode writes, each with whether what was loaded
    /// into it may still be there after (an in-place change, or a write on
    /// some paths only); `None` for an opcode the walk does not know.
    fn writes(op: &Op) -> Option<Vec<(i64, bool)>> {
        let opcode = op.opcode.as_str();
        // An opcode with no flow class is unknown, whatever arm below
        // would match it.
        if !flows(opcode) {
            return None;
        }
        let range = |first: i64, count: i64| first..first + count.max(0);
        // The arms below apply to the opcodes of `WRITES_OWN` only, so an
        // arm cannot overrule the list an opcode is on.
        let found: Vec<(i64, bool)> = if WRITES_OWN.contains(&opcode) {
            match opcode {
                "Null" | "BeginSubrtn" => (op.p2..=op.p3.max(op.p2)).map(|r| (r, false)).collect(),
                "Copy" => (op.p2..=op.p2 + op.p3.max(0)).map(|r| (r, false)).collect(),
                "SCopy" | "IntCopy" => vec![(op.p2, false)],
                "Affinity" => range(op.p1, op.p2).map(|r| (r, true)).collect(),
                "MakeRecord" => range(op.p1, op.p2)
                    .map(|r| (r, true))
                    .chain([(op.p3, false)])
                    .collect(),
                "RowSetRead" => vec![(op.p1, true), (op.p3, true)],
                _ => return None,
            }
        } else {
            let lists = [
                (OVER_P1, op.p1, false),
                (OVER_P2, op.p2, false),
                (OVER_P3, op.p3, false),
                (REWRITE_P1, op.p1, true),
                (REWRITE_P3, op.p3, true),
            ];
            if !NO_WRITES.contains(&opcode)
                && !lists.iter().any(|(list, _, _)| list.contains(&opcode))
            {
                return None;
            }
            lists
                .iter()
                .filter(|(list, _, _)| list.contains(&opcode))
                .map(|(_, register, keeps)| (*register, *keeps))
                .collect()
        };
        Some(found)
    }

    /// What holds after `op`, which reads `read` of the table (if any), for
    /// the capped column `capped` with the cap parameters `caps` (their
    /// numbers). A `Column` of it yields its length (length flag) or its
    /// value (no flag; a `typeof()` read yields neither), `octet_length` of
    /// that length is its size (the `ifnull` around it is coded inline), a
    /// copy keeps what its source held, a computed value (`COMPUTES_P3`,
    /// `COMPUTES_P2`) holds a loaded value of either input, and `Variable`
    /// of a cap parameter holds the cap. A write clears what held in the
    /// register, except a loaded value an in-place change may leave there.
    fn step(
        op: &Op,
        read: Option<&ColumnRead>,
        capped: &str,
        caps: &Registers,
        before: &Holds,
    ) -> Holds {
        let opcode = op.opcode.as_str();
        let mut after = before.clone();
        let written = writes(op).unwrap_or_default();
        for (register, keeps) in &written {
            after.length.remove(register);
            after.size.remove(register);
            after.null.remove(register);
            after.cap.remove(register);
            if !keeps {
                after.value.remove(register);
            }
        }
        match opcode {
            // The function and variable arms go with the lists of what they
            // write: P3 for a function, P2 for a variable.
            "Function" | "PureFunc"
                if OVER_P3.contains(&opcode)
                    && op.function() == Some("octet_length")
                    && before.length.contains(&op.p2) =>
            {
                after.size.insert(op.p3);
            }
            // Only the value is carried: a computed value is no length, size
            // or cap, and NULL is not followed through it.
            opcode if COMPUTES_P3.contains(&opcode) => {
                if before.value.contains(&op.p1) || before.value.contains(&op.p2) {
                    after.value.insert(op.p3);
                }
            }
            opcode if COMPUTES_P2.contains(&opcode) => {
                if before.value.contains(&op.p1) {
                    after.value.insert(op.p2);
                }
            }
            // The copy and null arms go with the arms of `writes`: they apply
            // to the opcodes of `WRITES_OWN` only.
            "Copy" | "SCopy" | "IntCopy" if WRITES_OWN.contains(&opcode) => {
                let last = if opcode == "Copy" { op.p3.max(0) } else { 0 };
                for offset in 0..=last {
                    let (source, target) = (op.p1 + offset, op.p2 + offset);
                    for (from, to) in [
                        (&before.length, &mut after.length),
                        (&before.size, &mut after.size),
                        (&before.null, &mut after.null),
                        (&before.value, &mut after.value),
                        (&before.cap, &mut after.cap),
                    ] {
                        if from.contains(&source) {
                            to.insert(target);
                        }
                    }
                }
            }
            "Null" if WRITES_OWN.contains(&opcode) => after
                .null
                .extend(written.iter().map(|(register, _)| *register)),
            "Variable" if OVER_P2.contains(&opcode) && caps.contains(&op.p1) => {
                after.cap.insert(op.p2);
            }
            _ => {}
        }
        if let Some(read) = read.filter(|read| read.column == capped) {
            if read.bytes {
                after.length.insert(read.register);
            } else if !read.sized {
                after.value.insert(read.register);
            }
        }
        after
    }

    /// Whether a conditional jump jumps (`Some(true)`), falls through
    /// (`Some(false)`) or may do either. NULL operands decide as SQLite
    /// does. With `over`, a size of the capped column is larger than every
    /// cap, so a numeric size test against its cap parameter as bound takes
    /// its over-cap branch. Against anything else (another parameter, a
    /// parameter plus one, a literal, another column), or compared as text,
    /// it may go either way. The value bound to each cap parameter is
    /// checked by the reader tests, not here.
    fn decide(op: &Op, before: &Holds, over: bool) -> Option<bool> {
        let opcode = op.opcode.as_str();
        let null = |register: i64| before.null.contains(&register);
        let large = |register: i64| over && before.size.contains(&register);
        // Each rule below is chosen by name within its list, and an opcode
        // on the list without a rule panics rather than takes another's.
        if COMPARE_JUMPS.contains(&opcode) {
            // (jumps with the size in P3, jumps with the size in P1)
            let (when_p3, when_p1) = match opcode {
                "Lt" | "Le" => (false, true),
                "Gt" | "Ge" => (true, false),
                "Eq" => (false, false),
                "Ne" => (true, true),
                _ => unreachable!("{opcode} is on COMPARE_JUMPS with no rule"),
            };
            if op.p5 & SQLITE_NULLEQ == 0 && (null(op.p1) || null(op.p3)) {
                return Some(op.p5 & SQLITE_JUMPIFNULL != 0);
            }
            if op.p5 & SQLITE_AFF_MASK == SQLITE_AFF_TEXT {
                return None;
            }
            let cap = |register: i64| before.cap.contains(&register);
            return match (large(op.p3), large(op.p1)) {
                (true, false) if cap(op.p1) => Some(when_p3),
                (false, true) if cap(op.p3) => Some(when_p1),
                _ => None,
            };
        }
        if TEST_JUMPS.contains(&opcode) {
            let (if_null, if_large) = match opcode {
                "If" => (op.p3 != 0, true),
                "IfNot" => (op.p3 != 0, false),
                "IsNull" => (true, false),
                "NotNull" => (false, true),
                _ => unreachable!("{opcode} is on TEST_JUMPS with no rule"),
            };
            if null(op.p1) {
                return Some(if_null);
            }
            if large(op.p1) {
                return Some(if_large);
            }
        }
        None
    }

    /// The addresses the instruction at `at` may continue at. A `Gosub`
    /// enters its subroutine, whose `Return` continues after every `Gosub`
    /// of the same return register, and falls through when the subroutine
    /// was entered in line (P3). A co-routine is entered or resumed at any
    /// `Yield`, and ends at a `Yield`'s P2.
    fn successors(ops: &[Op], at: usize, decided: Option<bool>) -> Vec<usize> {
        let op = &ops[at];
        let opcode = op.opcode.as_str();
        let address = |p: i64| usize::try_from(p).ok().filter(|address| *address > 0);
        let jump = address(op.p2);
        // The named arms apply to the opcodes of `SPECIAL_FLOW` only, so an
        // arm cannot overrule the flow class an opcode is on.
        let mut next: Vec<usize> = if SPECIAL_FLOW.contains(&opcode) {
            match opcode {
                "Halt" => Vec::new(),
                "Goto" | "Init" | "Gosub" => jump.into_iter().collect(),
                "Jump" => [op.p1, op.p2, op.p3]
                    .into_iter()
                    .filter_map(address)
                    .collect(),
                "Return" => (op.p3 != 0)
                    .then_some(at + 1)
                    .into_iter()
                    .chain(
                        ops.iter()
                            .enumerate()
                            .filter(|(_, other)| other.opcode == "Gosub" && other.p1 == op.p1)
                            .map(|(index, _)| index + 1),
                    )
                    .collect(),
                "InitCoroutine" => vec![jump.unwrap_or(at + 1)],
                "Yield" => ops
                    .iter()
                    .enumerate()
                    .filter_map(|(index, other)| match other.opcode.as_str() {
                        "Yield" => Some(index + 1),
                        "InitCoroutine" => address(other.p3),
                        _ => None,
                    })
                    .collect(),
                "EndCoroutine" => ops
                    .iter()
                    .filter(|other| other.opcode == "Yield")
                    .filter_map(|other| address(other.p2))
                    .collect(),
                _ => unreachable!("{opcode} is on SPECIAL_FLOW with no arm"),
            }
        } else if COMPARE_JUMPS.contains(&opcode)
            || TEST_JUMPS.contains(&opcode)
            || OTHER_JUMPS.contains(&opcode)
        {
            match decided {
                Some(true) => jump.into_iter().collect(),
                Some(false) => vec![at + 1],
                None => std::iter::once(at + 1).chain(jump).collect(),
            }
        } else {
            vec![at + 1]
        };
        next.retain(|address| *address < ops.len());
        next
    }

    /// Every address the program reaches from its start, with what holds
    /// there for the capped column `capped` of `table`, whose cap is bound
    /// to the parameters `caps`. With `over`, its size is above its cap:
    /// each size test of it against the cap takes only its over-cap branch,
    /// and every other test both branches.
    fn walk(
        ops: &[Op],
        reads: &[ColumnRead],
        table: &str,
        capped: &str,
        caps: &Registers,
        over: bool,
    ) -> std::collections::BTreeMap<usize, Holds> {
        let read_at: std::collections::BTreeMap<usize, &ColumnRead> = reads
            .iter()
            .filter(|read| read.table == table)
            .map(|read| (read.at, read))
            .collect();
        let mut reached = std::collections::BTreeMap::<usize, Holds>::new();
        let mut pending = vec![(0, Holds::default())];
        while let Some((at, incoming)) = pending.pop() {
            let before = match reached.get(&at) {
                Some(known) => {
                    let joined = known.join(&incoming);
                    if &joined == known {
                        continue;
                    }
                    joined
                }
                None => incoming,
            };
            reached.insert(at, before.clone());
            let op = &ops[at];
            let after = step(op, read_at.get(&at).copied(), capped, caps, &before);
            for next in successors(ops, at, decide(op, &before, over)) {
                pending.push((next, after.clone()));
            }
        }
        reached
    }

    /// What the bytecode of a probe reads that it must not.
    fn violations(db: &Connection, probe: &Probe) -> Vec<String> {
        let (ops, names) = explain(db, &probe.sql);
        program_violations(db, probe, &ops, &names)
    }

    /// Whether a cap is declared by a parameter name SQLite gives:
    /// `:name`, or `?N` for a numbered parameter.
    fn cap_name(name: &str) -> bool {
        if let Some(rest) = name.strip_prefix(':') {
            return !rest.is_empty();
        }
        name.strip_prefix('?')
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
    }

    /// What a program `ops`, with the parameter names `names`, reads that
    /// the probe must not; every check of a probe is here.
    fn program_violations(
        db: &Connection,
        probe: &Probe,
        ops: &[Op],
        names: &[Option<String>],
    ) -> Vec<String> {
        let reads = column_reads(db, ops);
        let opened = cursors(db, ops);
        let mut found = Vec::new();
        for (at, op) in ops.iter().enumerate() {
            if writes(op).is_none() {
                found.push(format!("unknown opcode {} at {at}", op.opcode));
            }
            if matches!(op.opcode.as_str(), "Function" | "PureFunc") && op.arguments().is_none() {
                let name = op.function().unwrap_or(&op.opcode);
                found.push(format!("cannot read the arguments of {name} at {at}"));
            }
            if op.opcode == "AggStep" && op.p5 < 0 {
                found.push(format!(
                    "cannot count the arguments of an aggregate at {at}"
                ));
            }
            // A `Return` that no `Gosub` enters ends no path the walk knows.
            if op.opcode == "Return"
                && op.p3 == 0
                && !ops
                    .iter()
                    .any(|other| other.opcode == "Gosub" && other.p1 == op.p1)
            {
                found.push(format!("return without a gosub at {at}"));
            }
            // Every column of the table read by the program is one the walk
            // can name: not an expression of an index, not past the list.
            if op.opcode == "Column"
                && let Some((table, columns)) = opened.get(&op.p1)
            {
                let named = usize::try_from(op.p2)
                    .ok()
                    .and_then(|index| columns.get(index))
                    .is_some_and(Option::is_some);
                if table == probe.table && !named {
                    found.push(format!("cannot name the column at {at}"));
                }
            }
        }
        // A cursor names one b-tree: `cursors` keeps the last open of each
        // number, so a number opened on two would name the columns of one
        // read by the other.
        let mut targets: std::collections::BTreeMap<i64, std::collections::BTreeSet<(&str, i64)>> =
            std::collections::BTreeMap::new();
        for op in ops {
            let target = match op.opcode.as_str() {
                "OpenRead" | "ReopenIdx" => ("b-tree", op.p2),
                "OpenEphemeral" | "OpenPseudo" | "SorterOpen" => (op.opcode.as_str(), 0),
                _ => continue,
            };
            targets.entry(op.p1).or_default().insert(target);
        }
        for (cursor, opened_on) in &targets {
            if opened_on.len() > 1 {
                found.push(format!("opens cursor {cursor} on more than one b-tree"));
            }
        }
        if !probe.sorts && ops.iter().any(|op| SORTS.contains(&op.opcode.as_str())) {
            found.push(String::from("sorts"));
        }
        let opens_table = |op: &Op| {
            matches!(op.opcode.as_str(), "OpenRead" | "ReopenIdx")
                && db
                    .query_row(
                        "SELECT type='table' FROM sqlite_schema WHERE rootpage=?1",
                        [op.p2],
                        |row| row.get::<_, bool>(0),
                    )
                    .unwrap()
        };
        if probe.index_only && ops.iter().any(opens_table) {
            found.push(String::from("opens the table"));
        }
        for column in probe.sized_only.iter().chain(probe.no_values) {
            let of_column = reads_of(&reads, probe.table, column);
            if of_column.iter().any(|read| !read.sized) {
                found.push(format!("reads the value of {column}"));
            }
        }
        for column in probe.sized_only {
            if reads_of(&reads, probe.table, column).is_empty() {
                found.push(format!("never reads the size of {column}"));
            }
        }
        for (column, _) in probe.guarded {
            let of_column = reads_of(&reads, probe.table, column);
            if !of_column.iter().any(|read| !read.sized) {
                found.push(format!("never reads {column}"));
            }
        }
        let mut capped: Vec<&str> = probe
            .guarded
            .iter()
            .flat_map(|(_, guards)| guards.iter().copied())
            .collect();
        capped.sort_unstable();
        capped.dedup();
        // A size test and the load it guards must be of one row: the cursors
        // on the table are one cursor, or an index cursor and the table
        // cursor its `DeferredSeek` moves (P1 the index, P3 the table).
        if !capped.is_empty() {
            let on_table = |index: bool| -> Vec<i64> {
                ops.iter()
                    .filter(|op| matches!(op.opcode.as_str(), "OpenRead" | "ReopenIdx"))
                    .filter(|op| {
                        db.query_row(
                            "SELECT tbl_name=?2 AND (type='index')=?3 \
                             FROM sqlite_schema WHERE rootpage=?1",
                            rusqlite::params![op.p2, probe.table, index],
                            |row| row.get::<_, bool>(0),
                        )
                        .unwrap()
                    })
                    .map(|op| op.p1)
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect()
            };
            let (indexes, tables) = (on_table(true), on_table(false));
            let pairs: std::collections::BTreeSet<(i64, i64)> = ops
                .iter()
                .filter(|op| {
                    op.opcode == "DeferredSeek"
                        && indexes.contains(&op.p1)
                        && tables.contains(&op.p3)
                })
                .map(|op| (op.p1, op.p3))
                .collect();
            let alone = indexes
                .iter()
                .chain(&tables)
                .filter(|cursor| !pairs.iter().any(|(i, t)| i == *cursor || t == *cursor))
                .count();
            if alone + pairs.len() > 1 {
                found.push(format!("opens {} with more than one cursor", probe.table));
            }
        }
        for (column, name) in probe.caps {
            if !cap_name(name) {
                found.push(format!(
                    "declares the cap {name} of {column} without : or ?"
                ));
            } else if !names.iter().any(|known| known.as_deref() == Some(*name)) {
                found.push(format!(
                    "declares the cap {name} the statement does not have"
                ));
            }
            if !capped.contains(column) {
                found.push(format!("declares a cap for {column}, which no guard names"));
            }
        }
        for cap in capped {
            let declared: Vec<&str> = probe
                .caps
                .iter()
                .filter(|(column, _)| *column == cap)
                .map(|(_, name)| *name)
                .collect();
            if declared.is_empty() {
                found.push(format!("declares no cap for {cap}"));
            }
            if declared.len() > 1 {
                found.push(format!("declares more than one cap for {cap}"));
            }
            let parameters: Registers = (1..)
                .zip(names)
                .filter(|(_, name)| name.as_deref().is_some_and(|name| declared.contains(&name)))
                .map(|(number, _)| number)
                .collect();
            if !reads_of(&reads, probe.table, cap)
                .iter()
                .any(|read| read.bytes)
            {
                found.push(format!("never reads the size of {cap}"));
            }
            // The over-cap path reaches no load of the column, nor of a
            // column it guards.
            let reached = walk(ops, &reads, probe.table, cap, &parameters, true);
            for read in &reads {
                let guarded = probe
                    .guarded
                    .iter()
                    .any(|(column, guards)| *column == read.column && guards.contains(&cap));
                if read.table == probe.table
                    && !read.sized
                    && guarded
                    && reached.contains_key(&read.at)
                {
                    found.push(format!(
                        "reads {} past the cap of {cap} at {}",
                        read.column, read.at
                    ));
                }
            }
            // Its size comes from a length-only read: no function or
            // aggregate, on any path, receives its loaded value, or a value
            // computed from it, as any of its arguments. A count the
            // checks above report as unreadable counts as none here.
            for (at, holds) in walk(ops, &reads, probe.table, cap, &parameters, false) {
                let op = &ops[at];
                let receives = |count: i64| {
                    (op.p2..op.p2 + count.max(0)).any(|register| holds.value.contains(&register))
                };
                if matches!(op.opcode.as_str(), "Function" | "PureFunc")
                    && receives(op.arguments().unwrap_or(0))
                {
                    found.push(format!("passes the value of {cap} to a function at {at}"));
                }
                if op.opcode == "AggStep" && receives(op.p5) {
                    found.push(format!("passes the value of {cap} to an aggregate at {at}"));
                }
            }
        }
        found
    }

    // T-A-WORK read amount (Sol r2 Medium 2, 3). Every SQL text the readers
    // run is explained: each `*_SQL` constant, the scans and the run probes.
    // For each column with a size cap (each guard of `guarded`: bodies, the
    // Project root, run keys, worktree and branch, keys outside the scope,
    // scan keys, and every column stored before a guarded one), the bytecode
    // is walked with that column larger than every cap: each size test of it
    // takes only its over-cap branch, every other test both. No `Column`
    // without a length-only flag, of the column or of a column it guards, may
    // be reachable on that walk. A size test decides only as a number, of
    // one `octet_length` of a length-only read, against the cap parameter
    // declared for that column (`caps`); every capped column declares one,
    // by a name the statement has. Every opcode of every probe is one the
    // walk knows how it writes and how it continues; every `Return` has a
    // `Gosub`; every column read of the table has a name; and a probe with a
    // cap opens its table with one cursor (or an index cursor and the table
    // cursor its `DeferredSeek` moves), so a size test and the load it guards
    // are of one row. A capped column's size also comes only from
    // a length-only read: no function or aggregate receives its value, or a
    // value computed from it, as any argument, on any path; a function whose
    // argument count is unknown, or an aggregate with a negative count, fails. The
    // over-cap walk alone passes `root-length-cast`, since the WHERE clause of
    // Project fields already skips an over-cap row. Only the Tasks page may
    // sort (`OpenEphemeral`, `SorterOpen` or `Sort`), after the inventory has
    // sized the keys. Negative controls, each one replacement in a production
    // text, with the violation it must produce:
    // - `root-length-cast`: Project fields decides root by
    //   `length(CAST(root AS BLOB))`.
    // - `branch-length-cast`: the Task run decides branch the same way.
    // - `branch-or-typeof`: `OR typeof(branch)='text'` added to the branch
    //   size test of the Task run.
    // - `project-id-length-cast` and `project-id-or-typeof`: the same two
    //   mutations of the id CASE of the Projects page.
    // - `goals-key-cap-widened`: the Goals page key guard compares with
    //   `:key_cap+1`; a size test decides only against a bound parameter as
    //   bound, so the widened guard is walked both ways and its load reached.
    // - `project-exists-body` and `goal-flags-body`: `AND body<>''` added to
    //   the existence checks of a Project and of a Goal execution profile.
    // - `project-exists-version`: `AND version>=1` added to the existence
    //   check of a Project, which must read only the id index (a column
    //   stored after a large root would load overflow pages).
    // - `project-exists-other-table`: the same check also probes `goals`;
    //   an index-only probe opens no table b-tree at all.
    // - `goal-authority-version`: `AND version=1` added to the Goal
    //   authority existence check, which is index-only like the Project's.
    // - `goal-body-unguarded`: Goal body selects `body` without its CASE.
    // - `projects-root-guard-dropped`: the Projects page decides version
    //   without `octet_length(root)<=:root_cap`.
    // - `inventory-order-by-id`: the Task inventory sorts by the key value.
    // - `inventory-order-by-size`: the Task inventory sorts by `key_bytes`,
    //   its sizes only, and fails by the sort itself.
    // - `projects-id-root-cap`, `goals-key-project`: a key guard compares
    //   with the cap of another column, or with a parameter that is no cap.
    // - `goals-key-cap-cast-text`: the cap is compared as text.
    // - `goals-key-size-sign`, `goals-key-size-twice`: the guard compares a
    //   function of the size, or the size of the size.
    // - `goals-key-cap-left-widened`: the cap on the left, plus one. The
    //   same guard with the cap on the left as bound passes.
    // - `task-body-cap-*`: the declaration names a parameter the statement
    //   lacks, a name of the wrong form, no cap, or a column no guard names.
    // - `task-body-computed`: Task body passes `body || ''` to `instr`.
    // - `task-body-aggregate`: Task body takes `max` of its guarded `body`.
    #[test]
    fn t_a_work_bytecode_reads_sizes_before_values() {
        let goals = Scope::Goals(ProjectId(Uuid::nil()));
        let tasks = Scope::Tasks(ProjectId(Uuid::nil()), GoalId(Uuid::nil()));
        let mut probes = Vec::new();
        for after in [false, true] {
            probes.push(Probe {
                guarded: &[("id", &["id"]), ("version", &["id", "root"])],
                sized_only: &["root", "body"],
                caps: &[("id", ":key_cap"), ("root", ":root_cap")],
                ..Probe::new("Projects page", Scope::Projects.scan_sql(after), "projects")
            });
            probes.push(Probe {
                guarded: &[("id", &["id"]), ("version", &["id"])],
                sized_only: &["body"],
                caps: &[("id", ":key_cap")],
                ..Probe::new("Goals page", goals.scan_sql(after), "goals")
            });
            // The inventory sizes the Task keys before this scan sorts them.
            probes.push(Probe {
                guarded: &[("project_id", &["project_id"])],
                no_values: &["body"],
                sorts: true,
                caps: &[("project_id", ":key_cap")],
                ..Probe::new("Tasks page", tasks.scan_sql(after), "tasks")
            });
        }
        probes.extend([
            Probe {
                no_values: &["root", "body"],
                index_only: true,
                ..Probe::new("Project exists", PROJECT_EXISTS_SQL, "projects")
            },
            Probe {
                guarded: &[("project_id", &["project_id"])],
                no_values: &["body"],
                caps: &[("project_id", "?3")],
                ..Probe::new("Goal cursor", GOAL_CURSOR_SQL, "goals")
            },
            Probe {
                guarded: &[
                    ("project_id", &["project_id"]),
                    ("goal_id", &["project_id", "goal_id"]),
                ],
                no_values: &["body"],
                caps: &[("project_id", "?4"), ("goal_id", "?4")],
                ..Probe::new("Task cursor", TASK_CURSOR_SQL, "tasks")
            },
            Probe {
                guarded: &[("root", &["root"]), ("body", &["root", "body"])],
                caps: &[("root", "?2"), ("body", "?3")],
                ..Probe::new("Project fields", PROJECT_FIELDS_SQL, "projects")
            },
            Probe {
                guarded: &[
                    ("project_id", &["project_id"]),
                    ("body", &["project_id", "body"]),
                ],
                caps: &[("project_id", "?4"), ("body", "?3")],
                ..Probe::new("Goal body", GOAL_BODY_SQL, "goals")
            },
            Probe {
                guarded: &[
                    ("project_id", &["project_id"]),
                    ("version", &["project_id"]),
                ],
                sized_only: &["body"],
                caps: &[("project_id", "?3")],
                ..Probe::new("Task Goal header", TASK_GOAL_SQL, "goals")
            },
            Probe {
                sized_only: &["id"],
                no_values: &["body"],
                ..Probe::new("Task inventory", TASK_INVENTORY_SQL, "tasks")
            },
            Probe {
                sized_only: &["body"],
                ..Probe::new("Task sizes", TASK_SIZES_SQL, "tasks")
            },
            Probe {
                guarded: &[("body", &["body"])],
                caps: &[("body", "?2")],
                ..Probe::new("Task body", TASK_BODY_SQL, "tasks")
            },
            Probe {
                no_values: &["project_id", "definition_sha256", "policy_sha256"],
                index_only: true,
                ..Probe::new("Goal authority flag", GOAL_FLAGS_SQL, "goal_authority")
            },
            Probe {
                no_values: &["project_id", "body"],
                index_only: true,
                ..Probe::new(
                    "Goal profile flag",
                    GOAL_FLAGS_SQL,
                    "goal_execution_profiles",
                )
            },
            Probe {
                guarded: &[("project_id", RUN_KEYS), ("state", RUN_STATE)],
                no_values: &["worktree", "branch", "body"],
                caps: GOAL_RUN_CAPS,
                ..Probe::new("Goal run", goal_run_sql(), "pipeline_runs")
            },
            Probe {
                guarded: &[
                    ("id", RUN_KEYS),
                    ("project_id", RUN_KEYS),
                    ("goal_id", RUN_KEYS),
                    ("state", RUN_STATE),
                    ("worktree", RUN_WORKTREE),
                    ("branch", RUN_BRANCH),
                ],
                no_values: &["body"],
                caps: TASK_RUN_CAPS,
                ..Probe::new("Task run", task_run_sql(), "pipeline_runs")
            },
            Probe {
                guarded: &[
                    ("kind", &["kind"]),
                    ("state", &["kind", "provider", "state"]),
                ],
                no_values: &["body"],
                caps: &[("kind", "?2"), ("provider", "?2"), ("state", "?2")],
                ..Probe::new("pipeline step", PIPELINE_STEP_SQL, "pipeline_steps")
            },
        ]);

        // Every SQL constant of the readers is among the probes.
        let constants = [
            ("PROJECT_EXISTS_SQL", PROJECT_EXISTS_SQL),
            ("GOAL_CURSOR_SQL", GOAL_CURSOR_SQL),
            ("TASK_CURSOR_SQL", TASK_CURSOR_SQL),
            ("PROJECT_FIELDS_SQL", PROJECT_FIELDS_SQL),
            ("GOAL_BODY_SQL", GOAL_BODY_SQL),
            ("TASK_GOAL_SQL", TASK_GOAL_SQL),
            ("TASK_INVENTORY_SQL", TASK_INVENTORY_SQL),
            ("TASK_SIZES_SQL", TASK_SIZES_SQL),
            ("TASK_BODY_SQL", TASK_BODY_SQL),
            ("GOAL_FLAGS_SQL", GOAL_FLAGS_SQL),
            ("PIPELINE_STEP_SQL", PIPELINE_STEP_SQL),
        ];
        let source = include_str!("cockpit.rs")
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap();
        for line in source.lines() {
            let Some((name, _)) = line
                .strip_prefix("const ")
                .and_then(|line| line.split_once(": &str"))
            else {
                continue;
            };
            if name.ends_with("_SQL") {
                assert!(
                    constants.iter().any(|(constant, _)| *constant == name),
                    "{name} is not explained"
                );
            }
        }
        for (name, sql) in constants {
            assert!(probes.iter().any(|probe| probe.sql == sql), "{name}");
        }

        let store = Store::memory().unwrap();
        let db = &store.connection;
        for probe in &probes {
            let found = violations(db, probe);
            assert!(found.is_empty(), "{}: {found:?}", probe.what);
        }

        // Negative controls: one replacement in the production text of a
        // probe, and the violation the check must report for it.
        let mutated = |name: &str, what: &str, (from, to): (&str, &str), expected: &str| {
            let mut mutant = probes
                .iter()
                .find(|probe| probe.what == what)
                .unwrap()
                .clone();
            assert_eq!(mutant.sql.matches(from).count(), 1, "{name}: {from}");
            mutant.sql = mutant.sql.replace(from, to);
            let found = violations(db, &mutant);
            assert!(
                found.iter().any(|found| found.starts_with(expected)),
                "{name}: {found:?}"
            );
        };
        mutated(
            "root-length-cast",
            "Project fields",
            (
                "CASE WHEN octet_length(root)<=?2 THEN root END",
                "CASE WHEN length(CAST(root AS BLOB))<=?2 THEN root END",
            ),
            "passes the value of root to a function",
        );
        mutated(
            "branch-length-cast",
            "Task run",
            (
                "octet_length(branch)<=:branch_cap",
                "length(CAST(branch AS BLOB))<=:branch_cap",
            ),
            "reads branch past the cap of branch",
        );
        mutated(
            "branch-or-typeof",
            "Task run",
            (
                "octet_length(branch)<=:branch_cap",
                "octet_length(branch)<=:branch_cap OR typeof(branch)='text'",
            ),
            "reads branch past the cap of branch",
        );
        mutated(
            "project-id-length-cast",
            "Projects page",
            (
                "CASE WHEN octet_length(id)<=:key_cap THEN id END",
                "CASE WHEN length(CAST(id AS BLOB))<=:key_cap THEN id END",
            ),
            "reads id past the cap of id",
        );
        mutated(
            "project-id-or-typeof",
            "Projects page",
            (
                "CASE WHEN octet_length(id)<=:key_cap THEN id END",
                "CASE WHEN octet_length(id)<=:key_cap OR typeof(id)='text' THEN id END",
            ),
            "reads id past the cap of id",
        );
        mutated(
            "goals-key-cap-widened",
            "Goals page",
            (
                "CASE WHEN octet_length(id)<=:key_cap THEN id END",
                "CASE WHEN octet_length(id)<=:key_cap+1 THEN id END",
            ),
            "reads id past the cap of id",
        );
        mutated(
            "project-exists-body",
            "Project exists",
            ("id=?1", "id=?1 AND body<>''"),
            "reads the value of body",
        );
        mutated(
            "project-exists-version",
            "Project exists",
            ("id=?1", "id=?1 AND version>=1"),
            "opens the table",
        );
        mutated(
            "project-exists-other-table",
            "Project exists",
            (
                "id=?1",
                "id=?1 AND NOT EXISTS(SELECT 1 FROM goals WHERE project_id=?1 AND version<1)",
            ),
            "opens the table",
        );
        mutated(
            "goal-authority-version",
            "Goal authority flag",
            (
                "FROM goal_authority WHERE goal_id=?1",
                "FROM goal_authority WHERE goal_id=?1 AND version=1",
            ),
            "opens the table",
        );
        mutated(
            "goal-flags-body",
            "Goal profile flag",
            (
                "FROM goal_execution_profiles WHERE goal_id=?1",
                "FROM goal_execution_profiles WHERE goal_id=?1 AND body<>''",
            ),
            "reads the value of body",
        );
        mutated(
            "goal-body-unguarded",
            "Goal body",
            ("CASE WHEN octet_length(body)<=?3 THEN body END", "body"),
            "reads body past the cap of body",
        );
        mutated(
            "projects-root-guard-dropped",
            "Projects page",
            ("AND octet_length(root)<=:root_cap", ""),
            "reads version past the cap of root",
        );
        mutated(
            "inventory-order-by-id",
            "Task inventory",
            ("LIMIT ?2", "ORDER BY id LIMIT ?2"),
            "reads the value of id",
        );
        mutated(
            "inventory-order-by-size",
            "Task inventory",
            ("LIMIT ?2", "ORDER BY key_bytes LIMIT ?2"),
            "sorts",
        );
        // A value computed from the loaded value, or the value itself, given
        // to a function or an aggregate: reported at that instruction.
        let reported_at = |name: &str,
                           what: &str,
                           (from, to): (&str, &str),
                           expected: &str,
                           at_op: &dyn Fn(&[Op], usize) -> bool| {
            let mut mutant = probes
                .iter()
                .find(|probe| probe.what == what)
                .unwrap()
                .clone();
            assert_eq!(mutant.sql.matches(from).count(), 1, "{name}: {from}");
            mutant.sql = mutant.sql.replace(from, to);
            let (ops, _) = explain(db, &mutant.sql);
            let found = violations(db, &mutant);
            assert!(
                found.iter().any(|found| {
                    found
                        .strip_prefix(expected)
                        .and_then(|rest| rest.strip_prefix(" at "))
                        .and_then(|at| at.parse::<usize>().ok())
                        .is_some_and(|at| at < ops.len() && at_op(&ops, at))
                }),
                "{name}: {found:?}"
            );
        };
        let body_guard = "CASE WHEN octet_length(body)<=?2 THEN body END";
        reported_at(
            "task-body-computed",
            "Task body",
            (
                body_guard,
                "CASE WHEN octet_length(body)<=?2 THEN instr(body || '', 'x') END",
            ),
            "passes the value of body to a function",
            &|ops, at| {
                // An argument of the reported `instr` was last written,
                // before it, by a `Concat`, and an input of that `Concat`,
                // before the `Concat`, by a load of the content of `body`.
                let reads = column_reads(db, ops);
                let last = |register: i64, before: usize| {
                    ops[..before].iter().rposition(|op| {
                        writes(op)
                            .unwrap_or_default()
                            .iter()
                            .any(|(write, _)| *write == register)
                    })
                };
                let from_body = |register: i64, before: usize| {
                    last(register, before).is_some_and(|load| {
                        reads.iter().any(|read| {
                            read.at == load
                                && read.table == "tasks"
                                && read.column == "body"
                                && !read.sized
                                && read.register == register
                        })
                    })
                };
                let op = &ops[at];
                matches!(op.opcode.as_str(), "Function" | "PureFunc")
                    && op.function() == Some("instr")
                    && (op.p2..op.p2 + op.arguments().unwrap_or(0)).any(|register| {
                        last(register, at).is_some_and(|written| {
                            let concat = &ops[written];
                            concat.opcode == "Concat"
                                && concat.p3 == register
                                && (from_body(concat.p1, written) || from_body(concat.p2, written))
                        })
                    })
            },
        );
        let aggregated = format!("max({body_guard})");
        reported_at(
            "task-body-aggregate",
            "Task body",
            (body_guard, aggregated.as_str()),
            "passes the value of body to an aggregate",
            &|ops, at| ops[at].opcode == "AggStep",
        );
        // A size test decides only against the cap declared for its column,
        // as a number, of one `octet_length` of a length-only read.
        let id_guard = "CASE WHEN octet_length(id)<=:key_cap THEN id END";
        for (name, what, to) in [
            (
                "projects-id-root-cap",
                "Projects page",
                "CASE WHEN octet_length(id)<=:root_cap THEN id END",
            ),
            (
                "goals-key-project",
                "Goals page",
                "CASE WHEN octet_length(id)<=:project THEN id END",
            ),
            (
                "goals-key-cap-cast-text",
                "Goals page",
                "CASE WHEN octet_length(id)<=CAST(:key_cap AS TEXT) THEN id END",
            ),
            (
                "goals-key-size-sign",
                "Goals page",
                "CASE WHEN sign(octet_length(id))<=:key_cap THEN id END",
            ),
            (
                "goals-key-size-twice",
                "Goals page",
                "CASE WHEN octet_length(octet_length(id))<=:key_cap THEN id END",
            ),
            (
                "goals-key-cap-left-widened",
                "Goals page",
                "CASE WHEN :key_cap+1>=octet_length(id) THEN id END",
            ),
        ] {
            mutated(name, what, (id_guard, to), "reads id past the cap of id");
        }
        // The cap on the left decides as well.
        let mut kept = probes
            .iter()
            .find(|probe| probe.what == "Goals page")
            .unwrap()
            .clone();
        assert_eq!(kept.sql.matches(id_guard).count(), 1, "goals-key-cap-left");
        kept.sql = kept
            .sql
            .replace(id_guard, "CASE WHEN :key_cap>=octet_length(id) THEN id END");
        let found = violations(db, &kept);
        assert!(found.is_empty(), "goals-key-cap-left: {found:?}");
        // Declarations of the caps.
        let declared =
            |name: &str, caps: &'static [(&'static str, &'static str)], expected: &str| {
                let mut mutant = probes
                    .iter()
                    .find(|probe| probe.what == "Task body")
                    .unwrap()
                    .clone();
                mutant.caps = caps;
                let found = violations(db, &mutant);
                assert!(
                    found.iter().any(|found| found.starts_with(expected)),
                    "{name}: {found:?}"
                );
            };
        declared(
            "task-body-cap-missing",
            &[("body", "?9")],
            "declares the cap ?9 the statement does not have",
        );
        declared(
            "task-body-cap-bad-name",
            &[("body", "2")],
            "declares the cap 2 of body without : or ?",
        );
        declared("task-body-cap-undeclared", &[], "declares no cap for body");
        declared(
            "task-body-cap-stale-column",
            &[("body", "?2"), ("id", "?2")],
            "declares a cap for id, which no guard names",
        );
        declared(
            "task-body-cap-twice",
            &[("body", "?2"), ("body", "?2")],
            "declares more than one cap for body",
        );
        // A comparison jumps when `r[P3] <op> r[P1]`: SQLite codes the left
        // operand of `<op>` (or of its negation) in P3 and the right in P1.
        for (op, same, negation) in [
            ("<", "Lt", "Ge"),
            ("<=", "Le", "Gt"),
            (">", "Gt", "Le"),
            (">=", "Ge", "Lt"),
            ("=", "Eq", "Ne"),
            ("<>", "Ne", "Eq"),
        ] {
            let (ops, _) = explain(db, &format!("SELECT 1 WHERE ?1 {op} ?2"));
            let loads = |number: i64| {
                ops.iter()
                    .find(|load| load.opcode == "Variable" && load.p1 == number)
                    .map(|load| load.p2)
                    .unwrap()
            };
            let compare = ops
                .iter()
                .find(|compare| COMPARE_JUMPS.contains(&compare.opcode.as_str()))
                .unwrap();
            assert!(
                [same, negation].contains(&compare.opcode.as_str()),
                "{op}: {}",
                compare.opcode
            );
            assert_eq!((compare.p3, compare.p1), (loads(1), loads(2)), "{op}");
        }
        // The affinity mask and the TEXT affinity match the SQLite built in.
        let comparison = |sql: &str| {
            let (ops, _) = explain(db, sql);
            let compare = ops
                .iter()
                .find(|op| COMPARE_JUMPS.contains(&op.opcode.as_str()))
                .unwrap();
            compare.p5 & SQLITE_AFF_MASK
        };
        assert_eq!(
            comparison("SELECT 1 FROM projects WHERE octet_length(id)<=CAST(?1 AS TEXT)"),
            SQLITE_AFF_TEXT
        );
        assert_ne!(
            comparison("SELECT 1 FROM projects WHERE octet_length(id)<=?1"),
            SQLITE_AFF_TEXT
        );
        // `Concat` computes P3 from the registers P1 and P2, which hold its
        // operands, and the result row reads P3.
        let (ops, _) = explain(db, "SELECT ?1 || ?2");
        let loads = |number: i64| {
            ops.iter()
                .find(|load| load.opcode == "Variable" && load.p1 == number)
                .map(|load| load.p2)
                .unwrap()
        };
        let concat = ops.iter().find(|op| op.opcode == "Concat").unwrap();
        let mut inputs = [concat.p1, concat.p2];
        inputs.sort_unstable();
        let mut operands = [loads(1), loads(2)];
        operands.sort_unstable();
        assert_eq!(inputs, operands, "Concat inputs");
        assert!(!operands.contains(&concat.p3), "Concat output");
        let row = ops.iter().find(|op| op.opcode == "ResultRow").unwrap();
        assert!(
            (row.p1..row.p1 + row.p2).contains(&concat.p3),
            "the row reads the Concat output"
        );
        // An aggregate's `AggStep` takes P5 arguments, from P2 on: the last
        // write before it of each register of `P2 .. P2 + P5` is the load of
        // its argument, in order, and the registers just outside hold none.
        let column = |name: &str| -> i64 {
            db.query_row(
                "SELECT cid FROM pragma_table_info('tasks') WHERE name=?1",
                [name],
                |row| row.get(0),
            )
            .unwrap()
        };
        for (sql, arguments) in [
            ("SELECT count(*) FROM tasks WHERE id=?1", vec![]),
            ("SELECT max(body) FROM tasks WHERE id=?1", vec!["body"]),
            (
                "SELECT group_concat(goal_id, body) FROM tasks WHERE id=?1",
                vec!["goal_id", "body"],
            ),
        ] {
            let (ops, _) = explain(db, sql);
            let at = ops
                .iter()
                .position(|op| op.opcode == "AggStep")
                .unwrap_or_else(|| panic!("{sql}: no AggStep"));
            let aggregate = &ops[at];
            let loaded = |register: i64| {
                ops[..at]
                    .iter()
                    .rev()
                    .find(|op| {
                        writes(op)
                            .unwrap_or_default()
                            .iter()
                            .any(|(written, _)| *written == register)
                    })
                    .filter(|op| op.opcode == "Column")
                    .map(|op| op.p2)
            };
            let count = i64::try_from(arguments.len()).unwrap();
            assert_eq!(aggregate.p5, count, "{sql}");
            for (offset, name) in (0..).zip(&arguments) {
                assert_eq!(
                    loaded(aggregate.p2 + offset),
                    Some(column(name)),
                    "{sql}: argument {offset}"
                );
            }
            for outside in [aggregate.p2 - 1, aggregate.p2 + count] {
                let columns: Vec<i64> = arguments.iter().map(|name| column(name)).collect();
                assert!(
                    loaded(outside).is_none_or(|read| !columns.contains(&read)),
                    "{sql}: register {outside} holds an argument"
                );
            }
        }
    }

    fn synthetic(opcode: &str, p1: i64, p2: i64, p3: i64) -> Op {
        Op {
            opcode: opcode.into(),
            p1,
            p2,
            p3,
            p4: None,
            p5: 0,
        }
    }

    fn registers(of: &[i64]) -> Registers {
        of.iter().copied().collect()
    }

    // T-A-WORK walk rules, on programs built by hand: each case is paired
    // with one that differs in the single point the rule decides.
    #[test]
    fn t_a_work_walk_decides_size_tests_only_against_caps() {
        // Each opcode is on exactly one write list and one flow list:
        // `writes` adds up the write lists an opcode is on, and `decide`
        // takes the first jump list it is on. Checked first, so a list
        // error is named before any rule it breaks.
        fn twice(all: &[&'static str]) -> std::collections::BTreeSet<&'static str> {
            all.iter()
                .copied()
                .filter(|opcode| all.iter().filter(|other| *other == opcode).count() > 1)
                .collect()
        }
        let classes = [
            NO_WRITES, OVER_P1, OVER_P2, OVER_P3, REWRITE_P1, REWRITE_P3, WRITES_OWN,
        ]
        .concat();
        let twice_written = twice(&classes);
        assert!(
            twice_written.is_empty(),
            "on more than one write list: {twice_written:?}"
        );
        let flows_lists = [
            NEXT_ONLY,
            &COMPARE_JUMPS[..],
            &TEST_JUMPS[..],
            OTHER_JUMPS,
            SPECIAL_FLOW,
        ]
        .concat();
        let twice_flowing = twice(&flows_lists);
        assert!(
            twice_flowing.is_empty(),
            "on more than one flow list: {twice_flowing:?}"
        );
        // An opcode that carries a value into a register overwrites it, and
        // each overwrite of P3 or P2 is put on exactly one side: carries the
        // value of an input, or carries none.
        for (computes, fresh, overwrites) in [
            (COMPUTES_P3, FRESH_P3, OVER_P3),
            (COMPUTES_P2, FRESH_P2, OVER_P2),
        ] {
            for opcode in computes.iter().chain(fresh) {
                assert!(
                    overwrites.contains(opcode),
                    "{opcode} carries into a register it does not overwrite"
                );
            }
            for opcode in overwrites {
                let sides = [computes, fresh]
                    .iter()
                    .filter(|side| side.contains(opcode))
                    .count();
                assert!(
                    sides == 1,
                    "{opcode} is on {sides} of the carry lists of its overwrite"
                );
            }
        }

        // A comparison jumps when `r[P3] <op> r[P1]`; the size is larger.
        // (opcode, jumps with the size in P3, jumps with the size in P1)
        let truth = [
            ("Lt", false, true),
            ("Le", false, true),
            ("Gt", true, false),
            ("Ge", true, false),
            ("Eq", false, false),
            ("Ne", true, true),
        ];
        for (opcode, size_in_p3, size_in_p1) in truth {
            for (p1, p3, jumps) in [(1, 2, size_in_p3), (2, 1, size_in_p1)] {
                let op = synthetic(opcode, p1, 9, p3);
                let holds = Holds {
                    size: registers(&[2]),
                    cap: registers(&[1]),
                    ..Holds::default()
                };
                assert_eq!(decide(&op, &holds, true), Some(jumps), "{opcode} {p1} {p3}");
                assert_eq!(decide(&op, &holds, false), None, "{opcode} not over");
                let uncapped = Holds {
                    cap: Registers::new(),
                    ..holds.clone()
                };
                assert_eq!(decide(&op, &uncapped, true), None, "{opcode} no cap");
                let length = Holds {
                    size: Registers::new(),
                    length: registers(&[2]),
                    ..holds.clone()
                };
                assert_eq!(decide(&op, &length, true), None, "{opcode} length");
            }
        }
        // A text comparison is not decided; blob and numeric ones are.
        let holds = Holds {
            size: registers(&[2]),
            cap: registers(&[1]),
            ..Holds::default()
        };
        for (p5, decided) in [
            (SQLITE_AFF_TEXT, None),
            (SQLITE_AFF_TEXT | SQLITE_JUMPIFNULL, None),
            (0x41, Some(true)),
            (0x43, Some(true)),
            (0x43 | SQLITE_JUMPIFNULL, Some(true)),
        ] {
            let op = Op {
                p5,
                ..synthetic("Gt", 1, 9, 2)
            };
            assert_eq!(decide(&op, &holds, true), decided, "{p5:#x}");
        }

        let caps = registers(&[3]);
        let run = |op: &Op, before: &Holds| step(op, None, "x", &caps, before);
        // Every mark on each of `of`.
        let all = |of: &[i64]| Holds {
            length: registers(of),
            size: registers(of),
            null: registers(of),
            value: registers(of),
            cap: registers(of),
        };
        let with = |mut holds: Holds, value: &[i64], null: &[i64]| {
            holds.value.extend(value);
            holds.null.extend(null);
            holds
        };
        // Only the declared cap parameter holds the cap; another one
        // overwrites what its register held.
        let after = run(&synthetic("Variable", 3, 5, 0), &Holds::default());
        assert!(
            after
                == Holds {
                    cap: registers(&[5]),
                    ..Holds::default()
                },
            "Variable of the cap parameter"
        );
        let after = run(&synthetic("Variable", 4, 5, 0), &Holds::default());
        assert!(after == Holds::default());
        let after = run(&synthetic("Variable", 4, 5, 0), &all(&[4, 5, 6]));
        assert!(after == all(&[4, 6]));
        // Paths that meet keep a length, size, NULL or cap only if both
        // hold it, and a value if either does.
        let joined = all(&[5]).join(&with(Holds::default(), &[7], &[]));
        assert!(joined == with(Holds::default(), &[5, 7], &[]));
        // Copy writes P3 + 1 registers and SCopy and IntCopy one, each with
        // what its source holds (nothing, for an empty source).
        let before = with(all(&[5, 6, 7, 10]), &[11], &[]);
        let after = run(&synthetic("Copy", 10, 5, 1), &before);
        assert!(after == with(all(&[5, 7, 10]), &[6, 11], &[]), "Copy");
        for opcode in ["SCopy", "IntCopy"] {
            let after = run(&synthetic(opcode, 10, 5, 1), &before);
            assert!(after == before, "{opcode}");
            let after = run(&synthetic(opcode, 11, 5, 0), &before);
            assert!(
                after == with(all(&[6, 7, 10]), &[5, 11], &[]),
                "{opcode} of a value"
            );
            let after = run(&synthetic(opcode, 12, 5, 0), &before);
            assert!(
                after == with(all(&[6, 7, 10]), &[11], &[]),
                "{opcode} from nothing"
            );
        }
        // An overwrite clears everything of its register only.
        let after = run(&synthetic("Integer", 0, 5, 0), &all(&[4, 5, 6]));
        assert!(after == all(&[4, 6]));
        // A computed value holds a loaded value of either input, and no
        // other mark; one from inputs without a value holds nothing. Listed
        // here, not taken from `COMPUTES_P3` and `COMPUTES_P2`, so an opcode
        // dropped from those fails its own case.
        let marks = Holds {
            length: registers(&[1, 2]),
            size: registers(&[1, 2]),
            null: registers(&[1, 2]),
            cap: registers(&[1, 2]),
            ..Holds::default()
        };
        let mut joined = marks.clone();
        joined.cap.extend([7]);
        joined.null.extend([7]);
        for (opcode, inputs) in [
            ("Add", &[1, 2][..]),
            ("And", &[1, 2]),
            ("BitAnd", &[1, 2]),
            ("BitOr", &[1, 2]),
            ("Concat", &[1, 2]),
            ("Divide", &[1, 2]),
            ("Multiply", &[1, 2]),
            ("Or", &[1, 2]),
            ("Remainder", &[1, 2]),
            ("ShiftLeft", &[1, 2]),
            ("ShiftRight", &[1, 2]),
            ("Subtract", &[1, 2]),
            ("BitNot", &[1]),
            ("Not", &[1]),
        ] {
            let op = if inputs.len() == 2 {
                synthetic(opcode, 1, 2, 7)
            } else {
                synthetic(opcode, 1, 7, 0)
            };
            // The output's old marks go, a value included.
            let before = with(joined.clone(), &[7], &[]);
            assert!(run(&op, &before) == marks, "{opcode} without a value");
            // A value in an input is carried to an output that held none;
            // its other marks are not.
            for input in inputs {
                let before = with(joined.clone(), &[*input], &[]);
                assert!(
                    run(&op, &before) == with(marks.clone(), &[*input, 7], &[]),
                    "{opcode} of a value in {input}"
                );
            }
            // The output may be an input, each in turn: with a value in none,
            // either or both of the inputs, the output holds a value if any
            // input did, and no other mark; a value in the other input stays.
            for input in inputs {
                let op = if inputs.len() == 2 {
                    synthetic(opcode, 1, 2, *input)
                } else {
                    synthetic(opcode, 1, *input, 0)
                };
                let mut rest = marks.clone();
                for set in [
                    &mut rest.length,
                    &mut rest.size,
                    &mut rest.null,
                    &mut rest.cap,
                ] {
                    set.remove(input);
                }
                for value in [&[][..], &[1], &[2], &[1, 2]] {
                    if !value.iter().all(|register| inputs.contains(register)) {
                        continue;
                    }
                    let mut expected = with(rest.clone(), value, &[]);
                    if !value.is_empty() {
                        expected.value.insert(*input);
                    }
                    assert!(
                        run(&op, &with(marks.clone(), value, &[])) == expected,
                        "{opcode} into its input {input}, values in {value:?}"
                    );
                }
            }
        }
        // A plain overwrite or a comparison result carries nothing.
        let after = run(
            &synthetic("Integer", 1, 7, 0),
            &with(Holds::default(), &[1], &[]),
        );
        assert!(after == with(Holds::default(), &[1], &[]), "Integer");
        let after = run(&synthetic("ZeroOrNull", 1, 7, 2), &all(&[1, 2, 7]));
        // Its output loses every old mark, and gets none of its inputs'.
        assert!(after == all(&[1, 2]), "ZeroOrNull");
        // An in-place change, or a write on some paths, keeps only the value.
        for op in [
            synthetic("Cast", 5, 0, 0),
            synthetic("MustBeInt", 5, 0, 0),
            synthetic("IfNullRow", 0, 0, 5),
        ] {
            let after = run(&op, &all(&[4, 5, 6]));
            assert!(after == with(all(&[4, 6]), &[5], &[]), "{}", op.opcode);
        }
        let after = run(&synthetic("RowSetRead", 5, 0, 6), &all(&[4, 5, 6, 7]));
        assert!(after == with(all(&[4, 7]), &[5, 6], &[]), "RowSetRead");
        // Range writes.
        let after = run(&synthetic("Affinity", 5, 2, 0), &all(&[4, 5, 6, 7]));
        assert!(after == with(all(&[4, 7]), &[5, 6], &[]), "Affinity");
        let after = run(&synthetic("MakeRecord", 5, 2, 9), &all(&[4, 5, 6, 7, 9]));
        assert!(after == with(all(&[4, 7]), &[5, 6], &[]), "MakeRecord");
        let after = run(&synthetic("Null", 0, 5, 0), &all(&[4, 5, 6]));
        assert!(after == with(all(&[4, 6]), &[], &[5]), "Null P3 = 0");
        let after = run(&synthetic("Null", 0, 5, 7), &all(&[4, 5, 6, 7, 8]));
        assert!(after == with(all(&[4, 8]), &[], &[5, 6, 7]), "Null P3 = 7");
        let after = run(&synthetic("BeginSubrtn", 0, 5, 7), &all(&[4, 5, 6, 7, 8]));
        assert!(after == all(&[4, 8]), "BeginSubrtn");
        // A `Column` of the capped column yields its length (length flag) or
        // its value (no flag); a `typeof()` read, or another column, neither.
        let column = |name: &str, sized: bool, bytes: bool| {
            let read = ColumnRead {
                at: 0,
                table: String::from("tasks"),
                column: String::from(name),
                sized,
                bytes,
                register: 5,
            };
            step(
                &synthetic("Column", 0, 0, 5),
                Some(&read),
                "x",
                &caps,
                &all(&[4, 5, 6]),
            )
        };
        let mut length = all(&[4, 6]);
        length.length.insert(5);
        assert!(column("x", true, true) == length, "length");
        assert!(column("x", true, false) == all(&[4, 6]), "typeof");
        assert!(
            column("x", false, false) == with(all(&[4, 6]), &[5], &[]),
            "value"
        );
        assert!(column("y", false, false) == all(&[4, 6]), "another column");

        // Only one octet_length of a length-only read is a size, from a
        // `Function` or a `PureFunc`.
        let call = |opcode: &str, name: &str| Op {
            p4: Some(String::from(name)),
            ..synthetic(opcode, 0, 1, 2)
        };
        let function = |name: &str| call("Function", name);
        let length = Holds {
            length: registers(&[1]),
            ..Holds::default()
        };
        let size = Holds {
            size: registers(&[1]),
            ..Holds::default()
        };
        for opcode in ["Function", "PureFunc"] {
            assert!(
                run(&call(opcode, "octet_length(1)"), &length)
                    .size
                    .contains(&2),
                "{opcode}"
            );
            assert!(
                !run(&call(opcode, "sign(1)"), &length).size.contains(&2),
                "{opcode} sign"
            );
            assert!(
                !run(&call(opcode, "octet_length(1)"), &size)
                    .size
                    .contains(&2),
                "{opcode} twice"
            );
        }

        // A subroutine's writes reach the address after its Gosub.
        let subroutine = |writes: i64| {
            vec![
                synthetic("Init", 0, 1, 0),
                synthetic("Variable", 3, 5, 0),
                synthetic("Gosub", 9, 5, 0),
                synthetic("Le", 5, 4, 6),
                synthetic("Halt", 0, 0, 0),
                synthetic("Integer", 0, writes, 0),
                synthetic("Return", 9, 0, 0),
            ]
        };
        let at_compare = |ops: &[Op]| {
            walk(ops, &[], "tasks", "x", &caps, true)
                .get(&3)
                .cloned()
                .expect("the compare after the subroutine is reached")
        };
        assert!(!at_compare(&subroutine(5)).cap.contains(&5));
        assert!(at_compare(&subroutine(7)).cap.contains(&5));
        // A Gosub goes only to its subroutine. Its Return goes on after
        // every Gosub of the same register, not of another, and to the next
        // address when the subroutine was entered in line (P3).
        let calls = |p3: i64| {
            vec![
                synthetic("Init", 0, 1, 0),
                synthetic("Gosub", 9, 6, 0),
                synthetic("Halt", 0, 0, 0),
                synthetic("Gosub", 9, 6, 0),
                synthetic("Halt", 0, 0, 0),
                synthetic("Gosub", 8, 6, 0),
                synthetic("Return", 9, 0, p3),
                synthetic("Halt", 0, 0, 0),
            ]
        };
        assert_eq!(successors(&calls(0), 1, None), vec![6], "Gosub");
        assert_eq!(successors(&calls(0), 6, None), vec![2, 4], "Return");
        assert_eq!(
            successors(&calls(1), 6, None),
            vec![7, 2, 4],
            "Return in line"
        );

        // Every opcode the walk knows has a write class and a flow class,
        // and each opcode `writes`, `successors` or `decide` handles by name
        // has its arm (an opcode of `WRITES_OWN` without one is unknown, one
        // of `SPECIAL_FLOW`, `COMPARE_JUMPS` or `TEST_JUMPS` without one
        // panics).
        let written: std::collections::BTreeSet<&str> = classes.iter().copied().collect();
        let flowing: std::collections::BTreeSet<&str> = flows_lists.iter().copied().collect();
        assert!(
            written == flowing,
            "{:?}",
            written.symmetric_difference(&flowing).collect::<Vec<_>>()
        );
        for opcode in &written {
            assert!(writes(&synthetic(opcode, 0, 0, 0)).is_some(), "{opcode}");
        }
        for opcode in SPECIAL_FLOW {
            successors(&[synthetic(opcode, 0, 0, 0)], 0, None);
        }
        for opcode in COMPARE_JUMPS.iter().chain(&TEST_JUMPS) {
            decide(&synthetic(opcode, 0, 0, 0), &Holds::default(), false);
        }

        // The checks every probe runs, guarded columns or not, at every
        // address, reached or not.
        let store = Store::memory().unwrap();
        let db = &store.connection;
        let unguarded = Probe::new("synthetic", "", "tasks");
        let program = |middle: Op| {
            vec![
                synthetic("Init", 0, 1, 0),
                middle,
                synthetic("Halt", 0, 0, 0),
            ]
        };
        let skipped = |middle: Op| {
            vec![
                synthetic("Init", 0, 2, 0),
                middle,
                synthetic("Halt", 0, 0, 0),
            ]
        };
        let reports = |ops: &[Op], expected: &str| {
            program_violations(db, &unguarded, ops, &[])
                .iter()
                .any(|found| found.starts_with(expected))
        };
        for ops in [
            program(synthetic("Frobnicate", 0, 0, 0)),
            skipped(synthetic("Frobnicate", 0, 0, 0)),
        ] {
            assert!(reports(&ops, "unknown opcode Frobnicate"));
        }
        // `RowData` loads a whole record past every `Column`: not accepted.
        assert!(reports(
            &program(synthetic("RowData", 0, 5, 0)),
            "unknown opcode RowData"
        ));
        let found = program_violations(db, &unguarded, &program(synthetic("Noop", 0, 0, 0)), &[]);
        assert!(found.is_empty(), "{found:?}");
        for p4 in [None, Some("instr"), Some("instr(x)"), Some("printf(-1)")] {
            let op = Op {
                p4: p4.map(String::from),
                ..synthetic("Function", 0, 1, 2)
            };
            assert!(
                reports(&program(op.clone()), "cannot read the arguments"),
                "{p4:?}"
            );
            assert!(
                reports(&skipped(op), "cannot read the arguments"),
                "{p4:?} skipped"
            );
        }
        let found = program_violations(db, &unguarded, &program(function("random(0)")), &[]);
        assert!(found.is_empty(), "{found:?}");
        // A Return that no Gosub enters ends a path unknown.
        assert!(reports(
            &program(synthetic("Return", 9, 0, 0)),
            "return without a gosub at 1"
        ));
        assert!(!reports(
            &program(synthetic("Return", 9, 0, 1)),
            "return without a gosub"
        ));
        let called = |register: i64| {
            vec![
                synthetic("Init", 0, 1, 0),
                synthetic("Gosub", register, 3, 0),
                synthetic("Halt", 0, 0, 0),
                synthetic("Return", 9, 0, 0),
            ]
        };
        assert!(
            reports(&called(8), "return without a gosub at 3"),
            "a gosub of another register"
        );
        assert!(!reports(&called(9), "return without a gosub"), "its gosub");

        let root: i64 = db
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name='tasks'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let index: i64 = db
            .query_row(
                "SELECT rootpage FROM sqlite_schema \
                 WHERE type='index' AND tbl_name='tasks' ORDER BY name LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let body: i64 = db
            .query_row(
                "SELECT cid FROM pragma_table_info('tasks') WHERE name='body'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        // A column of the table is one the walk can name.
        let reads_column = |column: i64| {
            vec![
                synthetic("Init", 0, 1, 0),
                synthetic("OpenRead", 0, root, 0),
                synthetic("Column", 0, column, 3),
                synthetic("Halt", 0, 0, 0),
            ]
        };
        assert!(reports(&reads_column(999), "cannot name the column at 2"));
        assert!(!reports(&reads_column(body), "cannot name the column"));
        // An index's expression column has no name; its rowid has one.
        db.execute("CREATE INDEX tasks_lower_id ON tasks(lower(id))", [])
            .unwrap();
        let expression: i64 = db
            .query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name='tasks_lower_id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let reads_index = |column: i64| {
            vec![
                synthetic("Init", 0, 1, 0),
                synthetic("OpenRead", 0, expression, 0),
                synthetic("Column", 0, column, 3),
                synthetic("Halt", 0, 0, 0),
            ]
        };
        assert!(
            reports(&reads_index(0), "cannot name the column at 2"),
            "expression"
        );
        assert!(!reports(&reads_index(1), "cannot name the column"), "rowid");
        let guarded = Probe {
            guarded: &[("body", &["body"])],
            caps: &[("body", "?1")],
            ..Probe::new("synthetic", "", "tasks")
        };
        let cap_names = [Some(String::from("?1"))];
        let guarded_reports = |ops: &[Op], expected: &str| {
            program_violations(db, &guarded, ops, &cap_names)
                .iter()
                .any(|found| found.starts_with(expected))
        };
        // A size test and the load it guards are of one row: one cursor on
        // the table, or an index cursor and the table cursor it moves.
        let opens = |second: Op, third: Op| {
            vec![
                synthetic("Init", 0, 1, 0),
                synthetic("OpenRead", 0, root, 0),
                second,
                third,
                synthetic("Halt", 0, 0, 0),
            ]
        };
        let more = "opens tasks with more than one cursor";
        let noop = || synthetic("Noop", 0, 0, 0);
        assert!(!guarded_reports(&opens(noop(), noop()), more), "one cursor");
        assert!(
            guarded_reports(&opens(synthetic("OpenRead", 1, root, 0), noop()), more),
            "two"
        );
        assert!(
            !guarded_reports(
                &opens(
                    synthetic("OpenRead", 1, index, 0),
                    synthetic("DeferredSeek", 1, 0, 0)
                ),
                more
            ),
            "an index and the table it moves"
        );
        assert!(
            guarded_reports(&opens(synthetic("OpenRead", 1, index, 0), noop()), more),
            "an index and the table apart"
        );
        assert!(
            !reports(&opens(synthetic("OpenRead", 1, root, 0), noop()), more),
            "no cap, no row to match"
        );
        // A pair counts only an index moving the table, and a pair with
        // another cursor, or two pairs, are more than one row.
        assert!(
            guarded_reports(
                &opens(
                    synthetic("OpenRead", 1, root, 0),
                    synthetic("DeferredSeek", 1, 0, 0)
                ),
                more
            ),
            "two tables tied"
        );
        let pair = |index_cursor: i64, table_cursor: i64| {
            [
                synthetic("OpenRead", table_cursor, root, 0),
                synthetic("OpenRead", index_cursor, index, 0),
                synthetic("DeferredSeek", index_cursor, 0, table_cursor),
            ]
        };
        let program_of = |parts: &[Op]| {
            let mut ops = vec![synthetic("Init", 0, 1, 0)];
            ops.extend_from_slice(parts);
            ops.push(synthetic("Halt", 0, 0, 0));
            ops
        };
        assert!(!guarded_reports(&program_of(&pair(1, 0)), more), "one pair");
        let mut parts = pair(1, 0).to_vec();
        parts.push(synthetic("OpenRead", 2, root, 0));
        assert!(
            guarded_reports(&program_of(&parts), more),
            "a pair and a table"
        );
        let mut parts = pair(1, 0).to_vec();
        parts.extend_from_slice(&pair(3, 2));
        assert!(guarded_reports(&program_of(&parts), more), "two pairs");
        // A cursor opened on two b-trees would name one's columns for the
        // other; reopened on the same one it is still one cursor.
        let twice = "opens cursor 0 on more than one b-tree";
        assert!(
            reports(
                &program_of(&[
                    synthetic("OpenRead", 0, index, 0),
                    synthetic("ReopenIdx", 0, expression, 0)
                ]),
                twice
            ),
            "reopened on another"
        );
        assert!(
            reports(
                &program_of(&[
                    synthetic("OpenRead", 0, root, 0),
                    synthetic("OpenEphemeral", 0, 2, 0)
                ]),
                twice
            ),
            "reused for a sorter"
        );
        assert!(
            !reports(
                &program_of(&[
                    synthetic("OpenRead", 0, index, 0),
                    synthetic("ReopenIdx", 0, index, 0)
                ]),
                "opens cursor"
            ),
            "reopened on the same"
        );
        // Every argument of a function, and no register past the last, is
        // checked for a loaded value.
        let passes = |opcode: &str, name: &str, first: i64| {
            let ops = vec![
                synthetic("Init", 0, 1, 0),
                synthetic("OpenRead", 0, root, 0),
                synthetic("Column", 0, body, 3),
                Op {
                    p4: Some(String::from(name)),
                    ..synthetic(opcode, 0, first, 4)
                },
                synthetic("Halt", 0, 0, 0),
            ];
            guarded_reports(&ops, "passes the value of body")
        };
        for opcode in ["Function", "PureFunc"] {
            assert!(
                passes(opcode, "instr(2)", 2),
                "{opcode}: the second argument"
            );
            assert!(!passes(opcode, "instr(2)", 1), "{opcode}: past the last");
            assert!(!passes(opcode, "instr(2)", 4), "{opcode}: before the first");
            assert!(!passes(opcode, "random(0)", 3), "{opcode}: no argument");
        }
        // A value computed from the loaded value is checked the same way;
        // one computed from other registers is not reported.
        let computed = |opcode: &str, inputs: (i64, i64)| {
            let ops = vec![
                synthetic("Init", 0, 1, 0),
                synthetic("OpenRead", 0, root, 0),
                synthetic("Column", 0, body, 3),
                synthetic("Concat", inputs.0, inputs.1, 6),
                Op {
                    p4: Some(String::from("instr(1)")),
                    ..synthetic(opcode, 0, 6, 7)
                },
                synthetic("Halt", 0, 0, 0),
            ];
            guarded_reports(&ops, "passes the value of body to a function at 4")
        };
        for opcode in ["Function", "PureFunc"] {
            assert!(computed(opcode, (3, 5)), "{opcode}: computed from P1");
            assert!(computed(opcode, (5, 3)), "{opcode}: computed from P2");
            assert!(!computed(opcode, (4, 5)), "{opcode}: computed from others");
        }
        // Every argument of an aggregate, and no register past the last, is
        // checked for a loaded or a computed value.
        let aggregate = |p2: i64, p5: i64, computes: bool| {
            let mut ops = vec![
                synthetic("Init", 0, 1, 0),
                synthetic("OpenRead", 0, root, 0),
                synthetic("Column", 0, body, 3),
            ];
            if computes {
                ops.push(synthetic("Concat", 3, 5, 6));
            }
            ops.push(Op {
                p5,
                ..synthetic("AggStep", 0, p2, 9)
            });
            ops.push(synthetic("Halt", 0, 0, 0));
            let at = ops.len() - 2;
            guarded_reports(
                &ops,
                &format!("passes the value of body to an aggregate at {at}"),
            )
        };
        assert!(aggregate(3, 1, false), "the only argument");
        assert!(aggregate(3, 2, false), "the first of two");
        assert!(aggregate(2, 2, false), "the second of two");
        assert!(!aggregate(1, 2, false), "past the last");
        assert!(!aggregate(4, 1, false), "before the first");
        assert!(!aggregate(3, 0, false), "no argument");
        assert!(!aggregate(5, 1, false), "an argument without a value");
        assert!(aggregate(6, 1, true), "a computed value");
        assert!(!aggregate(6, 1, false), "no computed value");
        // An aggregate with a negative count is reported in every probe, at
        // every address; the guarded walk takes it as one of no arguments,
        // so it adds no report of its own.
        let negative = vec![
            synthetic("Init", 0, 1, 0),
            synthetic("OpenRead", 0, root, 0),
            synthetic("Column", 0, body, 3),
            Op {
                p5: -1,
                ..synthetic("AggStep", 0, 3, 9)
            },
            synthetic("Halt", 0, 0, 0),
        ];
        assert!(guarded_reports(
            &negative,
            "cannot count the arguments of an aggregate at 3"
        ));
        assert!(!guarded_reports(
            &negative,
            "passes the value of body to an aggregate"
        ));
        let negative = Op {
            p5: -1,
            ..synthetic("AggStep", 0, 3, 9)
        };
        for ops in [program(negative.clone()), skipped(negative.clone())] {
            assert!(reports(
                &ops,
                "cannot count the arguments of an aggregate at 1"
            ));
        }
        assert!(
            !reports(
                &program(synthetic("AggStep", 0, 3, 9)),
                "cannot count the arguments"
            ),
            "no arguments"
        );
    }

    fn insert_run(
        db: &Connection,
        id: &str,
        task: Option<&str>,
        (goal, project): (&str, &str),
        epoch: u64,
        location: Option<(&str, &str)>,
    ) {
        db.execute(
            "INSERT INTO pipeline_runs VALUES(?1,?2,?3,?4,?5,?6,1,'running',0,?7,?7,?8,?9,
              json_object('id',?1,'version',1,'state','running','epoch',?6))",
            params![
                id,
                if task.is_some() { "task" } else { "goal" },
                task,
                goal,
                project,
                epoch,
                "a".repeat(40),
                location.map(|(worktree, _)| worktree),
                location.map(|(_, branch)| branch),
            ],
        )
        .unwrap();
    }

    fn rust_tokens(source: &str) -> Vec<String> {
        let mut chars = source.chars().peekable();
        let mut tokens = Vec::new();
        while let Some(ch) = chars.next() {
            if ch.is_whitespace() {
                continue;
            }
            if ch == '/' && chars.next_if_eq(&'/').is_some() {
                for ch in chars.by_ref() {
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }
            if ch == '/' && chars.next_if_eq(&'*').is_some() {
                let mut depth = 1;
                while depth > 0 {
                    match chars.next().expect("closed Rust comment") {
                        '/' if chars.next_if_eq(&'*').is_some() => depth += 1,
                        '*' if chars.next_if_eq(&'/').is_some() => depth -= 1,
                        _ => {}
                    }
                }
                continue;
            }
            if ch == '"' {
                while let Some(ch) = chars.next() {
                    if ch == '"' {
                        break;
                    }
                    if ch == '\\' {
                        chars.next();
                    }
                }
                tokens.push(String::from("\"\""));
                continue;
            }
            if ch == '\'' {
                // Skip character literals, retaining the names of lifetimes.
                let mut preview = chars.clone();
                if preview.next() == Some('\\') {
                    preview.next();
                }
                if preview.next() == Some('\'') {
                    chars = preview;
                    tokens.push(String::from("''"));
                    continue;
                }
            }
            let mut token = String::from(ch);
            if ch.is_alphanumeric() || ch == '_' {
                while let Some(ch) = chars.next_if(|ch| ch.is_alphanumeric() || *ch == '_') {
                    token.push(ch);
                }
            } else if (ch == ':' && chars.next_if_eq(&':').is_some())
                || (ch == '!' && chars.next_if_eq(&'=').is_some())
            {
                token.push(if ch == ':' { ':' } else { '=' });
            }
            tokens.push(token);
        }
        tokens
    }

    fn use_paths(
        tokens: &[String],
        offset: &mut usize,
        mut path: Vec<String>,
        output: &mut Vec<(String, String)>,
    ) {
        loop {
            let token = &tokens[*offset];
            *offset += 1;
            if token == "{" {
                loop {
                    use_paths(tokens, offset, path.clone(), output);
                    let delimiter = &tokens[*offset];
                    *offset += 1;
                    match delimiter.as_str() {
                        "}" => return,
                        "," if tokens[*offset] == "}" => {
                            *offset += 1;
                            return;
                        }
                        "," => {}
                        _ => panic!("bad use delimiter {delimiter}"),
                    }
                }
            }
            if token != "self" || path.is_empty() {
                path.push(token.clone());
            }
            if tokens[*offset] != "::" {
                break;
            }
            *offset += 1;
        }
        let alias = if tokens[*offset] == "as" {
            *offset += 2;
            tokens[*offset - 1].clone()
        } else {
            path.last().unwrap().clone()
        };
        output.push((path.join("::"), alias));
    }

    const PURE_IMPORTS: &str = "
        super::read::READ_PAGE_BYTES super::read::ReadAnswer crate::project::public_reason crate::state::decode
        anyhow::Context anyhow::Result anyhow::ensure
        rusqlite::OptionalExtension rusqlite::Row rusqlite::Statement rusqlite::ToSql rusqlite::Transaction rusqlite::named_params rusqlite::params
        serde::Serialize serde::de::DeserializeOwned std::fmt::Display std::path::PathBuf std::str::FromStr
        crate::domain::Goal crate::domain::GoalId crate::domain::GoalState crate::domain::Project crate::domain::ProjectId
        crate::domain::ProjectState crate::domain::Task crate::domain::TaskId crate::domain::TaskState
    ";
    const PURE_LIMITS: &str = "
        COCKPIT_BRANCH_BYTES COCKPIT_GOAL_BODY_BYTES COCKPIT_GOAL_TASKS COCKPIT_KEY_BYTES COCKPIT_NAME_BYTES
        COCKPIT_PAGE_DECODE_BYTES COCKPIT_PATH_BYTES COCKPIT_PHASE_BYTES COCKPIT_PROJECT_BODY_BYTES
        COCKPIT_ROOT_COMMITS COCKPIT_TASK_BODY_BYTES COCKPIT_TITLE_BYTES
    ";
    const PURE_CONTROL: &str = "
        CockpitCursor CockpitGoalFields CockpitGoalHeader CockpitGoalRow CockpitKey CockpitLocationSource
        CockpitPhase CockpitPipelineStep CockpitPipelineStepState CockpitProjectFields CockpitProjectRow
        CockpitRepositoryIdentity CockpitState CockpitStateReason CockpitStatus CockpitTaskCursor
        CockpitTaskFields CockpitTaskRow ControlResponse Shown UnavailableReason Withheld
    ";
    const PURE_QUALIFIED: &str = "
        CockpitGoalHeader::Readable CockpitGoalHeader::Unreadable CockpitKey::try_from
        CockpitLocationSource::PipelineRun CockpitLocationSource::TaskRecord CockpitPhase::PipelineStep CockpitPhase::Stored
        CockpitStatus::Active CockpitStatus::Failed CockpitStatus::Stopped CockpitStatus::Unknown CockpitStatus::WaitingForHuman
        ControlResponse::CockpitGoalPage ControlResponse::CockpitProjectPage ControlResponse::CockpitTaskPage
        GoalState::Analyzing GoalState::Blocked GoalState::Cancelled GoalState::Completed GoalState::Created GoalState::Failed
        GoalState::Paused GoalState::Running GoalState::WaitingHuman ProjectState::Removed
        Shown::Absent Shown::Value Shown::Withheld Withheld::Invalid Withheld::TooLarge
        TaskState::Cancelled TaskState::Completed TaskState::Consulting TaskState::Created TaskState::Failed TaskState::Fixing
        TaskState::Implementing TaskState::Merged TaskState::Planning TaskState::PrCreated TaskState::ReadyForPr
        TaskState::Reviewing TaskState::Testing TaskState::WaitingApproval TaskState::WaitingCapacity TaskState::WaitingHuman
        TaskState::WaitingQuota TaskState::WaitingResource TaskState::WaitingReview
        UnavailableReason::ReadCursorInvalid UnavailableReason::ReadKeyUnrepresentable UnavailableReason::ReadProjectionTooLarge
        UnavailableReason::ReadScopeChanged
        PathBuf::from String::len Vec::new u64::try_from usize::from
        rusqlite::Result serde_json::Value::String serde_json::from_str serde_json::from_value serde_json::to_vec
    ";
    const PURE_CALLS: &str = "
        Ok Err Some Fn FnMut FnOnce
        all and_then any as_deref as_ref as_str bytes clone contains context enumerate extend filter
        flatten get into_iter is_absolute is_ascii_control is_ascii_digit is_empty is_none is_ok_and is_some
        is_some_and iter len map map_or map_or_else next ok optional parameter_index parse prepare
        push query_row raw_bind_parameter raw_query take then_some to_str to_string transpose unwrap_or windows zip
        cfg derive ensure format matches named_params params
    ";

    fn import_allowed(path: &str) -> bool {
        if PURE_IMPORTS
            .split_whitespace()
            .any(|allowed| allowed == path)
        {
            return true;
        }
        for (prefix, names) in [
            ("crate::cockpit::limits::", PURE_LIMITS),
            ("crate::runtime::control::CockpitStateReason::", "*"),
            ("crate::runtime::control::", PURE_CONTROL),
        ] {
            if let Some(name) = path.strip_prefix(prefix) {
                return names.split_whitespace().any(|allowed| allowed == name);
            }
        }
        false
    }

    // T-A-PURE-SRC mutations: alias reconcile_one behind a local helper,
    // call canonicalize or another module, or add a statement to a read arm.
    #[test]
    fn t_a_pure_src_reachable_items_are_allowlisted() {
        use std::collections::{BTreeMap, BTreeSet};
        let source = include_str!("cockpit.rs")
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .unwrap();
        let tokens = rust_tokens(source);
        let defined = tokens
            .windows(2)
            .filter(|pair| pair[0] == "fn")
            .map(|pair| pair[1].as_str())
            .collect::<BTreeSet<_>>();
        let locals = [
            "Admission",
            "Candidate",
            "RunState",
            "RunStatus",
            "Scope",
            "Self",
            "TaskRun",
        ];
        let mut aliases = BTreeMap::<String, String>::new();
        let mut body = Vec::new();
        let mut offset = 0;
        while offset < tokens.len() {
            if tokens[offset] == "use" {
                offset += 1;
                let mut paths = Vec::new();
                use_paths(&tokens, &mut offset, Vec::new(), &mut paths);
                for (path, alias) in paths {
                    let path = aliases
                        .iter()
                        .find_map(|(name, target)| {
                            path.strip_prefix(&format!("{name}::"))
                                .map(|suffix| format!("{target}::{suffix}"))
                        })
                        .unwrap_or(path);
                    assert!(import_allowed(&path), "unexpected cockpit import {path}");
                    aliases.insert(alias, path);
                }
                assert_eq!(tokens[offset], ";");
            } else {
                body.push(tokens[offset].as_str());
            }
            offset += 1;
        }
        assert!(
            body.iter()
                .all(|t| !matches!(*t, "unsafe" | "extern" | "include" | "macro_rules"))
        );
        assert!(!body.windows(3).any(|tokens| tokens == ["#", "[", "path"]));
        for index in 0..body.len() {
            let name = body[index];
            let next = body.get(index + 1).copied().unwrap_or_default();
            if next == "::"
                && !matches!(body.get(index + 2).copied(), Some("<") | None)
                && index.checked_sub(1).is_none_or(|i| body[i] != "::")
            {
                let mut end = index + 3;
                while body.get(end) == Some(&"::") && body.get(end + 1).is_some_and(|t| *t != "<") {
                    end += 2;
                }
                let path = body[index..end].concat();
                let unaliased = aliases.get(name).map_or_else(
                    || path.clone(),
                    |target| {
                        let original = target.rsplit("::").next().unwrap();
                        format!("{original}{}", &path[name.len()..])
                    },
                );
                assert!(
                    PURE_QUALIFIED
                        .split_whitespace()
                        .any(|allowed| allowed == unaliased)
                        || locals.contains(&name)
                        || path == "tests::count_body",
                    "unexpected qualified cockpit path {path}"
                );
            }
            let is_keyword = matches!(name, "if" | "for" | "while" | "match" | "let" | "pub");
            let is_qualified = index.checked_sub(1).is_some_and(|i| body[i] == "::");
            if matches!(next, "(" | "!")
                && !is_keyword
                && !is_qualified
                && name
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
            {
                let imported = aliases.get(name).is_some_and(|path| {
                    matches!(
                        path.as_str(),
                        "crate::state::decode"
                            | "crate::project::public_reason"
                            | "anyhow::ensure"
                            | "rusqlite::params"
                            | "rusqlite::named_params"
                    )
                });
                assert!(
                    defined.contains(name)
                        || imported
                        || PURE_CALLS.split_whitespace().any(|allowed| allowed == name)
                        || matches!(
                            name,
                            "Goals"
                                | "Tasks"
                                | "Row"
                                | "Refused"
                                | "Scoped"
                                | "page"
                                | "show"
                                | "project_row"
                        ),
                    "unexpected call in cockpit {name}"
                );
            }
        }

        let control = include_str!("../../runtime/control.rs");
        let arms = control
            .split("fn handle_read(")
            .nth(1)
            .unwrap()
            .split("let answer = match &request.action {")
            .nth(1)
            .unwrap()
            .split("ControlAction::ProjectGoals")
            .next()
            .unwrap();
        let expected = "
            ControlAction::CockpitProjects { after, maximum } => {
                store()?.runtime_cockpit_projects(ingress, after.as_ref(), *maximum)?
            }
            ControlAction::CockpitGoals { project, after, maximum, } =>
                store()?.runtime_cockpit_goals(ingress, *project, after.as_ref(), *maximum)?,
            ControlAction::CockpitTasks { project, goal, after, maximum, } =>
                store()?.runtime_cockpit_tasks(ingress, *project, *goal, after.as_ref(), *maximum,)?,
        ";
        assert_eq!(rust_tokens(arms), rust_tokens(expected));
        // Sol 11 mutation: add a statement (an I/O call whose result is
        // dropped) to a Store wrapper or to the shared transaction. Every
        // token of the wrappers is fixed.
        let wrappers = include_str!("mod.rs")
            .split("impl Store {")
            .nth(1)
            .unwrap()
            .split("pub(super) const TABLES")
            .next()
            .unwrap();
        let expected = "
            pub(crate) fn runtime_cockpit_projects(
                &self, ingress: &HumanIngress, after: Option<&CockpitCursor>, maximum: usize,
            ) -> anyhow::Result<ReadAnswer> {
                self.cockpit_read(ingress, maximum, |tx, epoch| {
                    cockpit::projects(tx, epoch, after, maximum)
                })
            }
            pub(crate) fn runtime_cockpit_goals(
                &self, ingress: &HumanIngress, project: ProjectId, after: Option<&CockpitCursor>,
                maximum: usize,
            ) -> anyhow::Result<ReadAnswer> {
                self.cockpit_read(ingress, maximum, |tx, epoch| {
                    cockpit::goals(tx, epoch, project, after, maximum)
                })
            }
            pub(crate) fn runtime_cockpit_tasks(
                &self, ingress: &HumanIngress, project: ProjectId, goal: GoalId,
                after: Option<&CockpitTaskCursor>, maximum: usize,
            ) -> anyhow::Result<ReadAnswer> {
                self.cockpit_read(ingress, maximum, |tx, epoch| {
                    cockpit::tasks(tx, epoch, project, goal, after, maximum)
                })
            }
            fn cockpit_read(
                &self, ingress: &HumanIngress, maximum: usize,
                read: impl FnOnce(&rusqlite::Transaction<'_>, u64) -> anyhow::Result<ReadAnswer>,
            ) -> anyhow::Result<ReadAnswer> {
                anyhow::ensure!(
                    (1..=COCKPIT_PAGE_MAXIMUM).contains(&maximum),
                    \"\"
                );
                let tx = self.connection.unchecked_transaction()?;
                goals::owner_current(&tx, ingress)?;
                let answer = read(&tx, ingress.identity().1)?;
                read::finish(tx, answer)
            }
        }
        ";
        assert_eq!(rust_tokens(wrappers), rust_tokens(expected));
    }

    // T-A-PRIVATE mutations: include max_tasks or serialise a stored body.
    #[test]
    fn t_a_private_value_and_key_allowlist() {
        let store = Store::memory().unwrap();
        let db = &store.connection;
        let mut p = project(1);
        p.blocked_reason = Some(format!("private: {PRIVATE}"));
        p.config_ref = Some(format!("/{PRIVATE}").into());
        p.environment_refs = vec![PRIVATE.into()];
        p.rule_refs = vec![format!("/{PRIVATE}").into()];
        p.max_tasks = PRIVATE_LIMIT;
        insert_project(db, &p);
        let mut g = goal(p.id, 1);
        g.objective = PRIVATE.into();
        g.constraints = vec![PRIVATE.into()];
        g.non_goals = vec![PRIVATE.into()];
        g.source_refs = vec![PRIVATE.into()];
        g.blockers = vec![PRIVATE.into()];
        g.completion_criteria = vec![crate::domain::CompletionCriterion {
            id: PRIVATE.into(),
            description: PRIVATE.into(),
            evaluator: Default::default(),
            evidence: Some(PRIVATE.into()),
            satisfied: false,
        }];
        insert_goal(db, &g);
        let mut t = task(&g, 1);
        t.acceptance_criteria = vec![PRIVATE.into()];
        t.blockers = vec![PRIVATE.into()];
        t.artifacts = vec![PRIVATE.into()];
        t.revision = Some(PRIVATE.into());
        t.next_action = Some(PRIVATE.into());
        t.executor = PRIVATE.into();
        t.reviewers = vec![PRIVATE.into()];
        t.worktree = Some("/synthetic/project/worktree".into());
        t.branch = Some("topic".into());
        t.phase = Some("implement".into());
        insert_task(db, &t);

        for (scope, allowed) in [
            (Scope::Projects, PROJECT_KEYS),
            (Scope::Goals(p.id), GOAL_KEYS),
            (Scope::Tasks(p.id, g.id), TASK_KEYS),
        ] {
            assert_public(
                &serde_json::to_value(read(db, scope, None, 1).unwrap()).unwrap(),
                &[PAGE_KEYS, allowed],
            );
        }
    }

    const PAGE_KEYS: &str = "/outcome /epoch /rows /rows/id /rows/version /rows/body /rows/body/is /rows/body/reason /rows/body/value /invalid_rows /next /next/epoch /next/after";
    const PROJECT_KEYS: &str = "/rows/body/value/name /rows/body/value/name/is /rows/body/value/name/value /rows/body/value/name/reason /rows/body/value/state /rows/body/value/blocked_reason /rows/body/value/root /rows/body/value/root/is /rows/body/value/root/value /rows/body/value/root/reason /rows/body/value/worktree_root /rows/body/value/worktree_root/is /rows/body/value/worktree_root/value /rows/body/value/worktree_root/reason /rows/body/value/base_branch /rows/body/value/base_branch/is /rows/body/value/base_branch/value /rows/body/value/base_branch/reason /rows/body/value/repository /rows/body/value/repository/is /rows/body/value/repository/reason /rows/body/value/repository/value /rows/body/value/repository/value/common_dir /rows/body/value/repository/value/base_root_commits /rows/body/value/updated_at";
    const GOAL_KEYS: &str = "/project /rows/body/value/title /rows/body/value/title/is /rows/body/value/title/value /rows/body/value/title/reason /rows/body/value/state /rows/body/value/accepted /rows/body/value/pipeline /rows/body/value/status /rows/body/value/status/status /rows/body/value/status/reason /rows/body/value/updated_at";
    const TASK_KEYS: &str = "/project /goal /goal_version /header /header/readable /header/readable/state /header/readable/accepted /header/readable/pipeline /header/readable/status /header/readable/status/status /header/readable/status/reason /header/unreadable /header/unreadable/reason /next/goal_version /rows/body/value/stored_state /rows/body/value/status /rows/body/value/status/status /rows/body/value/status/reason /rows/body/value/phase /rows/body/value/phase/is /rows/body/value/phase/reason /rows/body/value/phase/value /rows/body/value/phase/value/stored /rows/body/value/phase/value/stored/name /rows/body/value/phase/value/pipeline_step /rows/body/value/phase/value/pipeline_step/kind /rows/body/value/phase/value/pipeline_step/state /rows/body/value/title /rows/body/value/title/is /rows/body/value/title/value /rows/body/value/title/reason /rows/body/value/issue /rows/body/value/worktree /rows/body/value/worktree/is /rows/body/value/worktree/value /rows/body/value/worktree/reason /rows/body/value/branch /rows/body/value/branch/is /rows/body/value/branch/value /rows/body/value/branch/reason /rows/body/value/location_source /rows/body/value/updated_at";
    /// The JSON key paths of a cockpit overview page.
    const OVERVIEW_KEYS: &str = "/banner /items /next /items/kind
        /items/scope /items/scope/goals /items/scope/tasks /items/issue /items/unknown
        /items/observed_at_ms /items/retained_rows /items/invalid_rows
        /items/id /items/version /items/state /items/age_ms /items/blocked_reason /items/withheld
        /items/project /items/goal /items/human_waits
        /items/title /items/title/is /items/title/value /items/title/reason
        /items/status /items/status/status /items/status/reason /items/status/observed_at_ms /items/status/age_ms
        /items/details /items/details/updated_at /items/details/issue /items/details/location_source
        /items/details/name /items/details/name/is /items/details/name/value /items/details/name/reason
        /items/details/root /items/details/root/is /items/details/root/value /items/details/root/reason
        /items/details/worktree_root /items/details/worktree_root/is /items/details/worktree_root/value /items/details/worktree_root/reason
        /items/details/base_branch /items/details/base_branch/is /items/details/base_branch/value /items/details/base_branch/reason
        /items/details/repository /items/details/repository/is /items/details/repository/reason
        /items/details/repository/value /items/details/repository/value/common_dir /items/details/repository/value/base_root_commits
        /items/details/phase /items/details/phase/is /items/details/phase/reason /items/details/phase/value
        /items/details/phase/value/stored /items/details/phase/value/stored/name
        /items/details/phase/value/pipeline_step /items/details/phase/value/pipeline_step/kind /items/details/phase/value/pipeline_step/state
        /items/details/title /items/details/title/is /items/details/title/value /items/details/title/reason
        /items/details/worktree /items/details/worktree/is /items/details/worktree/value /items/details/worktree/reason
        /items/details/branch /items/details/branch/is /items/details/branch/value /items/details/branch/reason";

    /// Key paths within the allowlists and no private marker.
    fn assert_public(value: &Value, allowlists: &[&str]) {
        let mut paths = std::collections::BTreeSet::new();
        key_paths(value, "", &mut paths);
        let allowed = allowlists
            .iter()
            .flat_map(|list| list.split_whitespace())
            .collect::<std::collections::BTreeSet<_>>();
        for path in paths {
            assert!(allowed.contains(path.as_str()), "private path {path}");
        }
        let encoded = value.to_string();
        assert!(!encoded.contains(PRIVATE));
        assert!(!encoded.contains(&PRIVATE_LIMIT.to_string()));
    }

    /// The cockpit sweep served in-process by the readers on one connection.
    struct StoreTransport<'a>(&'a Connection);

    fn sweep_identity() -> crate::cli::transport::ServiceIdentity {
        crate::cli::transport::ServiceIdentity {
            state: "/fixture/state.db".into(),
            instance: Uuid::from_u128(1).to_string(),
            epoch: EPOCH,
        }
    }

    impl crate::cockpit::projection::Transport for StoreTransport<'_> {
        type Connection = ();

        async fn discover(&mut self) -> crate::cockpit::projection::Discovery<()> {
            crate::cockpit::projection::Discovery::Valid(sweep_identity(), ())
        }

        async fn request(
            &mut self,
            _connection: (),
            identity: &crate::cli::transport::ServiceIdentity,
            id: Uuid,
            action: crate::runtime::control::ControlAction,
        ) -> Result<(ControlResponse, usize)> {
            use crate::runtime::control::ControlAction as A;
            let tx = self.0.unchecked_transaction()?;
            let epoch = identity.epoch;
            let answer = match action {
                A::CockpitProjects { after, maximum } => {
                    projects(&tx, epoch, after.as_ref(), maximum)?
                }
                A::CockpitGoals {
                    project,
                    after,
                    maximum,
                } => goals(&tx, epoch, project, after.as_ref(), maximum)?,
                A::CockpitTasks {
                    project,
                    goal,
                    after,
                    maximum,
                } => tasks(&tx, epoch, project, goal, after.as_ref(), maximum)?,
                other => anyhow::bail!("unexpected action {other:?}"),
            };
            tx.commit()?;
            let response = answer.unwrap_or_else(|reason| ControlResponse::Unavailable {
                request_id: id,
                reason,
            });
            let size = serde_json::to_vec(&response)?.len();
            Ok((response, size))
        }
    }

    // T-A-PRIVATE mutations: serialise a stored body or the raw Project, or
    // include max_tasks, in any page of a chain or in the overview; read a
    // table outside the readers on any page or sweep turn. Markers are also
    // placed in the §5.8 sources the readers never read (records, usage,
    // audit, scheduler attention, quota rows, the Goal execution profile,
    // pipeline run and step bodies, a managed operation and its readiness).
    #[tokio::test(start_paused = true)]
    async fn t_a_private_every_page_and_the_overview() {
        let mut store = Store::memory().unwrap();
        let (_, epoch) = store.begin_execution_epoch().unwrap();
        let db = &store.connection;
        db.pragma_update(None, "foreign_keys", false).unwrap();
        let mut goals_seen = Vec::new();
        for number in [1, 2] {
            let mut p = project(number);
            p.blocked_reason = Some(format!("private: {PRIVATE}"));
            p.config_ref = Some(format!("/{PRIVATE}").into());
            p.environment_refs = vec![PRIVATE.into()];
            p.max_tasks = PRIVATE_LIMIT;
            insert_project(db, &p);
            for goal_number in [10 * number, 10 * number + 1] {
                let mut g = goal(p.id, goal_number);
                g.objective = PRIVATE.into();
                g.blockers = vec![PRIVATE.into()];
                insert_goal(db, &g);
                for task_number in [100 * goal_number, 100 * goal_number + 1] {
                    let mut t = task(&g, task_number);
                    t.acceptance_criteria = vec![PRIVATE.into()];
                    t.next_action = Some(PRIVATE.into());
                    t.executor = PRIVATE.into();
                    insert_task(db, &t);
                }
                goals_seen.push(g);
            }
        }
        let g = &goals_seen[0];
        let task_key = ordered_key(1000);
        let digest = format!("{:064x}", g.project_id.0.as_u128());
        db.execute(
            "INSERT INTO verification_profiles VALUES(?1,?2,'{}')",
            params![g.project_id.to_string(), digest],
        )
        .unwrap();
        db.execute(
            "INSERT INTO goal_execution_profiles VALUES(?1,?2,'cli_pipeline',?3,?3,?3,?4,
                json_object('private',?5))",
            params![
                g.id.to_string(),
                g.project_id.to_string(),
                digest,
                epoch,
                PRIVATE
            ],
        )
        .unwrap();
        model_run(db, g, epoch, &task_key, "/fixture/run", "fixture/run");
        db.execute(
            "INSERT INTO pipeline_steps VALUES(?1,1,1,'prepare',NULL,?2,0,'planned',1,NULL,NULL,NULL,?3,?4,
                NULL,NULL,json_object('version',1,'state','planned','epoch',?2,'private',?5))",
            params![format!("fixture-run-{task_key}"), epoch, "a".repeat(40), "b".repeat(64), PRIVATE],
        )
        .unwrap();
        let (project_key, goal_key) = (g.project_id.to_string(), g.id.to_string());
        let scope = params![project_key, goal_key, task_key, PRIVATE];
        for sql in [
            "INSERT INTO records VALUES('workflow-fixture','workflow',?1,?2,?3,1,json_object('private',?4))",
            "INSERT INTO records VALUES('session-fixture','session',?1,?2,?3,1,json_object('native_ref',?4))",
            "INSERT INTO usage(project_id,goal_id,task_id,session_id,body)
             VALUES(?1,?2,?3,'session-fixture',json_object('private',?4))",
            "INSERT INTO audit(project_id,goal_id,task_id,kind,at,data)
             VALUES(?1,?2,?3,'workflow.wait',1,json_object('private',?4))",
            "INSERT INTO scheduler_tasks VALUES(?3,?2,?1,1,?4,0)",
        ] {
            db.execute(sql, scope).unwrap();
        }
        db.execute(
            "INSERT INTO quota_pools(provider,account_key) VALUES('codex',?1)",
            [PRIVATE],
        )
        .unwrap();
        db.execute(
            "INSERT INTO quota_windows VALUES('codex',?1,'bucket',0,json_object('marker',?1))",
            [PRIVATE],
        )
        .unwrap();
        // Managed-operation and readiness rows are written only under the
        // private binding permit. This fixture grants every permit and drops
        // the allocation trigger, which needs a composed Workflow contract.
        db.create_scalar_function(
            "rrx_binding_permit",
            -1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
            |_| Ok(true),
        )
        .unwrap();
        db.execute_batch("DROP TRIGGER binding_operation_allocation")
            .unwrap();
        let operation = format!("operation-{PRIVATE}");
        db.execute(
            "INSERT INTO managed_phase_operations(operation_id,workflow_id,project_id,goal_id,
                task_id,workflow_generation,attempt_index,owner_epoch,unit_id,execution_generation,
                allocated_session_id,owner_id,pair_id,marker_project_version,marker_goal_version,
                marker_task_version,marker_workflow_version,marker_project_sha256,
                marker_goal_sha256,marker_task_sha256,marker_workflow_sha256,marker_digest,origin,
                phase,actor,provider,alias,role,context_version,phase_open,version,body)
             VALUES(?1,?2,?3,?4,?5,1,0,?6,?2,1,?2,?2,?2,1,1,1,1,?7,?7,?7,?7,?7,?8,?8,?8,?8,?8,?8,
                1,1,1,json_object('private',?8))",
            params![
                operation,
                format!("workflow-{PRIVATE}"),
                project_key,
                goal_key,
                task_key,
                epoch,
                "a".repeat(64),
                PRIVATE
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO managed_phase_readiness(operation_id,origin,owner_epoch,state,start_ended,
                known_terminal,parking_version,version,body)
             VALUES(?1,?2,?3,'parked',0,0,1,1,json_object('private',?2))",
            params![operation, PRIVATE, epoch],
        )
        .unwrap();

        // Every page of every chain, one row per page, and the sweep below,
        // all with reads of tables outside the readers denied.
        deny_reads_outside_readers(db);
        let mut chains = vec![(Scope::Projects, PROJECT_KEYS)];
        for g in &goals_seen {
            chains.push((Scope::Goals(g.project_id), GOAL_KEYS));
            chains.push((Scope::Tasks(g.project_id, g.id), TASK_KEYS));
        }
        let mut pages = 0;
        for (scope, allowed) in chains {
            let mut after = None;
            loop {
                let response = read(db, scope, after.as_deref(), 1).unwrap();
                assert_public(
                    &serde_json::to_value(&response).unwrap(),
                    &[PAGE_KEYS, allowed],
                );
                pages += 1;
                match page(response).2 {
                    Some(next) => after = Some(next),
                    None => break,
                }
            }
        }
        assert!(pages >= 1 + 4 + 8);

        // The overview of a complete sweep, every page of it.
        let mut sweep = crate::cockpit::projection::Sweep::default();
        let mut transport = StoreTransport(db);
        for _ in 0..8 {
            sweep.run(&mut transport).await;
            tokio::time::advance(crate::cockpit::limits::COCKPIT_SWEEP_INTERVAL).await;
        }
        let mut cursor = None;
        let mut tasks_listed = 0;
        loop {
            let overview = sweep.overview(cursor.as_ref()).unwrap();
            let value = serde_json::to_value(&overview).unwrap();
            assert_public(&value, &[OVERVIEW_KEYS]);
            tasks_listed += value["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["kind"] == "task")
                .count();
            match overview.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(tasks_listed, 8, "the sweep read every Task");
        allow_all_reads(db);
    }

    // T-A-SCHEMA mutation: install a table specific to the cockpit projections.
    #[test]
    fn t_a_schema_has_no_cockpit_projection_tables() {
        let store = Store::memory().unwrap();
        crate::state::managed_binding::schema::validate_current_layout(&store.connection).unwrap();
        let added: usize = store
            .connection
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name LIKE '%cockpit%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(added, 0);
    }

    // T-A-PIPE mutations: use stored Task status, ignore Pause, ignore retry
    // attempt ordering, skip phases for held runs, or omit the step state.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn t_a_pipe_lifecycle_pause_retry_and_held() {
        use crate::{
            config::{AgentConfig, Config, ExecutionMode},
            execution::{
                RuntimeOwner,
                verification::{
                    AdmittedProfile, Applicability, Category, TestCommand, TestsProfile,
                },
            },
            runtime::{
                Runtime,
                control::{
                    ControlAction, ControlRequest, GoalControl, HumanIngress, pipeline_clis_digest,
                },
                goal::GoalPlan,
            },
            state::{
                ResumeInputs,
                pipeline::{
                    PipelineCursor, PipelineJournal, PipelineLaunch, PipelineProfile, PipelineRun,
                    PipelineStep, retry::AutomaticRetryEvidence,
                },
            },
        };
        use std::collections::BTreeMap;

        // SQLite can happen to break seq ties by attempt on the current
        // index. Pin the explicit ordering as well as the observed phase.
        assert!(
            include_str!("cockpit.rs")
                .contains(concat!("ORDER BY seq DESC, ", "attempt DESC LIMIT 1"))
        );
        let dir = tempfile::tempdir().unwrap();
        let mode = ExecutionMode::CliPipeline;
        let owner = RuntimeOwner::open_mode(&dir.path().join("state.db"), mode).unwrap();
        let pins = crate::execution::pipeline::test_support::config(&owner, dir.path());
        let mut config = Config::default();
        config.execution.mode = mode;
        config.pipeline = Some(pins.clone());
        for provider in ["codex", "claude"] {
            config.agents.insert(
                provider.into(),
                AgentConfig {
                    provider: Some(provider.into()),
                    command: vec!["/usr/bin/true".into()],
                    ..Default::default()
                },
            );
        }
        let runtime = Runtime::new(owner.clone(), config.clone()).unwrap();
        let (stream, _peer) = tokio::net::UnixStream::pair().unwrap();
        let ingress = HumanIngress::from_connection(&runtime, &stream).unwrap();
        let shared = owner.store();
        let mut store = shared.lock().unwrap();
        let epoch = owner.epoch();
        let mut project = project(1);
        project.version = 0;
        let project_id = project.id;
        let clis_sha256 = pipeline_clis_digest(&pins).unwrap();
        let digest = crate::execution::verification::hash(&serde_json::to_vec(&pins).unwrap());
        store.connection.execute(
            "INSERT INTO pipeline_qualifications(owner_epoch,subject,state,version_text,body) VALUES
                (?1,'platform','qualified',NULL,'{}'),
                (?1,'codex','qualified',?2,?4),
                (?1,'claude','qualified',?3,?4)",
            params![epoch, pins.clis.codex.version, pins.clis.claude.version, json!({"config_sha256":digest}).to_string()],
        ).unwrap();
        store.put_project(&mut project).unwrap();
        let tests = AdmittedProfile::admit(TestsProfile {
            commands: vec![TestCommand {
                id: "test".into(),
                category: Category::Tests,
                program: "/usr/bin/true".into(),
                args: vec![],
                cwd: ".".into(),
                timeout_seconds: 1,
                drain_seconds: 1,
                stdout_bytes: 1024,
                stderr_bytes: 1024,
            }],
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
        })
        .unwrap();
        let tests_profile_digest = store
            .admit_verification_profile(project_id, project.version, epoch, &tests)
            .unwrap();
        let mut profile = PipelineProfile {
            policy_sha256: String::new(),
            clis_sha256,
            tests_profile_digest,
            body: json!({
                "max_fix_rounds":2,"max_limit_waits":3,"blocking_severity":"high",
                "task_scopes":{"task":["src/**"]},
            }),
        };
        profile.policy_sha256 = profile.policy_digest().unwrap();
        let request = |action| ControlRequest {
            instance: owner.instance_id().into(),
            epoch,
            request_id: Uuid::new_v4(),
            action,
        };
        let plan: GoalPlan = serde_json::from_value(json!({
            "definition":{"title":"Goal","objective":"objective","criteria":[{"id":"verified","description":"pass","evaluator":{"kind":"required_tasks_verified"}}],"constraints":[],"non_goals":[],"source_refs":[]},
            "tasks":[{"key":"task","title":"Task","acceptance_criteria":["pass"],"executor":"codex","reviewers":["claude"],"workflow":"STANDARD","risk":"R2"}],
            "dependencies":[],"execution":profile.body,
        })).unwrap();
        let validated = plan.clone().validate(&config).unwrap();
        let accepted = request(ControlAction::CreateGoal {
            project: project_id,
            expected_project: project.version,
            plan,
        });
        let ControlResponse::GoalAccepted { goal, version, .. } = store
            .pipeline_accept_goal(&ingress, &accepted, &validated, &profile)
            .unwrap()
        else {
            panic!("accepted pipeline Goal");
        };
        let task = store.goal(goal).unwrap().unwrap().dag.nodes[0];
        let id = Uuid::new_v4().to_string();
        let run = PipelineRun {
            id: id.clone(),
            kind: "task".into(),
            task_id: Some(task),
            goal_id: goal,
            project_id,
            owner_epoch: epoch,
            version: 0,
            state: "running".into(),
            round: 0,
            base_commit: "a".repeat(40),
            head_commit: "a".repeat(40),
            worktree: Some("/synthetic/pipeline-worktree".into()),
            branch: Some("pipeline/topic".into()),
            body: json!({}),
        };
        let prepare = PipelineStep {
            run_id: id.clone(),
            seq: 1,
            attempt: 1,
            kind: "prepare".into(),
            provider: None,
            owner_epoch: 0,
            round: 0,
            state: "planned".into(),
            version: 0,
            cookie: None,
            pid: None,
            birth: None,
            step_base: run.base_commit.clone(),
            input_sha256: "b".repeat(64),
            result_commit: None,
            result_tree: None,
            body: json!({}),
        };
        let create = PipelineJournal {
            id: Uuid::new_v4().to_string(),
            goal_id: goal,
            project_id,
            run_id: None,
            kind: "goal_create".into(),
            ref_name: format!("refs/heads/rrx/goal/{goal}"),
            old_commit: "0".repeat(40),
            new_commit: run.base_commit.clone(),
            owner_epoch: 0,
            state: "pending".into(),
            version: 0,
            body: json!({}),
        };
        store
            .pipeline_claim_run(&owner, &run, version, &prepare, Some(&create))
            .unwrap();
        let cursor = |store: &Store| {
            let view = store.pipeline_task_view(goal, task).unwrap();
            let step = view.steps.last().unwrap();
            PipelineCursor {
                run_id: id.clone(),
                run_version: view.runs[0].version,
                seq: step.seq,
                attempt: step.attempt,
                step_version: step.version,
                wait_version: None,
            }
        };
        let observe = |store: &Store| {
            let ControlResponse::CockpitTaskPage { header, rows, .. } = store
                .runtime_cockpit_tasks(&ingress, project_id, goal, None, 1)
                .unwrap()
                .unwrap()
            else {
                panic!("pipeline Task page");
            };
            let Shown::Value { value: fields } = rows.into_iter().next().unwrap().body else {
                panic!("pipeline Task fields");
            };
            (header, fields)
        };
        let phase = |state| {
            value(CockpitPhase::PipelineStep {
                kind: CockpitPipelineStep::Prepare,
                state,
            })
        };
        let current = cursor(&store);
        assert_eq!(
            store
                .pipeline_begin_launch(&owner, &current, None, None, &json!({}))
                .unwrap(),
            PipelineLaunch::Started
        );
        let (_, running) = observe(&store);
        assert_eq!(
            running.status,
            classified(CockpitStateReason::PipelineRunning)
        );
        assert_eq!(running.phase, phase(CockpitPipelineStepState::Running));
        assert_eq!(running.location_source, CockpitLocationSource::PipelineRun);
        assert_eq!(
            running.worktree,
            value(PathBuf::from(run.worktree.unwrap()))
        );
        assert_eq!(running.branch, value(run.branch.unwrap()));
        let current = cursor(&store);
        store.pipeline_prepare_absent(&owner, &current).unwrap();
        assert_eq!(
            observe(&store).1.phase,
            phase(CockpitPipelineStepState::Interrupted)
        );
        let interrupted = cursor(&store);
        store
            .pipeline_plan_automatic_retry(
                &owner,
                &interrupted,
                AutomaticRetryEvidence::Verified { agent_diff: None },
            )
            .unwrap();
        let retry = cursor(&store);
        assert_eq!(
            (retry.seq, retry.attempt),
            (interrupted.seq, interrupted.attempt + 1)
        );
        assert_eq!(
            observe(&store).1.phase,
            phase(CockpitPipelineStepState::Planned)
        );

        let resume = ResumeInputs {
            policy_sha256: &profile.policy_sha256,
            stopping: false,
            mode,
            pipeline_clis_sha256: Some(&profile.clis_sha256),
        };
        let pause = request(ControlAction::SetGoalLifecycle {
            project: project_id,
            goal,
            expected_goal: version,
            target: GoalControl::Pause,
            reason: "fixture".into(),
        });
        let paused = store
            .set_runtime_goal_lifecycle(&ingress, &pause, &resume)
            .unwrap();
        assert!(matches!(
            paused,
            ControlResponse::GoalLifecycleChanged {
                state: GoalState::Paused,
                ..
            }
        ));
        let (header, paused_task) = observe(&store);
        assert!(matches!(
            header,
            CockpitGoalHeader::Readable {
                state: GoalState::Paused,
                status: CockpitState {
                    status: CockpitStatus::Stopped,
                    reason: CockpitStateReason::GoalPaused
                },
                ..
            }
        ));
        assert_eq!(
            paused_task.status,
            classified(CockpitStateReason::GoalNotRunning)
        );
        assert_eq!(paused_task.phase, phase(CockpitPipelineStepState::Planned));
        store
            .pipeline_hold(&owner, &retry, "fixture hold", None)
            .unwrap();
        let (_, held) = observe(&store);
        assert_eq!(held.status, classified(CockpitStateReason::PipelineHeld));
        assert_eq!(held.phase, phase(CockpitPipelineStepState::Held));

        // Stage an already running Goal check, then use the production hold
        // transition for both the Goal run and its latest step.
        let db = &store.connection;
        let goal_run = Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO pipeline_runs VALUES(?1,'goal',NULL,?2,?3,?4,1,'running',0,?5,?5,NULL,NULL,
                json_object('id',?1,'version',1,'state','running','epoch',?4))",
            params![goal_run, goal.to_string(), project_id.to_string(), epoch, run.base_commit],
        ).unwrap();
        db.execute(
            "INSERT INTO pipeline_steps VALUES(?1,1,1,'test',NULL,?2,0,'planned',1,NULL,NULL,NULL,?3,?4,NULL,NULL,
                json_object('version',1,'state','planned','epoch',?2,'command_id','test','command_index',0))",
            params![goal_run, epoch, run.base_commit, prepare.input_sha256],
        ).unwrap();
        store
            .pipeline_hold(
                &owner,
                &PipelineCursor {
                    run_id: goal_run,
                    run_version: 1,
                    seq: 1,
                    attempt: 1,
                    step_version: 1,
                    wait_version: None,
                },
                "goal test hold",
                None,
            )
            .unwrap();
        assert!(matches!(
            observe(&store).0,
            CockpitGoalHeader::Readable {
                status: CockpitState {
                    status: CockpitStatus::WaitingForHuman,
                    reason: CockpitStateReason::PipelineHeld
                },
                ..
            }
        ));
    }
}
