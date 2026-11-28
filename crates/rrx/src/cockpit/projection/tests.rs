use super::*;
use crate::domain::{GoalState, TaskState};
use std::{cell::Cell, collections::BTreeSet, rc::Rc};

const EPOCH: u64 = 7;
const VERSION: u64 = 1;
const WAIT: CockpitState = CockpitState {
    status: CockpitStatus::WaitingForHuman,
    reason: CockpitStateReason::GoalWaitingHuman,
};
const ACTIVE: CockpitState = CockpitState {
    status: CockpitStatus::Active,
    reason: CockpitStateReason::GoalRunning,
};

fn project(id: usize) -> ProjectId {
    ProjectId(uuid(id))
}

fn goal(id: usize) -> GoalId {
    GoalId(uuid(id))
}

fn uuid(id: usize) -> Uuid {
    Uuid::from_u128(id as u128)
}

fn value<T>(value: T) -> Shown<T> {
    Shown::Value { value }
}

fn project_row(id: usize, state: ProjectState) -> CockpitProjectRow {
    CockpitProjectRow {
        id: project(id),
        version: VERSION,
        body: value(CockpitProjectFields {
            name: value(format!("Project {id}")),
            state,
            blocked_reason: None,
            root: Shown::Absent {},
            worktree_root: Shown::Absent {},
            base_branch: Shown::Absent {},
            repository: Shown::Absent {},
            updated_at: 0,
        }),
    }
}

fn goal_row(id: usize, version: u64) -> CockpitGoalRow {
    CockpitGoalRow {
        id: goal(id),
        version,
        body: value(crate::runtime::control::CockpitGoalFields {
            title: value(format!("Goal {id}")),
            state: GoalState::WaitingHuman,
            accepted: true,
            pipeline: false,
            status: WAIT,
            updated_at: 0,
        }),
    }
}

fn task_row(id: usize) -> CockpitTaskRow {
    CockpitTaskRow {
        id: TaskId(uuid(id)),
        version: VERSION,
        body: value(CockpitTaskFields {
            stored_state: TaskState::WaitingHuman,
            status: CockpitState {
                status: CockpitStatus::WaitingForHuman,
                reason: CockpitStateReason::TaskWaitingHuman,
            },
            phase: Shown::Absent {},
            title: value(format!("Task {id}")),
            issue: None,
            worktree: Shown::Absent {},
            branch: Shown::Absent {},
            location_source: CockpitLocationSource::TaskRecord,
            updated_at: 0,
        }),
    }
}

fn header(status: CockpitState) -> CockpitGoalHeader {
    CockpitGoalHeader::Readable {
        state: if status == WAIT {
            GoalState::WaitingHuman
        } else {
            GoalState::Running
        },
        accepted: true,
        pipeline: false,
        status,
    }
}

fn key(id: usize) -> CockpitKey {
    CockpitKey::try_from(uuid(id).to_string()).unwrap()
}

struct Call {
    id: Uuid,
    epoch: u64,
    scope: Scope,
    after: Option<usize>,
    maximum: usize,
}

impl Call {
    fn new(id: Uuid, epoch: u64, action: ControlAction) -> Self {
        let (scope, after, maximum) = match action {
            ControlAction::CockpitProjects { after, maximum } => {
                (Scope::Projects, after.map(|cursor| cursor.after), maximum)
            }
            ControlAction::CockpitGoals {
                project,
                after,
                maximum,
            } => (
                Scope::Goals(project),
                after.map(|cursor| cursor.after),
                maximum,
            ),
            ControlAction::CockpitTasks {
                project,
                goal,
                after,
                maximum,
            } => (
                Scope::Tasks(project, goal),
                after.map(|cursor| cursor.after),
                maximum,
            ),
            other => panic!("unexpected action {other:?}"),
        };
        let after = after.map(|key| Uuid::parse_str(key.as_str()).unwrap().as_u128() as usize);
        Self {
            id,
            epoch,
            scope,
            after,
            maximum,
        }
    }

    fn projects(&self, rows: Vec<CockpitProjectRow>, next: Option<usize>) -> ControlResponse {
        assert_eq!(self.scope, Scope::Projects);
        ControlResponse::CockpitProjectPage {
            epoch: self.epoch,
            invalid_rows: 0,
            rows,
            next: next.map(|id| CockpitCursor {
                epoch: self.epoch,
                after: key(id),
            }),
        }
    }

    fn goals(&self, rows: Vec<CockpitGoalRow>, next: Option<usize>) -> ControlResponse {
        let Scope::Goals(project) = self.scope else {
            panic!("expected Goals")
        };
        ControlResponse::CockpitGoalPage {
            project,
            epoch: self.epoch,
            invalid_rows: 0,
            rows,
            next: next.map(|id| CockpitCursor {
                epoch: self.epoch,
                after: key(id),
            }),
        }
    }

    fn tasks(
        &self,
        version: u64,
        status: CockpitState,
        rows: Vec<CockpitTaskRow>,
        next: Option<usize>,
    ) -> ControlResponse {
        let Scope::Tasks(project, goal) = self.scope else {
            panic!("expected Tasks")
        };
        ControlResponse::CockpitTaskPage {
            project,
            goal,
            epoch: self.epoch,
            goal_version: version,
            header: header(status),
            invalid_rows: 0,
            rows,
            next: next.map(|id| CockpitTaskCursor {
                epoch: self.epoch,
                goal_version: version,
                after: key(id),
            }),
        }
    }

    fn refused(&self) -> ControlResponse {
        ControlResponse::Rejected {
            request_id: Some(self.id),
        }
    }

    fn unavailable(&self, reason: UnavailableReason) -> ControlResponse {
        ControlResponse::Unavailable {
            request_id: self.id,
            reason,
        }
    }
}

#[derive(Clone, Copy, Default)]
enum DiscoverAs {
    #[default]
    Valid,
    Absent,
    InvalidHello,
    Timeout,
}

struct Connection(Rc<Cell<bool>>);

impl Drop for Connection {
    fn drop(&mut self) {
        assert!(self.0.replace(false));
    }
}

struct Fake<F> {
    reply: F,
    identity: ServiceIdentity,
    open: Rc<Cell<bool>>,
    discoveries: usize,
    calls: Vec<(Call, bool)>,
    discover_as: DiscoverAs,
    delay: Duration,
    /// Per-exchange delays by position; later exchanges use `delay`.
    request_delays: Vec<Duration>,
    discover_delays: Vec<Duration>,
    size: Option<usize>,
}

impl<F> Fake<F> {
    fn new(reply: F) -> Self {
        Self {
            reply,
            identity: ServiceIdentity {
                state: "/fixture/state.db".into(),
                instance: uuid(1).to_string(),
                epoch: EPOCH,
            },
            open: Rc::default(),
            discoveries: 0,
            calls: Vec::new(),
            discover_as: DiscoverAs::Valid,
            delay: Duration::ZERO,
            request_delays: Vec::new(),
            discover_delays: Vec::new(),
            size: None,
        }
    }
}

impl<F: FnMut(&Call) -> anyhow::Result<ControlResponse>> Transport for Fake<F> {
    type Connection = Connection;

    async fn discover(&mut self) -> Discovery<Connection> {
        self.discoveries += 1;
        assert!(!self.open.replace(true), "overlapping rrxd connections");
        let connection = Connection(self.open.clone());
        match self.discover_delays.get(self.discoveries - 1) {
            Some(delay) => time::sleep(*delay).await,
            None => tokio::task::yield_now().await,
        }
        match self.discover_as {
            DiscoverAs::Valid => Discovery::Valid(self.identity.clone(), connection),
            DiscoverAs::Absent => Discovery::Absent,
            DiscoverAs::InvalidHello => Discovery::Invalid,
            DiscoverAs::Timeout => std::future::pending().await,
        }
    }

    async fn request(
        &mut self,
        connection: Connection,
        identity: &ServiceIdentity,
        id: Uuid,
        action: ControlAction,
    ) -> anyhow::Result<(ControlResponse, usize)> {
        assert_eq!(identity, &self.identity);
        assert!(connection.0.get());
        let call = Call::new(id, identity.epoch, action);
        assert_eq!(call.maximum, COCKPIT_PAGE_MAXIMUM);
        let result = (self.reply)(&call);
        let terminal = matches!(
            &result,
            Ok(ControlResponse::CockpitProjectPage { next: None, .. }
                | ControlResponse::CockpitGoalPage { next: None, .. }
                | ControlResponse::CockpitTaskPage { next: None, .. })
        );
        self.calls.push((call, terminal));
        let delay = self
            .request_delays
            .get(self.calls.len() - 1)
            .copied()
            .unwrap_or(self.delay);
        if !delay.is_zero() {
            time::sleep(delay).await;
        } else {
            tokio::task::yield_now().await;
        }
        drop(connection);
        let response = result?;
        let bytes = self.size.unwrap_or(encoded_len(&response)?);
        Ok((response, bytes))
    }
}

fn queue_only_next(sweep: &mut Sweep, scope: Scope) {
    assert!(sweep.snapshot.scope_exists(scope));
    sweep.focus = None;
    sweep.finished.retain(|entry| *entry != scope);
    sweep.pending.retain(|entry| *entry != scope);
    sweep.pending.push_front(scope);
}

async fn tick() {
    time::advance(COCKPIT_SWEEP_INTERVAL).await;
}

// Isolate a single turn while testing the freshness transitions.
async fn turn(sweep: &mut Sweep, scope: Scope, reply: impl FnMut(&Call) -> ControlResponse) {
    let mut reply = reply;
    queue_only_next(sweep, scope);
    let mut fake = Fake::new(|call: &Call| {
        assert_eq!(call.scope, scope);
        Ok(reply(call))
    });
    fake.delay = COCKPIT_SWEEP_DEADLINE;
    tick().await;
    sweep.run(&mut fake).await;
    assert_eq!(fake.calls.len(), 1);
}

fn p1_goals() -> Scope {
    Scope::Goals(project(1))
}

fn p1_tasks() -> Scope {
    Scope::Tasks(project(1), goal(1))
}

async fn baseline() -> Sweep {
    let mut sweep = Sweep::default();
    turn(&mut sweep, Scope::Projects, |call| {
        call.projects(vec![project_row(1, ProjectState::Registered)], None)
    })
    .await;
    turn(&mut sweep, p1_goals(), |call| {
        call.goals(vec![goal_row(1, VERSION)], None)
    })
    .await;
    turn(&mut sweep, p1_tasks(), |call| {
        call.tasks(VERSION, WAIT, vec![task_row(1)], None)
    })
    .await;
    assert_eq!(
        task_display(&sweep, 1).status,
        CockpitStatus::WaitingForHuman
    );
    assert_eq!(goal_display(&sweep).1, Some(2));
    sweep
}

fn goal_display(sweep: &Sweep) -> (DisplayedStatus, Option<usize>) {
    sweep
        .snapshot
        .items(Instant::now())
        .find_map(|item| match item {
            OverviewItem::Goal {
                id,
                status,
                human_waits,
                ..
            } if id == goal(1) => Some((status, human_waits)),
            _ => None,
        })
        .expect("published Goal")
}

fn task_display(sweep: &Sweep, id: usize) -> DisplayedStatus {
    sweep
        .snapshot
        .items(Instant::now())
        .find_map(|item| match item {
            OverviewItem::Task {
                id: task, status, ..
            } if task == TaskId(uuid(id)) => Some(status),
            _ => None,
        })
        .expect("published Task")
}

fn scope_status(sweep: &Sweep, target: Scope) -> (Option<ScopeIssue>, Option<UnknownReason>) {
    sweep
        .snapshot
        .items(Instant::now())
        .find_map(|item| match item {
            OverviewItem::Scope {
                scope,
                issue,
                unknown,
                ..
            } if scope == target => Some((issue, unknown)),
            _ => None,
        })
        .expect("retained scope")
}

fn task_unknown(sweep: &Sweep, reason: UnknownReason) {
    let status = task_display(sweep, 1);
    assert_eq!(status.status, CockpitStatus::Unknown);
    assert_eq!(status.reason, StatusReason::Unknown(reason));
    assert_eq!(goal_display(sweep).1, None);
}

fn rows<T>(
    call: &Call,
    first: usize,
    count: usize,
    make: impl Fn(usize) -> T,
) -> (Vec<T>, Option<usize>) {
    let start = call.after.map_or(first, |after| after + 1);
    let end = (start + call.maximum).min(first + count);
    (
        (start..end).map(make).collect(),
        (end < first + count).then(|| end - 1),
    )
}

// T-SWEEP mutations: issue the next request before the reply, reuse an id,
// or ignore the interval, request, byte or deadline budget.
#[tokio::test(start_paused = true)]
async fn t_sweep_one_connection_fresh_ids_and_turn_budgets() {
    let mut sweep = Sweep::default();
    let mut fake = Fake::new(|call: &Call| Ok(call.projects(Vec::new(), None)));
    sweep.run(&mut fake).await;
    assert_eq!(fake.calls.len(), COCKPIT_SWEEP_REQUESTS);
    sweep.run(&mut fake).await;
    assert_eq!(fake.discoveries, COCKPIT_SWEEP_REQUESTS);
    tick().await;

    fake.size = Some(READ_PAGE_BYTES);
    sweep.run(&mut fake).await;
    let byte_limited = COCKPIT_SWEEP_REQUESTS.min(COCKPIT_SWEEP_BYTES / (READ_PAGE_BYTES + 1));
    assert_eq!(fake.calls.len(), COCKPIT_SWEEP_REQUESTS + byte_limited);

    tick().await;
    fake.delay = COCKPIT_SWEEP_DEADLINE;
    sweep.run(&mut fake).await;
    assert_eq!(fake.calls.len(), COCKPIT_SWEEP_REQUESTS + byte_limited + 1);
    let ids: BTreeSet<_> = fake.calls.iter().map(|(call, _)| call.id).collect();
    assert_eq!(ids.len(), fake.discoveries);
    assert!(ids.iter().all(|id| id.get_version_num() == 4));
    assert!(!fake.open.get());
}

// T-SWEEP mutation: serve a scope to completion before taking another scope's turn.
#[tokio::test(start_paused = true)]
async fn t_sweep_rotates_and_prioritizes_focus_during_long_and_unstable_reads() {
    let focus = project(2);
    let long = p1_tasks();
    let changing = Scope::Tasks(project(1), goal(2));
    let focused = Scope::Tasks(focus, goal(3));
    let mut sweep = Sweep::default();
    sweep.set_focus(Some(focus));
    let mut fake = Fake::new(|call: &Call| {
        let reply = match call.scope {
            Scope::Projects => call.projects(
                (1..=2)
                    .map(|id| project_row(id, ProjectState::Registered))
                    .collect(),
                None,
            ),
            Scope::Goals(project) if project == focus => {
                call.goals(vec![goal_row(3, VERSION)], None)
            }
            Scope::Goals(_) => call.goals(vec![goal_row(1, VERSION), goal_row(2, VERSION)], None),
            scope if scope == long => {
                let (rows, next) = rows(call, 1, COCKPIT_GOAL_TASKS, task_row);
                call.tasks(VERSION, WAIT, rows, next)
            }
            scope if scope == changing && call.after.is_some() => {
                call.unavailable(UnavailableReason::ReadScopeChanged)
            }
            scope if scope == changing => call.tasks(VERSION, WAIT, vec![task_row(1)], Some(1)),
            scope if scope == focused => call.tasks(VERSION, WAIT, vec![task_row(1)], None),
            other => panic!("unexpected scope {other:?}"),
        };
        Ok(reply)
    });
    sweep.run(&mut fake).await;
    let first = |scope| {
        fake.calls
            .iter()
            .position(|(call, _)| call.scope == scope)
            .unwrap()
    };
    assert_eq!(first(Scope::Goals(focus)), 1);
    assert!(first(focused) < first(long));
    let second_long = fake
        .calls
        .iter()
        .position(|(call, _)| call.scope == long && call.after.is_some())
        .unwrap();
    assert!(first(changing) < second_long);
    assert!(
        fake.calls
            .iter()
            .any(|(call, _)| call.scope == changing && call.after.is_some())
    );
    assert!(
        sweep.snapshot.tasks[&(project(1), goal(1))]
            .scope
            .published
            .is_none()
    );
}

// T-SWEEP mutation: issue the next request before the prior connection closes
// when the caller stops polling the sweep during an exchange.
#[tokio::test(start_paused = true)]
async fn t_sweep_cancelled_exchange_leaves_the_turn_queued() {
    let mut sweep = Sweep::default();
    let mut fake = Fake::new(|call: &Call| Ok(call.projects(Vec::new(), None)));
    fake.delay = COCKPIT_SWEEP_DEADLINE;
    assert!(
        time::timeout(COCKPIT_SWEEP_DEADLINE / 2, sweep.run(&mut fake))
            .await
            .is_err()
    );
    assert!(!fake.open.get());
    assert!(sweep.snapshot.projects.published.is_none());
    tick().await;
    sweep.run(&mut fake).await;
    assert_eq!(fake.calls.len(), 2);
    assert_eq!(fake.calls[1].0.scope, Scope::Projects);
    assert!(sweep.snapshot.projects.published.is_some());
}

/// Distinct rows and serialised bytes a scope holds, counted directly from
/// both generations rather than through the sweep's own counters.
fn held<R: ProjectionRow>(read: &ReadScope<R>) -> (usize, usize) {
    let mut ids = BTreeSet::new();
    let mut bytes = 0;
    for row in read
        .published
        .iter()
        .flat_map(|chain| &chain.rows)
        .chain(read.partial.iter().flat_map(|(chain, _)| &chain.rows))
    {
        ids.insert(row.value.id());
        bytes += encoded_len(&row.value).unwrap();
    }
    (ids.len(), bytes)
}

/// Every count cap and the combined byte cap hold after a turn.
fn assert_caps(sweep: &Sweep) {
    let snapshot = &sweep.snapshot;
    let (projects, mut bytes) = held(&snapshot.projects);
    assert!(projects <= COCKPIT_PROJECTS, "{projects} Projects held");
    let mut goals = 0;
    for read in snapshot.goals.values() {
        let (rows, size) = held(&read.scope);
        assert!(rows <= COCKPIT_GOALS_PER_PROJECT, "{rows} Goals held");
        goals += rows;
        bytes += size;
    }
    assert!(goals <= COCKPIT_CACHE_GOALS, "{goals} Goals held");
    let mut tasks = 0;
    for read in snapshot.tasks.values() {
        let (rows, size) = held(&read.scope);
        tasks += rows;
        bytes += size;
    }
    assert!(tasks <= COCKPIT_CACHE_TASKS, "{tasks} Tasks held");
    assert!(bytes <= COCKPIT_SNAPSHOT_BYTES, "{bytes} bytes held");
}

// T-SWEEP mutations: publish partial rows, let retention exceed the scope or
// overview byte bounds at design scale, or count only the larger generation.
// The rotation bound includes the raw pages of rows rrxd filters as Removed.
#[tokio::test(start_paused = true)]
async fn t_sweep_rotation_bound_and_overview_at_caps() {
    // Raw Projects pages that carry only Removed (filtered) rows.
    const REMOVED_RAW: usize = 2 * COCKPIT_PAGE_MAXIMUM;
    let mut sweep = Sweep::default();
    sweep.set_focus(Some(project(COCKPIT_PROJECTS)));
    let goals_in = |project: usize| {
        let previous = (project - 1) * COCKPIT_GOALS_PER_PROJECT;
        (
            previous + 1,
            COCKPIT_CACHE_GOALS
                .saturating_sub(previous)
                .min(COCKPIT_GOALS_PER_PROJECT),
        )
    };
    let mut fake = Fake::new(|call: &Call| {
        let reply = match call.scope {
            Scope::Projects => {
                let (mut rows, next) = rows(call, 1, COCKPIT_PROJECTS + REMOVED_RAW, |id| {
                    project_row(id, ProjectState::Registered)
                });
                // rrxd consumes Removed rows without returning them.
                rows.retain(|row| row.id.0.as_u128() as usize <= COCKPIT_PROJECTS);
                call.projects(rows, next)
            }
            Scope::Goals(project) => {
                let (start, count) = goals_in(project.0.as_u128() as usize);
                let (rows, next) = rows(call, start, count, |id| goal_row(id, VERSION));
                call.goals(rows, next)
            }
            Scope::Tasks(_, goal) => {
                let previous = (goal.0.as_u128() as usize - 1) * COCKPIT_GOAL_TASKS;
                let count = COCKPIT_CACHE_TASKS
                    .saturating_sub(previous)
                    .min(COCKPIT_GOAL_TASKS);
                let (rows, next) = rows(call, previous + 1, count, task_row);
                call.tasks(VERSION, WAIT, rows, next)
            }
        };
        Ok(reply)
    });
    let page = COCKPIT_PAGE_MAXIMUM;
    // The §6.2 formula counts pages of held rows; raw pages of filtered
    // rows are added to it.
    let bound = COCKPIT_PROJECTS.div_ceil(page)
        + COCKPIT_PROJECTS * COCKPIT_GOALS_PER_PROJECT.div_ceil(page)
        + COCKPIT_CACHE_GOALS
        + COCKPIT_CACHE_TASKS.div_ceil(page)
        + REMOVED_RAW.div_ceil(page);
    let scopes = 1 + COCKPIT_PROJECTS + COCKPIT_CACHE_GOALS;
    let mut completed = BTreeSet::new();
    let mut call_index = 0;
    for _ in 0..bound.div_ceil(COCKPIT_SWEEP_REQUESTS) {
        sweep.run(&mut fake).await;
        assert_caps(&sweep);
        while let Some((call, last)) = fake.calls.get(call_index) {
            call_index += 1;
            if *last {
                completed.insert(call.scope);
            }
            if completed.len() == scopes {
                break;
            }
        }
        if completed.len() == scopes {
            break;
        }
        tick().await;
    }
    assert_eq!(completed.len(), scopes);
    assert!(call_index <= bound);

    let mut cursor = None;
    let mut first_next = None;
    let mut task_ids = BTreeSet::new();
    loop {
        let page = sweep.overview(cursor.as_ref()).unwrap();
        assert!(encoded_len(&page).unwrap() <= COCKPIT_OVERVIEW_PAGE_BYTES);
        for item in page.items {
            if let OverviewItem::Task { id, .. } = item {
                assert!(task_ids.insert(id));
            }
        }
        if cursor.is_none() {
            first_next = page.next.clone();
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(task_ids.len(), COCKPIT_CACHE_TASKS);
    let stale = first_next.expect("the snapshot spans multiple overview pages");
    tick().await;
    sweep.run(&mut fake).await;
    let bytes = |cursor| serde_json::to_vec(&sweep.overview(cursor).unwrap()).unwrap();
    assert_eq!(bytes(Some(&stale)), bytes(None));

    let empty_tasks = Scope::Tasks(
        project(1),
        goal(COCKPIT_CACHE_TASKS.div_ceil(COCKPIT_GOAL_TASKS) + 1),
    );
    turn(&mut sweep, empty_tasks, |call| {
        call.tasks(VERSION, WAIT, vec![task_row(1)], None)
    })
    .await;
    assert_eq!(
        scope_status(&sweep, empty_tasks).0,
        Some(ScopeIssue::Truncated)
    );
    assert_caps(&sweep);
    assert_eq!(
        sweep
            .snapshot
            .tasks
            .values()
            .map(|read| held(&read.scope).0)
            .sum::<usize>(),
        COCKPIT_CACHE_TASKS
    );

    let empty_goals = Scope::Goals(project(
        COCKPIT_CACHE_GOALS.div_ceil(COCKPIT_GOALS_PER_PROJECT) + 1,
    ));
    turn(&mut sweep, empty_goals, |call| {
        call.goals(vec![goal_row(COCKPIT_CACHE_GOALS + 1, VERSION)], None)
    })
    .await;
    assert_eq!(
        scope_status(&sweep, empty_goals).0,
        Some(ScopeIssue::Truncated)
    );
    assert_caps(&sweep);
    assert_eq!(
        sweep
            .snapshot
            .goals
            .values()
            .map(|read| held(&read.scope).0)
            .sum::<usize>(),
        COCKPIT_CACHE_GOALS
    );
}

// T-SWEEP mutations: keep children of a removed parent or publish partial rows.
#[tokio::test(start_paused = true)]
async fn t_sweep_prunes_children_only_at_parent_publication() {
    let mut sweep = baseline().await;
    turn(&mut sweep, p1_goals(), |call| {
        call.goals(Vec::new(), Some(1))
    })
    .await;
    assert!(sweep.snapshot.scope_exists(p1_tasks()));
    turn(&mut sweep, p1_goals(), |call| call.goals(Vec::new(), None)).await;
    assert!(!sweep.snapshot.scope_exists(p1_tasks()));
    turn(&mut sweep, p1_goals(), |call| {
        call.goals(vec![goal_row(1, VERSION)], None)
    })
    .await;
    turn(&mut sweep, Scope::Projects, |call| {
        call.projects(vec![project_row(1, ProjectState::Removed)], Some(1))
    })
    .await;
    assert!(sweep.snapshot.scope_exists(p1_goals()));
    assert_eq!(
        scope_status(&sweep, p1_goals()).1,
        Some(UnknownReason::ChangedSinceObserved)
    );
    turn(&mut sweep, Scope::Projects, |call| {
        call.projects(Vec::new(), None)
    })
    .await;
    assert!(!sweep.snapshot.scope_exists(p1_goals()));
    assert!(!sweep.snapshot.scope_exists(p1_tasks()));
    assert_eq!(sweep.pending.len() + sweep.finished.len(), 1);
}

// T-SWEEP mutations: keep children of a removed parent or keep cache/cursors on
// a new rrxd instance or epoch.
#[tokio::test(start_paused = true)]
async fn t_sweep_restarts_at_projects_on_identity_change() {
    for change_epoch in [false, true] {
        let mut sweep = baseline().await;
        queue_only_next(&mut sweep, p1_tasks());
        let mut fake = Fake::new(|call: &Call| {
            assert_eq!(call.after, None);
            Ok(call.projects(Vec::new(), None))
        });
        fake.delay = COCKPIT_SWEEP_DEADLINE;
        if change_epoch {
            fake.identity.epoch += 1;
        } else {
            fake.identity.instance = uuid(2).to_string();
        }
        tick().await;
        sweep.run(&mut fake).await;
        assert_eq!(fake.discoveries, 1);
        assert_eq!(fake.calls[0].0.scope, Scope::Projects);
        assert!(sweep.snapshot.goals.is_empty());
        assert!(sweep.snapshot.tasks.is_empty());
        assert_eq!(sweep.snapshot.bytes(), 0);
    }
}

fn published_ids<R: ProjectionRow>(read: &ReadScope<R>) -> Vec<R::Id> {
    read.published
        .iter()
        .flat_map(|chain| &chain.rows)
        .map(|row| row.value.id())
        .collect()
}

// T-SWEEP mutations: drop the in-progress chain when a page crosses a count
// cap (Projects stay unpublished and no Goals scope exists), invalidate the
// rows kept within the cap, or fail to mark the scope truncated.
#[tokio::test(start_paused = true)]
async fn t_sweep_count_cap_publishes_the_rows_within_the_cap() {
    // More Projects than one cap and one more page, so a page with a next
    // cursor crosses the cap.
    let stored = COCKPIT_PROJECTS + COCKPIT_PAGE_MAXIMUM + 1;
    let within = (1..=COCKPIT_PROJECTS).map(project).collect::<Vec<_>>();
    let mut sweep = Sweep::default();
    for rotation in 0..2 {
        for page in 0..=COCKPIT_PROJECTS / COCKPIT_PAGE_MAXIMUM {
            turn(&mut sweep, Scope::Projects, |call| {
                assert_eq!(call.after.is_none(), page == 0);
                let (rows, next) = rows(call, 1, stored, |id| {
                    project_row(id, ProjectState::Registered)
                });
                call.projects(rows, next)
            })
            .await;
            assert_caps(&sweep);
            if rotation > 0 {
                // A later chain never hides the published rows.
                assert_eq!(published_ids(&sweep.snapshot.projects), within);
            }
        }
        assert_eq!(published_ids(&sweep.snapshot.projects), within);
        assert!(sweep.snapshot.projects.partial.is_none());
        assert_eq!(
            scope_status(&sweep, Scope::Projects),
            (Some(ScopeIssue::Truncated), None)
        );
        assert!(sweep.snapshot.scope_exists(p1_goals()));
        assert!(
            sweep
                .snapshot
                .scope_exists(Scope::Goals(project(COCKPIT_PROJECTS)))
        );
        assert!(
            !sweep
                .snapshot
                .scope_exists(Scope::Goals(project(COCKPIT_PROJECTS + 1)))
        );
    }
    let project_status = sweep
        .snapshot
        .items(Instant::now())
        .find_map(|item| match item {
            OverviewItem::Project {
                id, state, unknown, ..
            } if id == project(1) => Some((state, unknown)),
            _ => None,
        });
    assert_eq!(project_status, Some((Some(ProjectState::Registered), None)));

    let mut sweep = baseline().await;
    let stored = COCKPIT_GOALS_PER_PROJECT + COCKPIT_PAGE_MAXIMUM + 1;
    for _ in 0..=COCKPIT_GOALS_PER_PROJECT / COCKPIT_PAGE_MAXIMUM {
        turn(&mut sweep, p1_goals(), |call| {
            let (rows, next) = rows(call, 1, stored, |id| goal_row(id, VERSION));
            call.goals(rows, next)
        })
        .await;
        assert_caps(&sweep);
    }
    let goals = &sweep.snapshot.goals[&project(1)].scope;
    assert_eq!(
        published_ids(goals),
        (1..=COCKPIT_GOALS_PER_PROJECT)
            .map(goal)
            .collect::<Vec<_>>()
    );
    assert!(goals.partial.is_none());
    assert_eq!(
        scope_status(&sweep, p1_goals()),
        (Some(ScopeIssue::Truncated), None)
    );
    assert!(sweep.snapshot.scope_exists(p1_tasks()));
    assert!(
        sweep
            .snapshot
            .scope_exists(Scope::Tasks(project(1), goal(COCKPIT_GOALS_PER_PROJECT)))
    );
    assert_eq!(
        goal_display(&sweep).0.status,
        CockpitStatus::WaitingForHuman
    );
}

// T-SWEEP mutation: count each scope by its larger generation, so a new
// chain of other ids is held beside the published rows past the caps.
#[tokio::test(start_paused = true)]
async fn t_sweep_count_caps_hold_both_generations_together() {
    let mut sweep = Sweep::default();
    // A first generation at the cap, then a chain of entirely new ids.
    for first in [1, COCKPIT_PROJECTS + 1] {
        for _ in 0..=COCKPIT_PROJECTS / COCKPIT_PAGE_MAXIMUM {
            turn(&mut sweep, Scope::Projects, |call| {
                let (rows, next) = rows(call, first, COCKPIT_PROJECTS, |id| {
                    project_row(id, ProjectState::Registered)
                });
                call.projects(rows, next)
            })
            .await;
            assert_caps(&sweep);
            if sweep.snapshot.projects.partial.is_none() {
                break;
            }
        }
    }
    // The new chain was published at the cap with no room for its rows, so
    // the next rotation reads the new ids from the start.
    assert_eq!(
        scope_status(&sweep, Scope::Projects).0,
        Some(ScopeIssue::Truncated)
    );
    for _ in 0..=COCKPIT_PROJECTS / COCKPIT_PAGE_MAXIMUM {
        turn(&mut sweep, Scope::Projects, |call| {
            let (rows, next) = rows(call, COCKPIT_PROJECTS + 1, COCKPIT_PROJECTS, |id| {
                project_row(id, ProjectState::Registered)
            });
            call.projects(rows, next)
        })
        .await;
        assert_caps(&sweep);
        if sweep.snapshot.projects.partial.is_none() {
            break;
        }
    }
    assert_eq!(
        published_ids(&sweep.snapshot.projects),
        (COCKPIT_PROJECTS + 1..=2 * COCKPIT_PROJECTS)
            .map(project)
            .collect::<Vec<_>>()
    );
    assert_eq!(scope_status(&sweep, Scope::Projects), (None, None));
}

// T-SWEEP mutations: ignore the combined published/partial byte cap or
// publish partial rows. T-FRESH mutation: keep showing an old wait on truncation.
#[tokio::test(start_paused = true)]
async fn t_sweep_snapshot_bytes_include_published_and_partial_rows() {
    fn big_task(id: usize) -> CockpitTaskRow {
        let mut row = task_row(id);
        if let Shown::Value { value: fields } = &mut row.body {
            fields.worktree = value(PathBuf::from(format!(
                "/{}",
                "\u{1}".repeat(COCKPIT_PATH_BYTES - 1)
            )));
        }
        row
    }
    let mut sweep = baseline().await;
    let bytes_per_row = encoded_len(&big_task(1)).unwrap();
    let count = COCKPIT_SNAPSHOT_BYTES / bytes_per_row * 2 / 3;
    assert!(count <= COCKPIT_GOAL_TASKS);
    let per_page = ((READ_PAGE_BYTES - encoded_len(&key(1)).unwrap() * 2) / (bytes_per_row + 32))
        .min(COCKPIT_PAGE_MAXIMUM);
    assert!(per_page > 0);
    for _ in 0..2 {
        let mut offset = 0;
        for _ in 0..count.div_ceil(per_page) {
            let end = (offset + per_page).min(count);
            turn(&mut sweep, p1_tasks(), |call| {
                assert_eq!(call.after, (offset != 0).then_some(offset));
                call.tasks(
                    VERSION,
                    WAIT,
                    (offset + 1..=end).map(big_task).collect(),
                    (end < count).then_some(end),
                )
            })
            .await;
            assert!(sweep.snapshot.bytes() <= COCKPIT_SNAPSHOT_BYTES);
            offset = end;
            if scope_status(&sweep, p1_tasks()).0 == Some(ScopeIssue::Truncated) {
                break;
            }
        }
        let published = sweep.snapshot.tasks[&(project(1), goal(1))]
            .scope
            .published
            .as_ref()
            .unwrap();
        assert_eq!(published.rows.len(), count);
    }
    assert_eq!(
        scope_status(&sweep, p1_tasks()).0,
        Some(ScopeIssue::Truncated)
    );
    assert!(
        sweep.snapshot.tasks[&(project(1), goal(1))]
            .scope
            .partial
            .is_none()
    );
    task_unknown(&sweep, UnknownReason::ReadFailed);
}

// T-SWEEP mutation: label a discover timeout rrxd_unreachable.
// T-FRESH mutation: leave scopes valid on Absent or Invalid.
#[tokio::test(start_paused = true)]
async fn t_fresh_discovery_and_request_failures_invalidate_after_success() {
    for (discover, request_timeout, banner) in [
        (DiscoverAs::Absent, false, Banner::Absent),
        (DiscoverAs::InvalidHello, false, Banner::Unavailable),
        (DiscoverAs::Timeout, false, Banner::Unavailable),
        (DiscoverAs::Valid, true, Banner::Unreachable),
        (DiscoverAs::Valid, false, Banner::Unreachable),
    ] {
        let mut sweep = baseline().await;
        let mut fake = Fake::new(|_: &Call| anyhow::bail!("local fake transport error"));
        fake.discover_as = discover;
        if request_timeout {
            fake.delay = COCKPIT_REQUEST_TIMEOUT * 2;
        }
        tick().await;
        let start = Instant::now();
        sweep.run(&mut fake).await;
        if request_timeout {
            assert_eq!(start.elapsed(), COCKPIT_REQUEST_TIMEOUT);
        }
        if matches!(discover, DiscoverAs::Timeout) {
            assert_eq!(start.elapsed(), COCKPIT_DISCOVER_TIMEOUT);
        }
        assert_eq!(sweep.overview(None).unwrap().banner, Some(banner));
        assert!(!fake.open.get());
        for scope in [Scope::Projects, p1_goals(), p1_tasks()] {
            assert_eq!(
                scope_status(&sweep, scope).1,
                Some(UnknownReason::ReadFailed)
            );
        }
        task_unknown(&sweep, UnknownReason::ReadFailed);
        if banner == Banner::Unreachable {
            time::advance(COCKPIT_TIMEOUT_BACKOFF - COCKPIT_SWEEP_INTERVAL).await;
            sweep.run(&mut fake).await;
            assert_eq!(fake.discoveries, 1, "no connection during backoff");
            tick().await;
            sweep.run(&mut fake).await;
            assert_eq!(
                fake.discoveries, 2,
                "discovery resumes at the backoff boundary"
            );
        }
    }
}

// T-FRESH mutations: keep the old status after invalidation, take the last
// header without comparing, or stamp the chain with its last page's age.
#[tokio::test(start_paused = true)]
async fn t_fresh_compares_task_headers_and_uses_the_first_pages_age() {
    let mut sweep = baseline().await;
    turn(&mut sweep, p1_tasks(), |call| {
        call.tasks(VERSION, WAIT, vec![task_row(1)], Some(1))
    })
    .await;
    let first = sweep.snapshot.tasks[&(project(1), goal(1))]
        .scope
        .partial
        .as_ref()
        .unwrap()
        .0
        .observed;
    assert_eq!(
        task_display(&sweep, 1).status,
        CockpitStatus::WaitingForHuman
    );
    turn(&mut sweep, p1_tasks(), |call| {
        assert_eq!(call.after, Some(1));
        call.tasks(VERSION, ACTIVE, vec![task_row(2)], None)
    })
    .await;
    task_unknown(&sweep, UnknownReason::ChangedSinceObserved);
    assert_eq!(goal_display(&sweep).0.status, CockpitStatus::Unknown);

    turn(&mut sweep, p1_tasks(), |call| {
        assert_eq!(call.after, None);
        call.tasks(VERSION, ACTIVE, vec![task_row(1)], Some(1))
    })
    .await;
    let recovery = sweep.snapshot.tasks[&(project(1), goal(1))]
        .scope
        .partial
        .as_ref()
        .unwrap()
        .0
        .observed;
    assert!(recovery.at > first.at);
    turn(&mut sweep, p1_tasks(), |call| {
        call.tasks(VERSION, ACTIVE, vec![task_row(2)], None)
    })
    .await;
    let (goal, count) = goal_display(&sweep);
    assert_eq!(goal.status, CockpitStatus::Active);
    assert_eq!(goal.age_ms, Some(recovery.at.elapsed().as_millis() as u64));
    assert_eq!(task_display(&sweep, 2).age_ms, goal.age_ms);
    assert_eq!(count, Some(2));
}

// T-FRESH mutations: invalidate only when Goals publish or clear the
// invalidation by adopting a Goal row or an older Tasks header.
#[tokio::test(start_paused = true)]
async fn t_fresh_middle_goal_page_invalidates_before_publish_and_survives_restart() {
    let mut sweep = baseline().await;
    turn(&mut sweep, p1_tasks(), |call| {
        call.tasks(VERSION, WAIT, vec![task_row(1)], Some(1))
    })
    .await;
    turn(&mut sweep, p1_goals(), |call| {
        call.goals(vec![goal_row(0, VERSION)], Some(0))
    })
    .await;
    assert_eq!(goal_display(&sweep).1, Some(2));
    turn(&mut sweep, p1_goals(), |call| {
        assert_eq!(call.after, Some(0));
        call.goals(vec![goal_row(1, VERSION + 1)], Some(1))
    })
    .await;
    task_unknown(&sweep, UnknownReason::ChangedSinceObserved);
    assert_eq!(goal_display(&sweep).0.status, CockpitStatus::Unknown);
    turn(&mut sweep, p1_goals(), |call| {
        call.unavailable(UnavailableReason::ReadCursorInvalid)
    })
    .await;
    turn(&mut sweep, p1_tasks(), |call| {
        call.tasks(VERSION, WAIT, vec![task_row(2)], None)
    })
    .await;
    task_unknown(&sweep, UnknownReason::ChangedSinceObserved);

    turn(&mut sweep, p1_goals(), |call| {
        call.goals(vec![goal_row(1, VERSION + 1)], None)
    })
    .await;
    task_unknown(&sweep, UnknownReason::ChangedSinceObserved);
    turn(&mut sweep, p1_tasks(), |call| {
        call.tasks(VERSION, WAIT, vec![task_row(1)], None)
    })
    .await;
    task_unknown(&sweep, UnknownReason::ChangedSinceObserved);
    turn(&mut sweep, p1_tasks(), |call| {
        call.tasks(VERSION + 1, WAIT, vec![task_row(1)], None)
    })
    .await;
    assert_eq!(goal_display(&sweep).1, Some(2));
}

// T-FRESH gap (a) mutation: delay invalidation until publication of the
// parent chain, so stopping after page 1 leaves the older wait visible.
#[tokio::test(start_paused = true)]
async fn t_fresh_first_goal_page_invalidates_across_sweep_boundaries() {
    let mut sweep = baseline().await;
    turn(&mut sweep, p1_goals(), |call| {
        call.goals(vec![goal_row(1, VERSION + 1)], Some(1))
    })
    .await;
    task_unknown(&sweep, UnknownReason::ChangedSinceObserved);
    assert!(sweep.snapshot.goals[&project(1)].scope.partial.is_some());
    turn(&mut sweep, p1_goals(), |call| {
        call.unavailable(UnavailableReason::ReadScopeChanged)
    })
    .await;
    task_unknown(&sweep, UnknownReason::ChangedSinceObserved);
}

// T-FRESH mutation: keep showing the old status after a partial page reports
// a changed or withheld Task; T-SWEEP mutation: publish new partial rows.
#[tokio::test(start_paused = true)]
async fn t_fresh_partial_task_page_invalidates_only_the_changed_row() {
    for new_version in [true, false] {
        let mut sweep = baseline().await;
        turn(&mut sweep, p1_tasks(), |call| {
            call.tasks(VERSION, WAIT, vec![task_row(1), task_row(2)], None)
        })
        .await;
        turn(&mut sweep, p1_tasks(), |call| {
            let mut row = task_row(1);
            if new_version {
                row.version += 1;
            } else {
                row.body = Shown::Withheld {
                    reason: Withheld::Invalid,
                };
            }
            call.tasks(VERSION, WAIT, vec![row], Some(1))
        })
        .await;
        task_unknown(&sweep, UnknownReason::ChangedSinceObserved);
        assert_eq!(
            task_display(&sweep, 2).status,
            CockpitStatus::WaitingForHuman
        );
        assert_eq!(scope_status(&sweep, p1_tasks()), (None, None));
        turn(&mut sweep, p1_tasks(), |call| {
            call.tasks(VERSION, WAIT, vec![task_row(2)], None)
        })
        .await;
        if new_version {
            assert_eq!(
                task_display(&sweep, 1).status,
                CockpitStatus::WaitingForHuman
            );
            assert_eq!(goal_display(&sweep).1, Some(3));
        } else {
            task_unknown(&sweep, UnknownReason::Unreadable);
        }
    }
}

// T-FRESH / R5-M7 mutations: keep showing old waits on a parent refusal,
// return the old human-wait count once the old Tasks chain or the parent
// alone completes, or clear the invalidation by adopting an older row/header.
// `task_unknown` asserts `human_waits == None` at each of those points.
#[tokio::test(start_paused = true)]
async fn t_fresh_parent_refusal_clears_waits_until_fresh_child_read() {
    for parent in [Scope::Projects, p1_goals()] {
        let mut sweep = baseline().await;
        turn(&mut sweep, p1_tasks(), |call| {
            call.tasks(VERSION, WAIT, vec![task_row(1)], Some(1))
        })
        .await;
        turn(&mut sweep, parent, Call::refused).await;
        assert_eq!(scope_status(&sweep, parent).0, Some(ScopeIssue::Refused));
        // Right after the refusal.
        task_unknown(&sweep, UnknownReason::ReadFailed);
        assert_eq!(goal_display(&sweep).0.status, CockpitStatus::Unknown);
        turn(&mut sweep, p1_tasks(), |call| {
            call.tasks(VERSION, WAIT, vec![task_row(2)], None)
        })
        .await;
        // After the old Tasks chain completed.
        task_unknown(&sweep, UnknownReason::ReadFailed);

        if parent == Scope::Projects {
            turn(&mut sweep, Scope::Projects, |call| {
                call.projects(vec![project_row(1, ProjectState::Registered)], None)
            })
            .await;
            // After the refused parent alone was republished.
            task_unknown(&sweep, UnknownReason::ReadFailed);
        }
        turn(&mut sweep, p1_goals(), |call| {
            call.goals(vec![goal_row(1, VERSION)], None)
        })
        .await;
        task_unknown(&sweep, UnknownReason::ReadFailed);
        turn(&mut sweep, p1_tasks(), |call| {
            call.tasks(VERSION, WAIT, vec![task_row(1)], None)
        })
        .await;
        assert_eq!(
            task_display(&sweep, 1).status,
            CockpitStatus::WaitingForHuman
        );
        assert_eq!(goal_display(&sweep).1, Some(2));
    }
}

// T-FRESH mutations: keep the old status after invalidation or fail to retry
// refused, too large, and unstable scopes.
#[tokio::test(start_paused = true)]
async fn t_fresh_task_failure_labels_and_retry() {
    let mut sweep = baseline().await;
    for (reason, issue) in [
        (
            UnavailableReason::ReadProjectionTooLarge,
            ScopeIssue::TooLarge,
        ),
        (
            UnavailableReason::ReadKeyUnrepresentable,
            ScopeIssue::Refused,
        ),
    ] {
        turn(&mut sweep, p1_tasks(), |call| call.unavailable(reason)).await;
        assert_eq!(scope_status(&sweep, p1_tasks()).0, Some(issue));
        task_unknown(&sweep, UnknownReason::ReadFailed);
        turn(&mut sweep, p1_tasks(), |call| {
            assert_eq!(call.after, None);
            call.tasks(VERSION, WAIT, vec![task_row(1)], None)
        })
        .await;
        assert_eq!(goal_display(&sweep).1, Some(2));
    }

    for attempt in 1..=COCKPIT_SCOPE_RESTARTS_UNSTABLE {
        turn(&mut sweep, p1_tasks(), |call| {
            assert_eq!(call.after, None);
            call.tasks(VERSION, WAIT, vec![task_row(1)], Some(1))
        })
        .await;
        turn(&mut sweep, p1_tasks(), |call| {
            assert_eq!(call.after, Some(1));
            call.unavailable(UnavailableReason::ReadScopeChanged)
        })
        .await;
        let expected = (attempt == COCKPIT_SCOPE_RESTARTS_UNSTABLE).then_some(ScopeIssue::Unstable);
        assert_eq!(scope_status(&sweep, p1_tasks()).0, expected);
        task_unknown(&sweep, UnknownReason::ChangedSinceObserved);
    }
    turn(&mut sweep, p1_tasks(), |call| {
        call.tasks(VERSION, WAIT, vec![task_row(1)], None)
    })
    .await;
    assert_eq!(scope_status(&sweep, p1_tasks()), (None, None));
    assert_eq!(goal_display(&sweep).1, Some(2));
}

/// Answers every scope of the baseline with its baseline page.
fn baseline_reply(call: &Call) -> anyhow::Result<ControlResponse> {
    Ok(match call.scope {
        Scope::Projects => call.projects(vec![project_row(1, ProjectState::Registered)], None),
        Scope::Goals(_) => call.goals(vec![goal_row(1, VERSION)], None),
        Scope::Tasks(_, _) => call.tasks(VERSION, WAIT, vec![task_row(1)], None),
    })
}

/// Queue the baseline's Tasks scope first and its Goals scope second.
fn queue_tasks_then_goals(sweep: &mut Sweep) {
    queue_only_next(sweep, p1_goals());
    queue_only_next(sweep, p1_tasks());
}

/// Nothing was invalidated, labelled or backed off.
fn assert_unlabelled(sweep: &Sweep) {
    assert_eq!(sweep.overview(None).unwrap().banner, None);
    for scope in [Scope::Projects, p1_goals(), p1_tasks()] {
        assert_eq!(scope_status(sweep, scope), (None, None));
    }
    assert_eq!(goal_display(sweep).1, Some(2));
    assert!(sweep.backoff_until.is_none());
}

// T-SWEEP mutations: send a request after discovery ended past the sweep
// deadline, let a later turn's discovery or exchange outlive the deadline,
// label the deadline as rrxd_unavailable or rrxd_unreachable (or invalidate
// and back off), or drop the cut turn instead of resuming it.
#[tokio::test(start_paused = true)]
async fn t_sweep_deadline_ends_later_turns_and_resumes_them() {
    let first_exchange = COCKPIT_SWEEP_DEADLINE / 2;
    for during_request in [false, true] {
        let mut sweep = baseline().await;
        queue_tasks_then_goals(&mut sweep);
        let mut fake = Fake::new(baseline_reply);
        if during_request {
            fake.request_delays = vec![first_exchange, COCKPIT_REQUEST_TIMEOUT];
        } else {
            fake.request_delays = vec![first_exchange];
            fake.discover_delays = vec![Duration::ZERO, COCKPIT_DISCOVER_TIMEOUT];
        }
        tick().await;
        let start = Instant::now();
        sweep.run(&mut fake).await;
        assert_eq!(start.elapsed(), COCKPIT_SWEEP_DEADLINE);
        assert_eq!(fake.discoveries, 2);
        assert_eq!(fake.calls.len(), 1 + usize::from(during_request));
        assert_eq!(fake.calls[0].0.scope, p1_tasks());
        assert!(!fake.open.get());
        assert_unlabelled(&sweep);

        let cut = fake.calls.len();
        tick().await;
        sweep.run(&mut fake).await;
        assert_eq!(fake.calls[cut].0.scope, p1_goals());
        assert_eq!(fake.calls[cut].0.after, None);
        assert_unlabelled(&sweep);
    }
}

// T-SWEEP mutation: bound the first turn of a sweep by the sweep deadline,
// so an rrxd slower than the deadline (within the stage timeouts) never
// advances.
#[tokio::test(start_paused = true)]
async fn t_sweep_first_turn_keeps_its_stage_timeouts() {
    let slow = COCKPIT_SWEEP_DEADLINE + COCKPIT_SWEEP_DEADLINE / 2;
    assert!(slow < COCKPIT_DISCOVER_TIMEOUT && slow < COCKPIT_REQUEST_TIMEOUT);
    let mut sweep = baseline().await;
    queue_tasks_then_goals(&mut sweep);
    let mut fake = Fake::new(baseline_reply);
    fake.discover_delays = vec![slow];
    fake.request_delays = vec![slow];
    tick().await;
    let start = Instant::now();
    sweep.run(&mut fake).await;
    assert_eq!(start.elapsed(), slow + slow);
    assert_eq!(fake.calls.len(), 1);
    assert!(fake.calls[0].1, "the slow first exchange completed");
    assert_unlabelled(&sweep);
}

// T-SWEEP / §5.4 mutation: request the Goals of a Project last received as
// Withheld, before a Projects page shows it readable again.
#[tokio::test(start_paused = true)]
async fn t_sweep_withheld_project_goals_wait_for_a_readable_parent() {
    let mut sweep = baseline().await;
    turn(&mut sweep, Scope::Projects, |call| {
        call.projects(
            vec![CockpitProjectRow {
                id: project(1),
                version: VERSION,
                body: Shown::Withheld {
                    reason: Withheld::Invalid,
                },
            }],
            Some(1),
        )
    })
    .await;
    assert_eq!(
        scope_status(&sweep, p1_goals()).1,
        Some(UnknownReason::ChangedSinceObserved)
    );
    task_unknown(&sweep, UnknownReason::ChangedSinceObserved);

    // The Projects chain is then refused on every turn.
    let mut fake = Fake::new(|call: &Call| {
        Ok(match call.scope {
            Scope::Projects => call.refused(),
            Scope::Goals(_) => panic!("Goals of a withheld Project requested"),
            Scope::Tasks(_, _) => call.tasks(VERSION, WAIT, vec![task_row(1)], None),
        })
    });
    for _ in 0..3 {
        tick().await;
        sweep.run(&mut fake).await;
    }
    assert!(
        fake.calls
            .iter()
            .any(|(call, _)| call.scope == Scope::Projects)
    );
    assert!(sweep.snapshot.scope_exists(p1_goals()));
    task_unknown(&sweep, UnknownReason::ReadFailed);

    let mut fake = Fake::new(baseline_reply);
    tick().await;
    sweep.run(&mut fake).await;
    let first = |scope| {
        fake.calls
            .iter()
            .position(|(call, _)| call.scope == scope)
            .expect("requested scope")
    };
    assert!(first(Scope::Projects) < first(p1_goals()));
}

// L3 mutations: accept a row at or before the request's cursor, or a row
// after the page's own cursor.
#[tokio::test(start_paused = true)]
async fn t_sweep_refuses_rows_outside_the_cursor_range() {
    for behind in [true, false] {
        let mut sweep = baseline().await;
        turn(&mut sweep, p1_tasks(), |call| {
            call.tasks(VERSION, WAIT, vec![task_row(1), task_row(2)], Some(2))
        })
        .await;
        turn(&mut sweep, p1_tasks(), |call| {
            assert_eq!(call.after, Some(2));
            if behind {
                call.tasks(VERSION, WAIT, vec![task_row(2), task_row(3)], None)
            } else {
                call.tasks(VERSION, WAIT, vec![task_row(3), task_row(5)], Some(4))
            }
        })
        .await;
        assert_eq!(
            sweep.overview(None).unwrap().banner,
            Some(Banner::Unreachable)
        );
        task_unknown(&sweep, UnknownReason::ReadFailed);
    }
}
