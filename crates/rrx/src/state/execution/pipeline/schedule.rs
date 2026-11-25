//! Read-only claim selection. The writer rechecks claim authority in its transaction.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const CLAIM_PAGE_SIZE: usize = 32;

#[derive(Debug, PartialEq, Eq)]
pub enum PipelineClaimTarget {
    Task {
        task: TaskId,
        /// None means the first Task pins the registered Project base branch.
        goal_head: Option<String>,
    },
    GoalCheck {
        goal_head: String,
        first_command: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct PipelineClaimCandidate {
    pub goal: GoalId,
    pub project: ProjectId,
    pub goal_version: u64,
    pub target: PipelineClaimTarget,
}

pub struct PipelineClaimPage {
    pub candidate: Option<PipelineClaimCandidate>,
    /// Resume after this Goal, or wrap when the scan reaches the end.
    pub next_after: Option<GoalId>,
}

pub(crate) struct PipelineSelectedStep {
    pub cursor: PipelineCursor,
    pub goal: GoalId,
    pub goal_state: GoalState,
    pub run_kind: String,
    pub step: PipelineStep,
}

pub(super) fn project_occupied(c: &Connection, project: ProjectId) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM pipeline_runs WHERE project_id=?1 AND state IN ('running','held'))",
        [project.to_string()],
        |row| row.get(0),
    )?)
}

pub(super) struct ClaimHistory {
    tasks: BTreeMap<TaskId, bool>,
    blocked_tasks: BTreeSet<TaskId>,
    creation: Option<(String, String)>,
    last_release: Option<String>,
}

impl ClaimHistory {
    pub(super) fn read(c: &Connection, goal: &Goal) -> Result<Self> {
        let goal_id = goal.id.to_string();
        let project_id = goal.project_id.to_string();
        let scope = [goal_id.as_str(), project_id.as_str()];
        let mut q = c.prepare(
            "SELECT task_id, state='completed' FROM pipeline_runs
             WHERE goal_id=?1 AND project_id=?2 AND kind='task'",
        )?;
        let mut tasks = BTreeMap::new();
        let mut rows = q.query(scope)?;
        while let Some(row) = rows.next()? {
            tasks.insert(row.get::<_, String>(0)?.parse()?, row.get(1)?);
        }
        let blocked_tasks = goal
            .dag
            .edges
            .iter()
            .filter(|edge| edge.hard && tasks.get(&edge.prerequisite) != Some(&true))
            .map(|edge| edge.dependent)
            .collect();
        let creation = c
            .query_row(
                "SELECT state,new_commit FROM pipeline_ref_journal
             WHERE goal_id=?1 AND project_id=?2 AND kind='goal_create'",
                scope,
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let last_release = c.query_row(
            "SELECT j.new_commit FROM pipeline_ref_journal j
             JOIN pipeline_runs r ON r.id=j.run_id AND r.goal_id=j.goal_id AND r.project_id=j.project_id
             WHERE j.goal_id=?1 AND j.project_id=?2 AND j.kind='task_release' AND j.state='done'
               AND r.kind='task' AND r.state='completed'
             ORDER BY r.rowid DESC LIMIT 1",
            scope,
            |row| row.get(0),
        ).optional()?;
        Ok(Self {
            tasks,
            blocked_tasks,
            creation,
            last_release,
        })
    }

    pub(super) fn prerequisites_complete(&self, task: TaskId) -> bool {
        !self.blocked_tasks.contains(&task)
    }

    pub(super) fn all_tasks_complete(&self, goal: &Goal) -> bool {
        !goal.dag.nodes.is_empty()
            && goal
                .dag
                .nodes
                .iter()
                .all(|task| self.tasks.get(task) == Some(&true))
    }

    pub(super) fn has_creation(&self) -> bool {
        self.creation.is_some()
    }

    pub(super) fn last_release(&self) -> Option<&str> {
        self.last_release.as_deref()
    }

    pub(super) fn goal_head(&self) -> Option<&str> {
        let (state, initial) = self.creation.as_ref()?;
        (state == "done").then(|| self.last_release().unwrap_or(initial))
    }

    fn target(&self, c: &Connection, goal: &Goal) -> Result<Option<PipelineClaimTarget>> {
        if self.has_creation() && self.goal_head().is_none() {
            return Ok(None);
        }
        if let Some(task) = goal
            .dag
            .nodes
            .iter()
            .copied()
            .find(|task| !self.tasks.contains_key(task) && self.prerequisites_complete(*task))
        {
            return Ok(Some(PipelineClaimTarget::Task {
                task,
                goal_head: self.goal_head().map(str::to_owned),
            }));
        }
        if !self.all_tasks_complete(goal) {
            return Ok(None);
        }
        let profile = admitted_profile(c, goal.id)?;
        let first = profile
            .proposal
            .commands
            .first()
            .context("pipeline TestsProfile has no commands")?;
        Ok(Some(PipelineClaimTarget::GoalCheck {
            goal_head: self
                .last_release()
                .context("pipeline Goal has no completed release")?
                .into(),
            first_command: first.id.clone(),
        }))
    }
}

impl Store {
    /// Select the current epoch's next eligible action under one read snapshot.
    pub(crate) fn pipeline_next_step(
        &self,
        owner: &RuntimeOwner,
        after: Option<&str>,
    ) -> Result<Option<PipelineSelectedStep>> {
        let tx = self.connection.unchecked_transaction()?;
        pipeline_owner_current(&tx, owner)?;
        pipeline_startup_current(&tx, owner)?;
        let wait = read_wait(&tx)?;
        let process_free = !process_slot_occupied(&tx)?;
        let agent_available = wait.as_ref().is_none_or(|w| {
            w.owner_epoch == owner.epoch
                && (w.state == "clear"
                    || (w.state == "waiting" && w.not_before <= pipeline_now_ms()))
        });
        let row: Option<(String, u32, u32)> = tx.query_row(
            "SELECT r.id,s.seq,s.attempt FROM pipeline_runs r
             JOIN goals g ON g.id=r.goal_id AND g.project_id=r.project_id
             JOIN projects p ON p.id=r.project_id
             JOIN pipeline_steps s ON s.rowid=(SELECT tail.rowid FROM pipeline_steps tail WHERE tail.run_id=r.id ORDER BY tail.seq DESC,tail.attempt DESC LIMIT 1)
             WHERE r.owner_epoch=?1 AND s.owner_epoch=?1 AND (?2 IS NULL OR r.id>?2)
               AND ((json_extract(g.body,'$.state')='RUNNING' AND r.state='running'
                 AND json_extract(p.body,'$.state')='REGISTERED'
                 AND json_extract(p.body,'$.max_tasks')=?5
                 AND (s.state IN ('exited','committed')
                   OR (s.state IN ('interrupted','limited') AND s.kind<>'release')
                   OR (s.state='adopted' AND s.kind IN ('prepare','implement','fix'))
                   OR (s.state IN ('planned','running') AND s.kind IN ('prepare','release'))
                   OR (s.state='planned' AND ?3 AND (s.kind='test' OR ?4))))
               OR (json_extract(g.body,'$.state')='CANCELLED'
                 AND (r.state='running' OR (r.state='held'
                   AND json_extract(r.body,'$.held.reason') IS NOT 'cancel_pending'))))
             ORDER BY r.id LIMIT 1",
            params![owner.epoch, after, process_free, agent_available, crate::config::MVP_PROJECT_TASKS],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?;
        let selected = if let Some((id, seq, attempt)) = row {
            let run = read_run(&tx, &id)?;
            let step = read_step(&tx, &id, seq, attempt)?;
            let goal = pipeline_goal(&tx, &run, false)?;
            ensure!(
                matches!(goal.state, GoalState::Running | GoalState::Cancelled),
                "pipeline sweep Goal state changed"
            );
            Some(PipelineSelectedStep {
                cursor: PipelineCursor {
                    run_id: id,
                    run_version: run.version,
                    seq,
                    attempt,
                    step_version: step.version,
                    wait_version: wait.map(|w| w.version),
                },
                goal: run.goal_id,
                goal_state: goal.state,
                run_kind: run.kind,
                step,
            })
        } else {
            None
        };
        tx.commit()?;
        Ok(selected)
    }

    /// Pick one ready Task or Goal check from at most one page of open Goals.
    pub fn pipeline_next_claim(
        &self,
        owner: &RuntimeOwner,
        after: Option<GoalId>,
    ) -> Result<PipelineClaimPage> {
        let tx = self.connection.unchecked_transaction()?;
        pipeline_owner_current(&tx, owner)?;
        pipeline_startup_current(&tx, owner)?;
        let goals = {
            let mut q = tx.prepare(
                "SELECT g.id,g.project_id FROM goals g
                 JOIN goal_execution_profiles ep ON ep.goal_id=g.id AND ep.project_id=g.project_id
                 JOIN projects p ON p.id=g.project_id
                 WHERE json_extract(g.body,'$.state')='RUNNING'
                   AND json_extract(p.body,'$.state')='REGISTERED'
                   AND json_extract(p.body,'$.max_tasks')=?3
                   AND (?1 IS NULL OR g.id>?1)
                   AND NOT EXISTS (SELECT 1 FROM pipeline_runs r
                                   WHERE r.project_id=g.project_id AND r.state IN ('running','held'))
                   AND NOT EXISTS (SELECT 1 FROM pipeline_runs r WHERE r.goal_id=g.id AND r.kind='goal')
                 ORDER BY g.id LIMIT ?2",
            )?;
            q.query_map(
                params![
                    after.map(|id| id.to_string()),
                    CLAIM_PAGE_SIZE,
                    crate::config::MVP_PROJECT_TASKS
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut page = PipelineClaimPage {
            candidate: None,
            next_after: None,
        };
        for (id, project) in &goals {
            let project = project.parse()?;
            let goal = runtime::goals::current_goal(&tx, project, id.parse()?)?;
            ensure!(
                goal.state == GoalState::Running,
                "pipeline Goal is not Running"
            );
            if let Some(target) = ClaimHistory::read(&tx, &goal)?.target(&tx, &goal)? {
                page.candidate = Some(PipelineClaimCandidate {
                    goal: goal.id,
                    project,
                    goal_version: goal.version,
                    target,
                });
                page.next_after = Some(goal.id);
                break;
            }
            if goals.len() == CLAIM_PAGE_SIZE {
                page.next_after = Some(goal.id);
            }
        }
        tx.commit()?;
        Ok(page)
    }
}
