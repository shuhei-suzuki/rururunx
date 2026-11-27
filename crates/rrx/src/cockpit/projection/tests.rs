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
    delay: std::time::Duration,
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
            delay: std::time::Duration::ZERO,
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
        tokio::task::yield_now().await;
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
        if !self.delay.is_zero() {
            time::sleep(self.delay).await;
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

// T-SWEEP mutations: publish partial rows or let retention exceed the scope
// or overview byte bounds at design scale.
#[tokio::test(start_paused = true)]
async fn t_sweep_rotation_bound_and_overview_at_caps() {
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
                let (rows, next) = rows(call, 1, COCKPIT_PROJECTS, |id| {
                    project_row(id, ProjectState::Registered)
                });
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
    let bound = COCKPIT_PROJECTS.div_ceil(page)
        + COCKPIT_PROJECTS * COCKPIT_GOALS_PER_PROJECT.div_ceil(page)
        + COCKPIT_CACHE_GOALS
        + COCKPIT_CACHE_TASKS.div_ceil(page);
    let scopes = 1 + COCKPIT_PROJECTS + COCKPIT_CACHE_GOALS;
    let mut completed = BTreeSet::new();
    let mut call_index = 0;
    for _ in 0..bound.div_ceil(COCKPIT_SWEEP_REQUESTS) {
        sweep.run(&mut fake).await;
        assert!(sweep.snapshot.bytes() <= COCKPIT_SNAPSHOT_BYTES);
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
    assert_eq!(
        sweep
            .snapshot
            .tasks
            .values()
            .map(|read| read.scope.reserved_rows())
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
    assert_eq!(
        sweep
            .snapshot
            .goals
            .values()
            .map(|read| read.scope.reserved_rows())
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

// T-SWEEP mutation: publish partial rows or fail to mark truncated counts.
#[tokio::test(start_paused = true)]
async fn t_sweep_count_truncation_drops_unfinished_chains() {
    let mut sweep = Sweep::default();
    for _ in 0..=COCKPIT_PROJECTS / COCKPIT_PAGE_MAXIMUM {
        turn(&mut sweep, Scope::Projects, |call| {
            let (rows, next) = rows(call, 1, COCKPIT_PROJECTS + COCKPIT_PAGE_MAXIMUM + 1, |id| {
                project_row(id, ProjectState::Registered)
            });
            call.projects(rows, next)
        })
        .await;
        assert!(sweep.snapshot.projects.published.is_none());
    }
    assert_eq!(
        scope_status(&sweep, Scope::Projects).0,
        Some(ScopeIssue::Truncated)
    );
    assert!(sweep.snapshot.projects.published.is_none());
    assert!(sweep.snapshot.projects.partial.is_none());
    assert!(sweep.snapshot.goals.is_empty());

    let mut sweep = baseline().await;
    for _ in 0..=COCKPIT_GOALS_PER_PROJECT / COCKPIT_PAGE_MAXIMUM {
        turn(&mut sweep, p1_goals(), |call| {
            let (rows, next) = rows(
                call,
                1,
                COCKPIT_GOALS_PER_PROJECT + COCKPIT_PAGE_MAXIMUM + 1,
                |id| goal_row(id, VERSION),
            );
            call.goals(rows, next)
        })
        .await;
    }
    let goals = &sweep.snapshot.goals[&project(1)].scope;
    assert_eq!(goals.published.as_ref().unwrap().rows.len(), 1);
    assert!(goals.partial.is_none());
    assert_eq!(
        scope_status(&sweep, p1_goals()).0,
        Some(ScopeIssue::Truncated)
    );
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

// T-FRESH / R5-M7 mutations: keep showing old waits on a parent refusal or
// clear the invalidation by adopting an older row/header.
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
        task_unknown(&sweep, UnknownReason::ReadFailed);
        assert_eq!(goal_display(&sweep).0.status, CockpitStatus::Unknown);
        turn(&mut sweep, p1_tasks(), |call| {
            call.tasks(VERSION, WAIT, vec![task_row(2)], None)
        })
        .await;
        task_unknown(&sweep, UnknownReason::ReadFailed);

        if parent == Scope::Projects {
            turn(&mut sweep, Scope::Projects, |call| {
                call.projects(vec![project_row(1, ProjectState::Registered)], None)
            })
            .await;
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
