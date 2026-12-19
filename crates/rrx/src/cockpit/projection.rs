//! The same-UID cockpit's read-only rrxd projection.
use super::{assoc, limits::*};
use crate::{
    cli::{client, endpoint, transport::ServiceIdentity},
    domain::{self, GoalId, ProjectId, ProjectState, TaskId},
    runtime::control::{
        CockpitCursor, CockpitGoalHeader, CockpitGoalRow, CockpitKey, CockpitLocationSource,
        CockpitPhase, CockpitProjectFields, CockpitProjectRow, CockpitRepositoryIdentity,
        CockpitState, CockpitStateReason, CockpitStatus, CockpitTaskCursor, CockpitTaskFields,
        CockpitTaskRow, ControlAction, ControlResponse, Shown, UnavailableReason, Withheld,
    },
    state::READ_PAGE_BYTES,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
};
use tokio::{
    io::BufReader,
    net::UnixStream,
    runtime::Handle,
    sync::{mpsc, oneshot},
    task::{self, JoinHandle},
    time::{self, Instant},
};
use uuid::Uuid;

pub(crate) enum Discovery<C> {
    Valid(ServiceIdentity, C),
    Absent,
    Invalid,
}

pub(crate) trait Transport {
    type Connection;

    async fn discover(&mut self) -> Discovery<Self::Connection>;
    async fn request(
        &mut self,
        connection: Self::Connection,
        identity: &ServiceIdentity,
        id: Uuid,
        action: ControlAction,
    ) -> anyhow::Result<(ControlResponse, usize)>;
}

pub(crate) struct RrxdTransport {
    state: PathBuf,
    discovering: Option<JoinHandle<endpoint::Discovery>>,
}

impl RrxdTransport {
    pub(crate) fn new(state: PathBuf) -> Self {
        Self {
            state,
            discovering: None,
        }
    }
}

impl Transport for RrxdTransport {
    type Connection = BufReader<UnixStream>;

    /// Descriptor checks make blocking file system calls. They run on the
    /// blocking pool so that `COCKPIT_DISCOVER_TIMEOUT` ends the wait. At
    /// most one discovery runs: one left running by an earlier timeout (or a
    /// dropped sweep) is awaited within this call's own timeout, and its
    /// result is discarded before a fresh discovery starts.
    async fn discover(&mut self) -> Discovery<Self::Connection> {
        if let Some(earlier) = self.discovering.as_mut() {
            let _ = earlier.await;
        }
        self.discovering = None;
        let runtime = Handle::current();
        let state = self.state.clone();
        let pending = self.discovering.insert(task::spawn_blocking(move || {
            runtime.block_on(endpoint::discover(&state))
        }));
        let discovered = pending.await;
        self.discovering = None;
        match discovered {
            Ok(endpoint::Discovery::Valid(identity, connection)) => {
                Discovery::Valid(identity, connection)
            }
            Ok(endpoint::Discovery::Absent) => Discovery::Absent,
            Ok(endpoint::Discovery::Invalid(_)) | Err(_) => Discovery::Invalid,
        }
    }

    async fn request(
        &mut self,
        connection: Self::Connection,
        identity: &ServiceIdentity,
        id: Uuid,
        action: ControlAction,
    ) -> anyhow::Result<(ControlResponse, usize)> {
        client::request_on(connection, identity, id, action, READ_PAGE_BYTES).await
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    Projects,
    Goals(ProjectId),
    Tasks(ProjectId, GoalId),
}

impl Scope {
    fn project(self) -> Option<ProjectId> {
        match self {
            Self::Projects => None,
            Self::Goals(project) | Self::Tasks(project, _) => Some(project),
        }
    }

    fn action(self, cursor: Option<&Continuation>) -> ControlAction {
        let ordinary = || {
            cursor.map(|cursor| CockpitCursor {
                epoch: cursor.epoch,
                after: cursor.after.clone(),
            })
        };
        match self {
            Self::Projects => ControlAction::CockpitProjects {
                after: ordinary(),
                maximum: COCKPIT_PAGE_MAXIMUM,
            },
            Self::Goals(project) => ControlAction::CockpitGoals {
                project,
                after: ordinary(),
                maximum: COCKPIT_PAGE_MAXIMUM,
            },
            Self::Tasks(project, goal) => ControlAction::CockpitTasks {
                project,
                goal,
                after: cursor.map(|cursor| CockpitTaskCursor {
                    epoch: cursor.epoch,
                    goal_version: cursor.goal_version.expect("Tasks continuation"),
                    after: cursor.after.clone(),
                }),
                maximum: COCKPIT_PAGE_MAXIMUM,
            },
        }
    }
}

#[derive(Clone)]
struct Continuation {
    epoch: u64,
    after: CockpitKey,
    goal_version: Option<u64>,
}

impl From<CockpitCursor> for Continuation {
    fn from(cursor: CockpitCursor) -> Self {
        Self {
            epoch: cursor.epoch,
            after: cursor.after,
            goal_version: None,
        }
    }
}

impl From<CockpitTaskCursor> for Continuation {
    fn from(cursor: CockpitTaskCursor) -> Self {
        Self {
            epoch: cursor.epoch,
            after: cursor.after,
            goal_version: Some(cursor.goal_version),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) enum Banner {
    #[serde(rename = "rrxd_absent")]
    Absent,
    #[serde(rename = "rrxd_unavailable")]
    Unavailable,
    #[serde(rename = "rrxd_unreachable")]
    Unreachable,
}

impl Banner {
    const fn reason(self) -> &'static str {
        match self {
            Self::Absent => "rrxd_absent",
            Self::Unavailable => "rrxd_unavailable",
            Self::Unreachable => "rrxd_unreachable",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ScopeIssue {
    Refused,
    TooLarge,
    Unstable,
    Truncated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UnknownReason {
    NotRead,
    Unreadable,
    ChangedSinceObserved,
    ReadFailed,
}

#[derive(Clone, Copy)]
struct Observation {
    at: Instant,
    wall_ms: i64,
    sequence: u64,
}

impl Observation {
    fn age_ms(self, now: Instant) -> u64 {
        now.saturating_duration_since(self.at)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }
}

#[derive(Clone, Copy)]
struct Invalidation {
    at: Observation,
    reason: UnknownReason,
}

struct Row<R> {
    value: R,
    invalidated: bool,
}

struct Chain<R> {
    observed: Observation,
    rows: Vec<Row<R>>,
    bytes: usize,
    invalid_rows: u32,
    task_header: Option<TaskHeader>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TaskHeader {
    version: u64,
    value: CockpitGoalHeader,
}

struct ReadScope<R> {
    published: Option<Chain<R>>,
    partial: Option<(Chain<R>, Continuation)>,
    invalidation: Option<Invalidation>,
    issue: Option<ScopeIssue>,
    blocks_children: bool,
    restarts: usize,
}

impl<R> Default for ReadScope<R> {
    fn default() -> Self {
        Self {
            published: None,
            partial: None,
            invalidation: None,
            issue: None,
            blocks_children: false,
            restarts: 0,
        }
    }
}

impl<R> ReadScope<R> {
    fn cursor(&self) -> Option<&Continuation> {
        self.partial.as_ref().map(|(_, cursor)| cursor)
    }

    fn bytes(&self) -> usize {
        self.published.as_ref().map_or(0, |chain| chain.bytes)
            + self.partial.as_ref().map_or(0, |(chain, _)| chain.bytes)
    }

    fn invalidate(&mut self, at: Observation, reason: UnknownReason) {
        self.invalidation = Some(Invalidation { at, reason });
    }

    fn fail(&mut self, at: Observation, issue: ScopeIssue) {
        self.partial = None;
        self.restarts = 0;
        self.issue = Some(issue);
        self.blocks_children |= matches!(issue, ScopeIssue::Refused | ScopeIssue::TooLarge);
        self.invalidate(at, UnknownReason::ReadFailed);
    }

    fn restart(&mut self, at: Observation) {
        self.partial = None;
        self.restarts = (self.restarts + 1).min(COCKPIT_SCOPE_RESTARTS_UNSTABLE);
        if self.restarts == COCKPIT_SCOPE_RESTARTS_UNSTABLE {
            self.issue = Some(ScopeIssue::Unstable);
        }
        self.invalidate(at, UnknownReason::ChangedSinceObserved);
    }

    fn recover(&mut self, first: Observation, parent_matches: bool) {
        if parent_matches
            && self
                .invalidation
                .is_none_or(|invalid| first.sequence > invalid.at.sequence)
        {
            self.invalidation = None;
            self.issue = None;
            self.blocks_children = false;
        }
    }
}

trait ProjectionRow: Serialize {
    type Id: Copy + Ord;

    fn id(&self) -> Self::Id;
    /// The stored key text, which orders rows like the rrxd scan.
    fn key(&self) -> String;
    fn version(&self) -> u64;
    fn readable(&self) -> bool;
}

macro_rules! projection_row {
    ($row:ty, $id:ty) => {
        impl ProjectionRow for $row {
            type Id = $id;

            fn id(&self) -> Self::Id {
                self.id
            }
            fn key(&self) -> String {
                self.id.to_string()
            }
            fn version(&self) -> u64 {
                self.version
            }
            fn readable(&self) -> bool {
                matches!(self.body, Shown::Value { .. })
            }
        }
    };
}

projection_row!(CockpitProjectRow, ProjectId);
projection_row!(CockpitGoalRow, GoalId);
projection_row!(CockpitTaskRow, TaskId);

struct Page<R> {
    rows: Vec<R>,
    invalid_rows: u32,
    next: Option<Continuation>,
    header: Option<TaskHeader>,
}

enum PageOutcome {
    Continued,
    Published,
    /// The chain was dropped and the published list kept as the last
    /// observation.
    Kept,
    Failed,
}

fn encoded_len<T: Serialize>(value: &T) -> serde_json::Result<usize> {
    #[derive(Default)]
    struct Count(usize);
    impl Write for Count {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut count = Count::default();
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}

impl<R: ProjectionRow> ReadScope<R> {
    fn receive(
        &mut self,
        mut page: Page<R>,
        at: Observation,
        limit: RowLimit,
        free_bytes: usize,
        parent_matches: bool,
    ) -> PageOutcome {
        if let Some(published) = &mut self.published {
            for row in &page.rows {
                if let Ok(index) = published
                    .rows
                    .binary_search_by_key(&row.id(), |old| old.value.id())
                    && (published.rows[index].value.version() != row.version() || !row.readable())
                {
                    published.rows[index].invalidated = true;
                }
            }
        }

        let first_page = self.partial.is_none();
        let mut chain = self.partial.take().map_or_else(
            || Chain {
                observed: at,
                rows: Vec::new(),
                bytes: 0,
                invalid_rows: 0,
                task_header: page.header,
            },
            |(chain, _)| chain,
        );
        if chain.task_header != page.header {
            self.restart(at);
            return PageOutcome::Failed;
        }
        if first_page
            && self.invalidation.is_none()
            && self
                .published
                .as_ref()
                .is_some_and(|old| old.task_header != page.header)
        {
            self.invalidate(at, UnknownReason::ChangedSinceObserved);
        }
        if !parent_matches && self.invalidation.is_none() {
            self.invalidate(at, UnknownReason::ChangedSinceObserved);
        }

        // The chain is one generation and holds at most `limit.room` rows,
        // whatever the published generation holds. A chain over the limit
        // (rows of other scopes took the room of a global cap since its last
        // page) is cut to it. Rows beyond the limit are not held: the chain
        // ends here with the rows within it, marked truncated.
        let room = limit.room;
        let mut count_cut = false;
        if chain.rows.len() > room {
            let dropped = chain.rows.split_off(room);
            let Ok(bytes) = dropped
                .iter()
                .try_fold(0, |sum, row| encoded_len(&row.value).map(|len| sum + len))
            else {
                self.fail(at, ScopeIssue::Refused);
                return PageOutcome::Failed;
            };
            chain.bytes = chain.bytes.saturating_sub(bytes);
            count_cut = true;
        }
        let kept = page.rows.len().min(room - chain.rows.len());
        count_cut |= kept < page.rows.len();
        // A cut by a global cap, not by the scope's own cap, that leaves the
        // chain with fewer rows than the published list would replace the
        // list with fewer rows (and drop the child scopes of the others) only
        // because rows of other scopes are held. The chain is dropped
        // instead: the published list stays the last observation, marked
        // truncated, and a later chain replaces it once the cap has room.
        let published_rows = self.published.as_ref().map_or(0, |old| old.rows.len());
        if count_cut && room < limit.cap && chain.rows.len() + kept < published_rows {
            self.restarts = 0;
            self.issue = Some(ScopeIssue::Truncated);
            return PageOutcome::Kept;
        }
        page.rows.truncate(kept);
        let bytes = page
            .rows
            .iter()
            .try_fold(0, |sum, row| encoded_len(row).map(|len| sum + len));
        let Ok(bytes) = bytes else {
            self.fail(at, ScopeIssue::Refused);
            return PageOutcome::Failed;
        };
        if bytes > free_bytes {
            self.fail(at, ScopeIssue::Truncated);
            return PageOutcome::Failed;
        }

        chain.bytes += bytes;
        chain.invalid_rows = chain.invalid_rows.saturating_add(page.invalid_rows);
        chain.rows.extend(page.rows.into_iter().map(|value| Row {
            value,
            invalidated: false,
        }));
        if let Some(cursor) = page.next.filter(|_| !count_cut) {
            self.partial = Some((chain, cursor));
            return PageOutcome::Continued;
        }
        self.restarts = 0;
        self.recover(chain.observed, parent_matches);
        self.published = Some(chain);
        if count_cut {
            // The cut itself invalidates nothing: the held rows were read in
            // this chain, and only the rows beyond the cap are missing. An
            // invalidation `recover` did not clear stays.
            self.issue = Some(ScopeIssue::Truncated);
        }
        PageOutcome::Published
    }
}

impl<R> ReadScope<R> {
    /// Rows of the published and of the in-progress generation.
    fn generation_rows(&self) -> (usize, usize) {
        let rows = |chain: Option<&Chain<R>>| chain.map_or(0, |chain| chain.rows.len());
        (
            rows(self.published.as_ref()),
            rows(self.partial.as_ref().map(|(chain, _)| chain)),
        )
    }
}

fn add_rows(sum: (usize, usize), rows: (usize, usize)) -> (usize, usize) {
    (sum.0 + rows.0, sum.1 + rows.1)
}

/// The rows a chain may hold.
#[derive(Clone, Copy)]
struct RowLimit {
    /// The scope's own cap.
    cap: usize,
    /// At most `cap`, less where a global cap leaves less room.
    room: usize,
}

impl RowLimit {
    /// A scope that only its own cap limits.
    fn own(cap: usize) -> Self {
        Self { cap, room: cap }
    }
}

/// The scope's own cap, and the room a global cap leaves in both generations
/// after the rows of the other scopes.
fn row_limit(cap: usize, global: usize, others: (usize, usize)) -> RowLimit {
    RowLimit {
        cap,
        room: cap.min(global.saturating_sub(others.0.max(others.1))),
    }
}

struct GoalRead {
    scope: ReadScope<CockpitGoalRow>,
    project_readable: bool,
}

struct TaskRead {
    scope: ReadScope<CockpitTaskRow>,
    goal_version: Option<u64>,
}

#[derive(Default)]
struct Snapshot {
    projects: ReadScope<CockpitProjectRow>,
    goals: BTreeMap<ProjectId, GoalRead>,
    tasks: BTreeMap<(ProjectId, GoalId), TaskRead>,
    banner: Option<Banner>,
    revision: Uuid,
}

fn eligible_project(row: &CockpitProjectRow) -> bool {
    matches!(&row.body, Shown::Value { value } if value.state != ProjectState::Removed)
}

impl Snapshot {
    fn bytes(&self) -> usize {
        self.projects.bytes()
            + self
                .goals
                .values()
                .map(|read| read.scope.bytes())
                .sum::<usize>()
            + self
                .tasks
                .values()
                .map(|read| read.scope.bytes())
                .sum::<usize>()
    }

    /// Whether every generation keeps its count caps, so that the snapshot
    /// holds at most `COCKPIT_HELD_*` rows.
    fn within_caps(&self) -> bool {
        let goals = self
            .goals
            .values()
            .map(|read| read.scope.generation_rows())
            .fold((0, 0), add_rows);
        let tasks = self
            .tasks
            .values()
            .map(|read| read.scope.generation_rows())
            .fold((0, 0), add_rows);
        [
            (
                self.projects.generation_rows(),
                COCKPIT_PROJECTS,
                COCKPIT_HELD_PROJECTS,
            ),
            (goals, COCKPIT_CACHE_GOALS, COCKPIT_HELD_GOALS),
            (tasks, COCKPIT_CACHE_TASKS, COCKPIT_HELD_TASKS),
        ]
        .into_iter()
        .all(|((published, partial), cap, held)| {
            published <= cap && partial <= cap && published + partial <= held
        })
    }

    fn invalidate_all(&mut self, at: Observation) {
        fn invalidate<R>(scope: &mut ReadScope<R>, at: Observation) {
            scope.partial = None;
            scope.restarts = 0;
            scope.invalidate(at, UnknownReason::ReadFailed);
        }

        invalidate(&mut self.projects, at);
        for read in self.goals.values_mut() {
            invalidate(&mut read.scope, at);
        }
        for read in self.tasks.values_mut() {
            invalidate(&mut read.scope, at);
        }
    }

    fn invalidate_children(&mut self, scope: Scope, at: Observation) {
        if scope == Scope::Projects {
            for read in self.goals.values_mut() {
                read.scope.invalidate(at, UnknownReason::ReadFailed);
            }
        }
        for ((project, _), read) in &mut self.tasks {
            if scope == Scope::Projects || scope == Scope::Goals(*project) {
                read.scope.invalidate(at, UnknownReason::ReadFailed);
            }
        }
    }

    fn observe_projects(&mut self, rows: &[CockpitProjectRow], at: Observation) {
        for row in rows {
            let Some(goals) = self.goals.get_mut(&row.id) else {
                continue;
            };
            goals.project_readable = eligible_project(row);
            if !goals.project_readable {
                goals
                    .scope
                    .invalidate(at, UnknownReason::ChangedSinceObserved);
                for (_, tasks) in self
                    .tasks
                    .range_mut((row.id, GoalId(Uuid::nil()))..)
                    .take_while(|((project, _), _)| *project == row.id)
                {
                    tasks
                        .scope
                        .invalidate(at, UnknownReason::ChangedSinceObserved);
                }
            }
        }
    }

    fn observe_goals(&mut self, project: ProjectId, rows: &[CockpitGoalRow], at: Observation) {
        for row in rows {
            let Some(tasks) = self.tasks.get_mut(&(project, row.id)) else {
                continue;
            };
            let version = row.readable().then_some(row.version);
            if tasks.goal_version != version
                || (tasks.scope.invalidation.is_none()
                    && tasks.scope.published.as_ref().is_some_and(|chain| {
                        chain.task_header.map(|header| header.version) != version
                    }))
            {
                tasks
                    .scope
                    .invalidate(at, UnknownReason::ChangedSinceObserved);
            }
            tasks.goal_version = version;
        }
    }

    fn scope_exists(&self, scope: Scope) -> bool {
        match scope {
            Scope::Projects => true,
            Scope::Goals(project) => self.goals.contains_key(&project),
            Scope::Tasks(project, goal) => self.tasks.contains_key(&(project, goal)),
        }
    }

    fn cursor(&self, scope: Scope) -> Option<&Continuation> {
        match scope {
            Scope::Projects => self.projects.cursor(),
            Scope::Goals(project) => self.goals[&project].scope.cursor(),
            Scope::Tasks(project, goal) => self.tasks[&(project, goal)].scope.cursor(),
        }
    }

    fn fail(&mut self, scope: Scope, at: Observation, failure: Failure) {
        fn apply<R>(scope: &mut ReadScope<R>, at: Observation, failure: Failure) {
            match failure {
                Failure::Restart => scope.restart(at),
                Failure::Issue(issue) => scope.fail(at, issue),
            }
        }
        match scope {
            Scope::Projects => apply(&mut self.projects, at, failure),
            Scope::Goals(project) => apply(
                &mut self.goals.get_mut(&project).expect("Goals scope").scope,
                at,
                failure,
            ),
            Scope::Tasks(project, goal) => apply(
                &mut self
                    .tasks
                    .get_mut(&(project, goal))
                    .expect("Tasks scope")
                    .scope,
                at,
                failure,
            ),
        }
        if matches!(
            failure,
            Failure::Issue(ScopeIssue::Refused | ScopeIssue::TooLarge)
        ) {
            self.invalidate_children(scope, at);
        }
    }

    fn publish_projects(&mut self, pending: &mut VecDeque<Scope>) {
        let rows = &self
            .projects
            .published
            .as_ref()
            .expect("published Projects")
            .rows;
        let eligible = |project| {
            rows.binary_search_by_key(&project, |row| row.value.id)
                .is_ok_and(|index| eligible_project(&rows[index].value))
        };
        self.goals.retain(|project, _| eligible(*project));
        self.tasks.retain(|(project, _), _| eligible(*project));
        for row in rows.iter().filter(|row| eligible_project(&row.value)) {
            self.goals.entry(row.value.id).or_insert_with(|| {
                pending.push_back(Scope::Goals(row.value.id));
                GoalRead {
                    scope: ReadScope::default(),
                    project_readable: true,
                }
            });
        }
    }

    fn publish_goals(&mut self, project: ProjectId, pending: &mut VecDeque<Scope>) {
        let rows = &self.goals[&project]
            .scope
            .published
            .as_ref()
            .expect("published Goals")
            .rows;
        self.tasks.retain(|(parent, goal), _| {
            *parent != project
                || rows
                    .binary_search_by_key(goal, |row| row.value.id)
                    .is_ok_and(|index| rows[index].value.readable())
        });
        for row in rows.iter().filter(|row| row.value.readable()) {
            self.tasks
                .entry((project, row.value.id))
                .or_insert_with(|| {
                    pending.push_back(Scope::Tasks(project, row.value.id));
                    TaskRead {
                        scope: ReadScope::default(),
                        goal_version: Some(row.value.version),
                    }
                });
        }
    }
}

#[derive(Clone, Copy)]
enum Failure {
    Restart,
    Issue(ScopeIssue),
}

enum Reply {
    Projects(Page<CockpitProjectRow>),
    Goals(Page<CockpitGoalRow>),
    Tasks(Page<CockpitTaskRow>),
    Failure(Failure),
}

fn verified_page<R: ProjectionRow>(
    page: Page<R>,
    after: Option<&Continuation>,
    epoch: u64,
) -> Option<Page<R>> {
    // Rows lie after the request's cursor and at or before the page's own.
    let first = page.rows.first().map(ProjectionRow::key);
    let last = page.rows.last().map(ProjectionRow::key);
    if page.rows.len() > COCKPIT_PAGE_MAXIMUM
        || page
            .rows
            .windows(2)
            .any(|rows| rows[0].id() >= rows[1].id())
        || first
            .zip(after)
            .is_some_and(|(first, after)| first.as_str() <= after.after.as_str())
        || last
            .zip(page.next.as_ref())
            .is_some_and(|(last, next)| last.as_str() > next.after.as_str())
        || page.next.as_ref().is_some_and(|next| {
            next.epoch != epoch
                || next.goal_version != page.header.map(|header| header.version)
                || after.is_some_and(|after| next.after.as_str() <= after.after.as_str())
        })
    {
        return None;
    }
    Some(page)
}

impl Reply {
    fn from_response(
        response: ControlResponse,
        scope: Scope,
        id: Uuid,
        epoch: u64,
        after: Option<&Continuation>,
    ) -> Option<Self> {
        match response {
            ControlResponse::CockpitProjectPage {
                epoch: found,
                rows,
                invalid_rows,
                next,
            } if scope == Scope::Projects && found == epoch => verified_page(
                Page {
                    rows,
                    invalid_rows,
                    next: next.map(Into::into),
                    header: None,
                },
                after,
                epoch,
            )
            .map(Self::Projects),
            ControlResponse::CockpitGoalPage {
                project,
                epoch: found,
                rows,
                invalid_rows,
                next,
            } if scope == Scope::Goals(project) && found == epoch => verified_page(
                Page {
                    rows,
                    invalid_rows,
                    next: next.map(Into::into),
                    header: None,
                },
                after,
                epoch,
            )
            .map(Self::Goals),
            ControlResponse::CockpitTaskPage {
                project,
                goal,
                epoch: found,
                rows,
                invalid_rows,
                next,
                goal_version,
                header,
            } if scope == Scope::Tasks(project, goal) && found == epoch => {
                let header = Some(TaskHeader {
                    version: goal_version,
                    value: header,
                });
                verified_page(
                    Page {
                        rows,
                        invalid_rows,
                        next: next.map(Into::into),
                        header,
                    },
                    after,
                    epoch,
                )
                .map(Self::Tasks)
            }
            ControlResponse::Rejected { request_id }
                if request_id.is_none_or(|reply| reply == id) =>
            {
                Some(Self::Failure(Failure::Issue(ScopeIssue::Refused)))
            }
            ControlResponse::Unavailable { request_id, reason } if request_id == id => {
                let failure = match reason {
                    UnavailableReason::ReadScopeChanged | UnavailableReason::ReadCursorInvalid => {
                        Failure::Restart
                    }
                    UnavailableReason::ReadProjectionTooLarge => {
                        Failure::Issue(ScopeIssue::TooLarge)
                    }
                    UnavailableReason::ReadKeyUnrepresentable => {
                        Failure::Issue(ScopeIssue::Refused)
                    }
                    _ => return None,
                };
                Some(Self::Failure(failure))
            }
            _ => None,
        }
    }
}

pub(crate) struct Sweep {
    snapshot: Snapshot,
    identity: Option<ServiceIdentity>,
    pending: VecDeque<Scope>,
    finished: VecDeque<Scope>,
    focus: Option<ProjectId>,
    focus_next: bool,
    next_sweep: Option<Instant>,
    backoff_until: Option<Instant>,
    sequence: u64,
    association: Option<AssociationInput>,
}

/// The association input of the snapshot at `revision`, numbered by an
/// epoch that changes only when that input changes.
struct AssociationInput {
    revision: Uuid,
    epoch: u64,
    projection: Arc<assoc::Projection>,
}

impl Default for Sweep {
    fn default() -> Self {
        Self {
            snapshot: Snapshot::default(),
            identity: None,
            pending: VecDeque::from([Scope::Projects]),
            finished: VecDeque::new(),
            focus: None,
            focus_next: false,
            next_sweep: None,
            backoff_until: None,
            sequence: 0,
            association: None,
        }
    }
}

impl Sweep {
    #[cfg(test)]
    pub(crate) fn set_focus(&mut self, project: Option<ProjectId>) {
        self.focus = project;
    }

    fn observe(&mut self) -> Observation {
        self.sequence += 1;
        // A sequence breaks ties between replies received at the same clock tick.
        Observation {
            at: Instant::now(),
            wall_ms: domain::now_ms(),
            sequence: self.sequence,
        }
    }

    /// A Project last received as `Removed` or `Withheld` has unknown state,
    /// so its Goals are not requested until a Projects page shows it readable.
    fn requestable(&self, scope: Scope) -> bool {
        match scope {
            Scope::Goals(project) => self
                .snapshot
                .goals
                .get(&project)
                .is_some_and(|read| read.project_readable),
            Scope::Projects | Scope::Tasks(_, _) => true,
        }
    }

    fn next_scope(&mut self) -> Scope {
        if !self.pending.iter().any(|scope| self.requestable(*scope)) {
            // Start the next round. Held-back scopes stay queued behind it.
            let held_back = std::mem::take(&mut self.pending);
            self.pending = std::mem::take(&mut self.finished);
            self.pending.extend(held_back);
        }
        let is_focus = |scope: &Scope| self.focus.is_some() && scope.project() == self.focus;
        let index = self
            .pending
            .iter()
            .position(|scope| self.requestable(*scope) && is_focus(scope) == self.focus_next)
            .or_else(|| {
                self.pending
                    .iter()
                    .position(|scope| self.requestable(*scope))
            });
        match index {
            Some(index) => self.pending[index],
            None => {
                // The Projects scope is always queued; restore it if not.
                self.pending.push_front(Scope::Projects);
                Scope::Projects
            }
        }
    }

    fn take_turn(&mut self, scope: Scope) {
        // Keep the turn queued until the exchange ends, including if the
        // caller drops the sweep future during discovery or the request.
        let index = self
            .pending
            .iter()
            .position(|candidate| *candidate == scope)
            .expect("the in-flight scope is still queued");
        self.pending.remove(index);
        self.focus_next = self.focus.is_none() || scope.project() != self.focus;
    }

    fn reset_identity(&mut self, identity: ServiceIdentity) {
        self.identity = Some(identity);
        self.snapshot = Snapshot::default();
        self.snapshot.revision = Uuid::new_v4();
        self.pending = VecDeque::from([Scope::Projects]);
        self.finished.clear();
        self.focus_next = false;
    }

    fn connection_failed(&mut self, scope: Scope, banner: Banner) {
        self.take_turn(scope);
        let at = self.observe();
        self.snapshot.banner = Some(banner);
        self.snapshot.revision = Uuid::new_v4();
        if self.identity.is_some() {
            self.snapshot.invalidate_all(at);
        }
        if banner == Banner::Unreachable {
            self.backoff_until = Some(at.at + COCKPIT_TIMEOUT_BACKOFF);
        }
        self.pending.push_back(scope);
    }

    /// Run the due turns. The sweep deadline only decides whether a new turn
    /// starts. A started turn, the first included, runs to its end within
    /// `COCKPIT_DISCOVER_TIMEOUT` and `COCKPIT_REQUEST_TIMEOUT`, so a slow
    /// rrxd still advances, and one sweep can outlast the deadline by the
    /// stage timeouts of its last turn.
    #[cfg(test)]
    pub(crate) async fn run(&mut self, transport: &mut impl Transport) {
        self.run_serving(transport, None).await;
    }

    async fn run_serving(
        &mut self,
        transport: &mut impl Transport,
        mut requests: Option<&mut mpsc::Receiver<OverviewRequest>>,
    ) {
        let start = Instant::now();
        if self.next_sweep.is_some_and(|next| start < next)
            || self.backoff_until.is_some_and(|until| start < until)
        {
            return;
        }
        self.next_sweep = Some(start + COCKPIT_SWEEP_INTERVAL);
        let deadline = start + COCKPIT_SWEEP_DEADLINE;
        // Response bytes, including the newline that frames each response.
        let mut bytes = 0;
        for _ in 0..COCKPIT_SWEEP_REQUESTS {
            if Instant::now() >= deadline || bytes + READ_PAGE_BYTES + 1 > COCKPIT_SWEEP_BYTES {
                break;
            }
            let mut scope = self.next_scope();
            let discovered = self
                .alongside_overviews(
                    time::timeout(COCKPIT_DISCOVER_TIMEOUT, transport.discover()),
                    &mut requests,
                )
                .await;
            let (identity, connection) = match discovered {
                Ok(Discovery::Valid(identity, connection)) => (identity, connection),
                Ok(Discovery::Absent) => {
                    self.connection_failed(scope, Banner::Absent);
                    break;
                }
                Ok(Discovery::Invalid) | Err(_) => {
                    self.connection_failed(scope, Banner::Unavailable);
                    break;
                }
            };
            if self.identity.as_ref().is_none_or(|known| {
                (known.epoch, &known.instance) != (identity.epoch, &identity.instance)
            }) {
                self.reset_identity(identity.clone());
                scope = Scope::Projects;
            }
            // The cursor of this request; overview answers meanwhile do not
            // change it, and the reply is checked against the cursor sent.
            let cursor = self.snapshot.cursor(scope).cloned();
            let id = Uuid::new_v4();
            let response = self
                .alongside_overviews(
                    time::timeout(
                        COCKPIT_REQUEST_TIMEOUT,
                        transport.request(connection, &identity, id, scope.action(cursor.as_ref())),
                    ),
                    &mut requests,
                )
                .await;
            let response = match response {
                Ok(Ok(response)) => response,
                Ok(Err(_)) | Err(_) => {
                    self.connection_failed(scope, Banner::Unreachable);
                    break;
                }
            };
            let (response, size) = response;
            let Some(reply) =
                Reply::from_response(response, scope, id, identity.epoch, cursor.as_ref())
                    .filter(|_| size <= READ_PAGE_BYTES)
            else {
                self.connection_failed(scope, Banner::Unreachable);
                break;
            };
            bytes += size + 1;
            self.snapshot.banner = None;
            self.take_turn(scope);
            self.apply(scope, reply);
        }
    }

    async fn alongside_overviews<T>(
        &mut self,
        future: impl Future<Output = T>,
        requests: &mut Option<&mut mpsc::Receiver<OverviewRequest>>,
    ) -> T {
        tokio::pin!(future);
        if let Some(requests) = requests {
            loop {
                tokio::select! {
                    biased;
                    reply = &mut future => return reply,
                    request = requests.recv() => match request {
                        Some(request) => self.answer_overview(request),
                        None => break,
                    },
                }
            }
        }
        future.await
    }

    fn apply(&mut self, scope: Scope, reply: Reply) {
        let at = self.observe();
        self.snapshot.revision = Uuid::new_v4();
        let free_bytes = COCKPIT_SNAPSHOT_BYTES.saturating_sub(self.snapshot.bytes());
        let outcome = match (scope, reply) {
            (Scope::Projects, Reply::Projects(page)) => {
                self.snapshot.observe_projects(&page.rows, at);
                let projects = &mut self.snapshot.projects;
                let limit = RowLimit::own(COCKPIT_PROJECTS);
                let outcome = projects.receive(page, at, limit, free_bytes, true);
                if matches!(outcome, PageOutcome::Published) {
                    self.snapshot.publish_projects(&mut self.pending);
                }
                outcome
            }
            (Scope::Goals(project), Reply::Goals(page)) => {
                self.snapshot.observe_goals(project, &page.rows, at);
                let others = self
                    .snapshot
                    .goals
                    .iter()
                    .filter(|(id, _)| **id != project)
                    .map(|(_, read)| read.scope.generation_rows())
                    .fold((0, 0), add_rows);
                let read = self.snapshot.goals.get_mut(&project).expect("Goals scope");
                let allowed = row_limit(COCKPIT_GOALS_PER_PROJECT, COCKPIT_CACHE_GOALS, others);
                let parent_matches =
                    read.project_readable && !self.snapshot.projects.blocks_children;
                let outcome = read
                    .scope
                    .receive(page, at, allowed, free_bytes, parent_matches);
                if matches!(outcome, PageOutcome::Published) {
                    self.snapshot.publish_goals(project, &mut self.pending);
                }
                outcome
            }
            (Scope::Tasks(project, goal), Reply::Tasks(page)) => {
                let others = self
                    .snapshot
                    .tasks
                    .iter()
                    .filter(|(ids, _)| **ids != (project, goal))
                    .map(|(_, read)| read.scope.generation_rows())
                    .fold((0, 0), add_rows);
                let parent = &self.snapshot.goals[&project];
                let read = self
                    .snapshot
                    .tasks
                    .get_mut(&(project, goal))
                    .expect("Tasks scope");
                let parent_matches = parent.project_readable
                    && !self.snapshot.projects.blocks_children
                    && !parent.scope.blocks_children
                    && read.goal_version.is_some()
                    && read.goal_version == page.header.map(|header| header.version);
                read.scope.receive(
                    page,
                    at,
                    row_limit(COCKPIT_CACHE_TASKS, COCKPIT_CACHE_TASKS, others),
                    free_bytes,
                    parent_matches,
                )
            }
            (_, Reply::Failure(failure)) => {
                self.snapshot.fail(scope, at, failure);
                PageOutcome::Failed
            }
            _ => unreachable!("reply scope was checked"),
        };
        debug_assert!(self.snapshot.within_caps(), "a generation over its cap");
        self.pending
            .retain(|scope| self.snapshot.scope_exists(*scope));
        self.finished
            .retain(|scope| self.snapshot.scope_exists(*scope));
        if matches!(outcome, PageOutcome::Continued) {
            self.pending.push_back(scope);
        } else {
            self.finished.push_back(scope);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub(crate) enum StatusReason {
    Stored(CockpitStateReason),
    Unknown(UnknownReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct DisplayedStatus {
    pub status: CockpitStatus,
    pub reason: StatusReason,
    pub observed_at_ms: Option<i64>,
    pub age_ms: Option<u64>,
}

impl DisplayedStatus {
    fn new(
        now: Instant,
        observed: Option<Observation>,
        stored: Option<CockpitState>,
        invalid: Option<UnknownReason>,
    ) -> Self {
        let (status, reason) = match (invalid, stored) {
            (Some(reason), _) => (CockpitStatus::Unknown, StatusReason::Unknown(reason)),
            (None, Some(stored)) => (stored.status, StatusReason::Stored(stored.reason)),
            (None, None) => {
                let reason = if observed.is_some() {
                    UnknownReason::Unreadable
                } else {
                    UnknownReason::NotRead
                };
                (CockpitStatus::Unknown, StatusReason::Unknown(reason))
            }
        };
        Self {
            status,
            reason,
            observed_at_ms: observed.map(|at| at.wall_ms),
            age_ms: observed.map(|at| at.age_ms(now)),
        }
    }
}

fn shown<T>(value: &Shown<T>) -> Option<&T> {
    match value {
        Shown::Value { value } => Some(value),
        _ => None,
    }
}

fn withheld<T>(value: &Shown<T>) -> Option<Withheld> {
    match value {
        Shown::Withheld { reason } => Some(*reason),
        _ => None,
    }
}

impl<R> ReadScope<R> {
    fn unknown(&self, row: Option<&Row<R>>) -> Option<UnknownReason> {
        self.invalidation.map(|invalid| invalid.reason).or_else(|| {
            row.filter(|row| row.invalidated)
                .map(|_| UnknownReason::ChangedSinceObserved)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub(crate) struct OverviewCursor(String);

impl OverviewCursor {
    fn new(revision: Uuid, offset: usize) -> Self {
        Self(format!("{revision}:{offset}"))
    }

    fn offset(&self, revision: Uuid) -> Option<usize> {
        let (generation, offset) = self.0.split_once(':')?;
        (Uuid::parse_str(generation).ok()? == revision).then_some(())?;
        offset.parse().ok()
    }
}

#[derive(Serialize)]
pub(crate) struct OverviewPage<'a> {
    pub banner: Option<Banner>,
    pub items: Vec<OverviewItem<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub terminals: Vec<serde_json::Value>,
    pub next: Option<OverviewCursor>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum OverviewItem<'a> {
    Scope {
        scope: Scope,
        issue: Option<ScopeIssue>,
        unknown: Option<UnknownReason>,
        observed_at_ms: Option<i64>,
        retained_rows: usize,
        invalid_rows: u32,
    },
    Project {
        id: ProjectId,
        version: u64,
        state: Option<ProjectState>,
        observed_at_ms: i64,
        age_ms: u64,
        blocked_reason: Option<&'a str>,
        details: Option<ProjectDetails<'a>>,
        withheld: Option<Withheld>,
        unknown: Option<UnknownReason>,
    },
    Goal {
        project: ProjectId,
        id: GoalId,
        version: u64,
        title: Option<&'a Shown<String>>,
        withheld: Option<Withheld>,
        status: DisplayedStatus,
        human_waits: Option<usize>,
    },
    Task {
        project: ProjectId,
        goal: GoalId,
        id: TaskId,
        version: u64,
        details: Option<TaskDetails<'a>>,
        withheld: Option<Withheld>,
        status: DisplayedStatus,
    },
}

#[derive(Serialize)]
pub(crate) struct ProjectDetails<'a> {
    name: &'a Shown<String>,
    root: &'a Shown<PathBuf>,
    worktree_root: &'a Shown<PathBuf>,
    base_branch: &'a Shown<String>,
    repository: &'a Shown<CockpitRepositoryIdentity>,
    updated_at: i64,
}

impl<'a> From<&'a CockpitProjectFields> for ProjectDetails<'a> {
    fn from(fields: &'a CockpitProjectFields) -> Self {
        Self {
            name: &fields.name,
            root: &fields.root,
            worktree_root: &fields.worktree_root,
            base_branch: &fields.base_branch,
            repository: &fields.repository,
            updated_at: fields.updated_at,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct TaskDetails<'a> {
    phase: &'a Shown<CockpitPhase>,
    title: &'a Shown<String>,
    issue: Option<u64>,
    worktree: &'a Shown<PathBuf>,
    branch: &'a Shown<String>,
    location_source: CockpitLocationSource,
    updated_at: i64,
}

impl<'a> From<&'a CockpitTaskFields> for TaskDetails<'a> {
    fn from(fields: &'a CockpitTaskFields) -> Self {
        Self {
            phase: &fields.phase,
            title: &fields.title,
            issue: fields.issue,
            worktree: &fields.worktree,
            branch: &fields.branch,
            location_source: fields.location_source,
            updated_at: fields.updated_at,
        }
    }
}

fn scope_item<R>(scope: Scope, read: &ReadScope<R>) -> OverviewItem<'static> {
    let published = read.published.as_ref();
    OverviewItem::Scope {
        scope,
        issue: read.issue,
        unknown: read
            .unknown(None)
            .or_else(|| published.is_none().then_some(UnknownReason::NotRead)),
        observed_at_ms: published.map(|chain| chain.observed.wall_ms),
        retained_rows: published.map_or(0, |chain| chain.rows.len()),
        invalid_rows: published.map_or(0, |chain| chain.invalid_rows),
    }
}

fn task_status(
    read: &ReadScope<CockpitTaskRow>,
    chain: &Chain<CockpitTaskRow>,
    row: &Row<CockpitTaskRow>,
    now: Instant,
) -> DisplayedStatus {
    DisplayedStatus::new(
        now,
        Some(chain.observed),
        shown(&row.value.body).map(|fields| fields.status),
        read.unknown(Some(row)),
    )
}

impl Snapshot {
    /// The association input. `projects_complete` and `tasks_complete` say
    /// whether every row that could match was read: a skipped or unread row
    /// leaves its flag false.
    fn association_projection(&self) -> assoc::Projection {
        fn whole<R>(read: &ReadScope<R>) -> Option<&Chain<R>> {
            read.published.as_ref().filter(|chain| {
                read.issue.is_none() && read.unknown(None).is_none() && chain.invalid_rows == 0
            })
        }
        let mut result = assoc::Projection::default();
        let projects = whole(&self.projects);
        result.projects_complete = projects.is_some();
        result.tasks_complete = projects.is_some();
        for row in projects.map_or(&[][..], |chain| chain.rows.as_slice()) {
            let Some(fields) =
                shown(&row.value.body).filter(|_| self.projects.unknown(Some(row)).is_none())
            else {
                result.projects_complete = false;
                result.tasks_complete = false;
                continue;
            };
            if fields.state == ProjectState::Removed {
                continue;
            }
            // Every Goal of a readable Project, and every Task of each Goal.
            let goals = self
                .goals
                .get(&row.value.id)
                .and_then(|read| whole(&read.scope));
            let goals_read = goals.is_some_and(|chain| {
                chain.rows.iter().all(|goal| {
                    self.tasks
                        .get(&(row.value.id, goal.value.id))
                        .and_then(|read| whole(&read.scope))
                        .is_some()
                })
            });
            result.tasks_complete &= goals_read;
            if fields.state != ProjectState::Registered {
                continue;
            }
            match (
                shown(&fields.root),
                shown(&fields.base_branch),
                shown(&fields.repository),
            ) {
                (Some(root), Some(base), Some(repository)) => {
                    result.projects.push(assoc::Project {
                        id: row.value.id,
                        root: root.clone(),
                        base: base.clone(),
                        repository: repository.clone(),
                    });
                }
                _ => result.projects_complete = false,
            }
        }
        for (&(project, goal), read) in &self.tasks {
            let Some(chain) = &read.scope.published else {
                continue;
            };
            for row in &chain.rows {
                let Some(fields) =
                    shown(&row.value.body).filter(|_| read.scope.unknown(Some(row)).is_none())
                else {
                    result.tasks_complete = false;
                    continue;
                };
                match &fields.worktree {
                    Shown::Value { value: path } => result.tasks.push(assoc::Task {
                        project,
                        goal,
                        id: row.value.id,
                        issue: fields.issue,
                        path: path.clone(),
                        phase: fields.phase.clone(),
                        branch: fields.branch.clone(),
                        location_source: fields.location_source,
                    }),
                    // A Task without a location is in no worktree.
                    Shown::Absent {} => {}
                    Shown::Withheld { .. } => result.tasks_complete = false,
                }
            }
        }
        result
    }

    fn goal_status(
        &self,
        project: ProjectId,
        read: &ReadScope<CockpitGoalRow>,
        chain: &Chain<CockpitGoalRow>,
        row: &Row<CockpitGoalRow>,
        now: Instant,
    ) -> (DisplayedStatus, Option<usize>) {
        let goals_status = DisplayedStatus::new(
            now,
            Some(chain.observed),
            shown(&row.value.body).map(|fields| fields.status),
            read.unknown(Some(row)),
        );
        let Some(task_read) = self.tasks.get(&(project, row.value.id)) else {
            return (goals_status, None);
        };
        let Some(tasks) = &task_read.scope.published else {
            return (goals_status, None);
        };
        let status = if tasks.observed.sequence > chain.observed.sequence {
            let stored = match tasks.task_header.map(|header| header.value) {
                Some(CockpitGoalHeader::Readable { status, .. }) => Some(status),
                _ => None,
            };
            DisplayedStatus::new(
                now,
                Some(tasks.observed),
                stored,
                task_read.scope.unknown(None).or_else(|| {
                    read.invalidation
                        .filter(|invalid| tasks.observed.sequence <= invalid.at.sequence)
                        .map(|invalid| invalid.reason)
                }),
            )
        } else {
            goals_status
        };

        // A truncated Tasks scope lacks rows beyond the cap, so its waits
        // cannot be counted.
        let count = (task_read.scope.invalidation.is_none()
            && task_read.scope.issue.is_none()
            && tasks.invalid_rows == 0
            && !matches!(status.reason, StatusReason::Unknown(_)))
        .then(|| {
            tasks.rows.iter().try_fold(
                usize::from(status.status == CockpitStatus::WaitingForHuman),
                |count, row| {
                    let displayed = task_status(&task_read.scope, tasks, row, now);
                    matches!(displayed.reason, StatusReason::Stored(_)).then_some(
                        count + usize::from(displayed.status == CockpitStatus::WaitingForHuman),
                    )
                },
            )
        })
        .flatten();
        (status, count)
    }

    fn items(&self, now: Instant) -> impl Iterator<Item = OverviewItem<'_>> {
        let projects = std::iter::once(scope_item(Scope::Projects, &self.projects)).chain(
            self.projects
                .published
                .iter()
                .flat_map(|chain| chain.rows.iter().map(|row| (chain.observed, row)))
                .map(move |(observed, row)| {
                    let unknown = self.projects.unknown(Some(row));
                    let fields = shown(&row.value.body);
                    let current = fields.filter(|_| unknown.is_none());
                    OverviewItem::Project {
                        id: row.value.id,
                        version: row.value.version,
                        state: current.map(|fields| fields.state),
                        observed_at_ms: observed.wall_ms,
                        age_ms: observed.age_ms(now),
                        blocked_reason: current.and_then(|fields| fields.blocked_reason.as_deref()),
                        details: fields.map(Into::into),
                        withheld: withheld(&row.value.body),
                        unknown: unknown
                            .or_else(|| fields.is_none().then_some(UnknownReason::Unreadable)),
                    }
                }),
        );
        let goals = self.goals.iter().flat_map(move |(&project, read)| {
            std::iter::once(scope_item(Scope::Goals(project), &read.scope)).chain(
                read.scope.published.iter().flat_map(move |chain| {
                    chain.rows.iter().map(move |row| {
                        let (status, human_waits) =
                            self.goal_status(project, &read.scope, chain, row, now);
                        OverviewItem::Goal {
                            project,
                            id: row.value.id,
                            version: row.value.version,
                            title: shown(&row.value.body).map(|fields| &fields.title),
                            withheld: withheld(&row.value.body),
                            status,
                            human_waits,
                        }
                    })
                }),
            )
        });
        let tasks = self.tasks.iter().flat_map(move |(&(project, goal), read)| {
            std::iter::once(scope_item(Scope::Tasks(project, goal), &read.scope)).chain(
                read.scope.published.iter().flat_map(move |chain| {
                    chain.rows.iter().map(move |row| OverviewItem::Task {
                        project,
                        goal,
                        id: row.value.id,
                        version: row.value.version,
                        details: shown(&row.value.body).map(Into::into),
                        withheld: withheld(&row.value.body),
                        status: task_status(&read.scope, chain, row, now),
                    })
                }),
            )
        });
        projects.chain(goals).chain(tasks)
    }

    fn overview(
        &self,
        cursor: Option<&OverviewCursor>,
        now: Instant,
        page_bytes: usize,
    ) -> anyhow::Result<OverviewPage<'_>> {
        let mut offset = cursor
            .and_then(|cursor| cursor.offset(self.revision))
            .unwrap_or(0);
        let items_at = |offset| self.items(now).skip(offset).peekable();
        let mut items = items_at(offset);
        if offset != 0 && items.peek().is_none() {
            offset = 0;
            items = items_at(offset);
        }
        let mut page = OverviewPage {
            banner: self.banner,
            items: Vec::new(),
            terminals: Vec::new(),
            next: None,
        };
        let mut rows_bytes = 0;
        while let Some(item) = items.next() {
            let item_bytes = encoded_len(&item)? + usize::from(!page.items.is_empty());
            let next = items
                .peek()
                .map(|_| OverviewCursor::new(self.revision, offset + page.items.len() + 1));
            let envelope = OverviewPage {
                banner: self.banner,
                items: Vec::new(),
                terminals: Vec::new(),
                next: next.clone(),
            };
            if encoded_len(&envelope)? + rows_bytes + item_bytes > page_bytes {
                anyhow::ensure!(
                    !page.items.is_empty(),
                    "cockpit overview item exceeds page budget"
                );
                break;
            }
            rows_bytes += item_bytes;
            page.items.push(item);
            page.next = next;
        }
        Ok(page)
    }
}

impl Sweep {
    #[cfg(test)]
    pub(crate) fn overview(
        &self,
        cursor: Option<&OverviewCursor>,
    ) -> anyhow::Result<OverviewPage<'_>> {
        self.snapshot
            .overview(cursor, Instant::now(), COCKPIT_OVERVIEW_PAGE_BYTES)
    }

    /// The association input now. Its epoch changes when the input derived
    /// from the snapshot changes (a row, a version, an invalidation, an rrxd
    /// failure), not when an unchanged scope is read again.
    fn association_basis(&mut self) -> assoc::Basis {
        let revision = self.snapshot.revision;
        if self
            .association
            .as_ref()
            .is_none_or(|input| input.revision != revision)
        {
            let projection = self.snapshot.association_projection();
            match &mut self.association {
                Some(input) if *input.projection == projection => input.revision = revision,
                previous => {
                    let epoch = previous.as_ref().map_or(0, |input| input.epoch + 1);
                    *previous = Some(AssociationInput {
                        revision,
                        epoch,
                        projection: Arc::new(projection),
                    });
                }
            }
        }
        let input = self.association.as_ref().expect("association input");
        assoc::Basis {
            epoch: input.epoch,
            current: assoc::Current {
                epoch: Some(input.epoch),
                reason: self
                    .snapshot
                    .banner
                    .map_or("projection_changed", Banner::reason),
            },
            projection: Arc::clone(&input.projection),
        }
    }

    fn answer_overview(&mut self, request: OverviewRequest) {
        let (cursor, focus, terminals, reply) = match request {
            OverviewRequest::Page {
                cursor,
                focus,
                terminals,
                reply,
            } => (cursor, focus, terminals, reply),
            OverviewRequest::Association(reply) => {
                if !reply.is_closed() {
                    let _ = reply.send(self.association_basis());
                }
                return;
            }
        };
        if reply.is_closed() {
            return;
        }
        self.focus = focus;
        // The terminal rows and the page come from this one snapshot: an
        // association from another projection epoch shows none of its values.
        let current = self.association_basis().current;
        let terminals = terminals(&current);
        let page = (|| {
            let extra = if terminals.is_empty() {
                0
            } else {
                r#","terminals":"#.len() + encoded_len(&terminals)?
            };
            let mut page = self.snapshot.overview(
                cursor.as_ref(),
                Instant::now(),
                COCKPIT_OVERVIEW_PAGE_BYTES
                    .checked_sub(extra)
                    .ok_or_else(|| anyhow::anyhow!("terminal overview exceeds page budget"))?,
            )?;
            page.terminals = terminals;
            Ok(serde_json::to_vec(&page)?)
        })();
        let _ = reply.send(page);
    }
}

/// Builds the terminal entries of one overview page for the projection epoch
/// of the snapshot that the page is built from.
pub(in crate::cockpit) type TerminalRows =
    Box<dyn FnOnce(&assoc::Current) -> Vec<serde_json::Value> + Send>;

enum OverviewRequest {
    Page {
        cursor: Option<OverviewCursor>,
        focus: Option<ProjectId>,
        terminals: TerminalRows,
        reply: oneshot::Sender<anyhow::Result<Vec<u8>>>,
    },
    Association(oneshot::Sender<assoc::Basis>),
}

#[derive(Clone)]
pub(crate) struct OverviewClient {
    requests: mpsc::Sender<OverviewRequest>,
    classifier: Option<Arc<assoc::Classifier>>,
}

impl OverviewClient {
    fn new(requests: mpsc::Sender<OverviewRequest>) -> Self {
        Self {
            requests,
            classifier: None,
        }
    }

    pub(crate) fn channel() -> (Self, impl FnOnce(PathBuf) -> tokio::task::JoinHandle<()>) {
        let (send, mut receive) = mpsc::channel(COCKPIT_CONNECTIONS);
        let start = move |state| {
            tokio::spawn(async move {
                let mut sweep = Sweep::default();
                let mut transport = RrxdTransport::new(state);
                let mut interval = time::interval(COCKPIT_SWEEP_INTERVAL);
                interval.set_missed_tick_behavior(time::MissedTickBehavior::Delay);
                loop {
                    tokio::select! {
                        _ = interval.tick() => sweep.run_serving(&mut transport, Some(&mut receive)).await,
                        request = receive.recv() => match request {
                            Some(request) => sweep.answer_overview(request),
                            None => break,
                        },
                    }
                }
            })
        };
        (Self::new(send), start)
    }

    /// Classify terminals with the local socket's classifier, the one that
    /// bind and unbind confirmations use: one set of in-flight working
    /// directories and one worker cap for every association.
    pub(crate) fn with_classifier_of(mut self, local: &super::local_socket::LocalSocket) -> Self {
        self.classifier = Some(local.classifier());
        self
    }

    /// Serve a fixed registered projection to the real association path.
    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn association_fixture(projection: assoc::Projection, home: PathBuf) -> Self {
        let (send, mut receive) = mpsc::channel(COCKPIT_CONNECTIONS);
        let snapshot = Snapshot::default();
        let mut sweep = Sweep {
            association: Some(AssociationInput {
                revision: snapshot.revision,
                epoch: 0,
                projection: Arc::new(projection),
            }),
            snapshot,
            ..Sweep::default()
        };
        tokio::spawn(async move {
            while let Some(request) = receive.recv().await {
                sweep.answer_overview(request);
            }
        });
        Self {
            requests: send,
            classifier: Some(Arc::new(assoc::Classifier::for_test(home))),
        }
    }

    /// Whether this client classifies with `classifier`'s shared state.
    #[cfg(test)]
    pub(super) fn classifier_is(&self, classifier: &assoc::Classifier) -> bool {
        self.classifier
            .as_ref()
            .is_some_and(|own| own.same(classifier))
    }

    /// Classify `targets`, or the typed reason why no classification ran.
    /// `None` when this client has no association set up.
    pub(super) async fn associate(
        &self,
        targets: Vec<(super::server::TargetToken, PathBuf)>,
    ) -> Option<Result<assoc::Observations, &'static str>> {
        let classifier = self.classifier.as_ref()?;
        Some(classifier.poll(self.basis(), targets).await)
    }

    async fn basis(&self) -> Option<assoc::Basis> {
        let (reply, received) = oneshot::channel();
        self.requests
            .try_send(OverviewRequest::Association(reply))
            .ok()?;
        received.await.ok()
    }

    /// The projection epoch that a terminal association must carry to show
    /// values from the projection.
    pub(super) async fn association_current(&self) -> assoc::Current {
        self.basis()
            .await
            .map_or_else(assoc::Current::default, |basis| basis.current)
    }

    #[cfg(test)]
    pub(crate) async fn page(
        &self,
        cursor: Option<OverviewCursor>,
        focus: Option<ProjectId>,
    ) -> anyhow::Result<Vec<u8>> {
        self.page_with_terminals(cursor, focus, Box::new(|_: &assoc::Current| Vec::new()))
            .await
    }

    /// One overview page. `terminals` runs in the sweep, against the same
    /// snapshot as the page.
    pub(in crate::cockpit) async fn page_with_terminals(
        &self,
        cursor: Option<OverviewCursor>,
        focus: Option<ProjectId>,
        terminals: TerminalRows,
    ) -> anyhow::Result<Vec<u8>> {
        let (reply, received) = oneshot::channel();
        self.requests
            .try_send(OverviewRequest::Page {
                cursor,
                focus,
                terminals,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("cockpit overview queue unavailable"))?;
        received.await?
    }
}

#[cfg(test)]
pub(crate) mod tests;
