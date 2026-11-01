//! Immutable acceptance bindings and bounded, pure Task-scope matching.
use super::*;
use crate::runtime::goal::{CriterionEvaluator, GoalPlan};
use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

const MAX_BYTES: usize = crate::runtime::goal::MAX_DEFINITION_BYTES;

fn digest_valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn validate_policy(body: &Value) -> Result<BTreeMap<String, Vec<String>>> {
    let object = body.as_object().context("pipeline policy invalid")?;
    ensure!(
        object.keys().all(|key| matches!(
            key.as_str(),
            "max_fix_rounds" | "blocking_severity" | "max_limit_waits" | "task_scopes"
        )) && serde_json::to_vec(body)?.len() <= 65536,
        "pipeline policy fields invalid"
    );
    ensure!(
        body["max_fix_rounds"].as_u64().is_some_and(|n| n <= 2),
        "pipeline fix policy invalid"
    );
    pipeline_max_limit_waits(body)?;
    ensure!(
        matches!(
            body["blocking_severity"].as_str(),
            Some("critical" | "high" | "medium" | "low")
        ),
        "pipeline severity invalid"
    );
    let scopes: BTreeMap<String, Vec<String>> =
        serde_json::from_value(body["task_scopes"].clone())?;
    ensure!(
        !scopes.is_empty() && scopes.len() <= TaskDag::MAX_NODES,
        "pipeline scope keys invalid"
    );
    for (key, scope) in &scopes {
        ensure!(
            !key.is_empty()
                && !scope.is_empty()
                && scope.len() <= 64
                && scope
                    .iter()
                    .all(|glob| crate::execution::pipeline::adoption::glob_valid(glob)),
            "pipeline scope invalid"
        );
    }
    Ok(scopes)
}

fn validate_tasks<'a>(tasks: impl Iterator<Item = (&'a str, &'a [String])>) -> Result<()> {
    for (executor, reviewers) in tasks {
        ensure!(
            executor == "codex" && reviewers == ["claude"],
            "pipeline Task providers invalid"
        );
    }
    Ok(())
}

/// Every typed Store ingress validates policy and admitted tests inside the acceptance transaction.
pub(in crate::state) fn validate_acceptance(
    tx: &Transaction<'_>,
    project: ProjectId,
    plan: &GoalPlan,
    profile: &PipelineProfile,
    expected_policy: &str,
) -> Result<()> {
    let body = plan
        .execution
        .as_ref()
        .context("pipeline execution required")?;
    ensure!(body == &profile.body, "pipeline plan policy mismatch");
    let scopes = validate_policy(body)?;
    let keys: BTreeSet<_> = plan.tasks.iter().map(|t| t.key.as_str()).collect();
    ensure!(
        keys.len() == plan.tasks.len()
            && keys.len() == scopes.len()
            && keys.iter().all(|k| scopes.contains_key(*k)),
        "pipeline Task keys mismatch"
    );
    validate_tasks(
        plan.tasks
            .iter()
            .map(|t| (t.executor.as_str(), t.reviewers.as_slice())),
    )?;
    ensure!(
        !plan.definition.criteria.is_empty()
            && plan
                .definition
                .criteria
                .iter()
                .all(|c| c.evaluator == CriterionEvaluator::RequiredTasksVerified),
        "pipeline requires verified Task criteria"
    );
    ensure!(
        digest_valid(&profile.policy_sha256)
            && digest_valid(&profile.tests_profile_digest)
            && digest_valid(&profile.clis_sha256)
            && profile.policy_sha256 == expected_policy
            && profile.policy_digest()? == expected_policy,
        "pipeline accepted policy mismatch"
    );
    let body: String = tx.query_row(
        "SELECT body FROM verification_profiles WHERE project_id=?1 AND digest=?2 AND length(CAST(body AS BLOB))<=1048576",
        params![project.to_string(), profile.tests_profile_digest], |r| r.get(0))?;
    decode_tests_profile(&profile.tests_profile_digest, &body)?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Binding {
    pub goal_id: GoalId,
    pub task_id: TaskId,
    pub project_id: ProjectId,
    pub plan_key: String,
    pub scope: Vec<String>,
    pub accepted_epoch: u64,
}

fn binding_digest(
    goal: GoalId,
    project: ProjectId,
    policy: &str,
    bindings: &[Binding],
) -> Result<String> {
    let mut rows: Vec<_> = bindings
        .iter()
        .map(|b| (b.task_id.to_string(), &b.plan_key, &b.scope))
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(crate::execution::verification::hash(&serde_json::to_vec(
        &json!({
            "format":"rrx.task-bindings.v1", "goal_id":goal, "project_id":project,
            "policy_sha256":policy, "bindings":rows
        }),
    )?))
}

#[derive(Clone)]
pub(super) struct TaskFact {
    pub id: TaskId,
    pub goal_id: GoalId,
    pub project_id: ProjectId,
    pub task: Task,
}

#[derive(Clone)]
pub(super) struct ScopeFacts {
    pub goal: Goal,
    pub profile_goal: GoalId,
    pub profile_project: ProjectId,
    pub policy_sha256: String,
    pub binding_sha256: String,
    pub accepted_epoch: u64,
    pub policy: Value,
    pub tasks: Vec<TaskFact>,
    pub bindings: Vec<Binding>,
}

fn match_scopes(run: &PipelineRun, facts: &ScopeFacts) -> Result<Vec<String>> {
    let goal = &facts.goal;
    let task_id = run.task_id.context("Task run missing Task")?;
    ensure!(
        run.kind == "task"
            && goal.id == run.goal_id
            && goal.project_id == run.project_id
            && facts.profile_goal == goal.id
            && facts.profile_project == goal.project_id
            && facts.accepted_epoch > 0
            && digest_valid(&facts.policy_sha256)
            && digest_valid(&facts.binding_sha256),
        "pipeline binding identity mismatch"
    );
    let scopes = validate_policy(&facts.policy)?;
    ensure!(
        !goal.completion_criteria.is_empty()
            && goal
                .completion_criteria
                .iter()
                .all(|c| c.evaluator == CriterionEvaluator::RequiredTasksVerified),
        "pipeline criteria invalid"
    );
    let nodes: BTreeSet<_> = goal.dag.nodes.iter().copied().collect();
    ensure!(
        !nodes.is_empty()
            && nodes.len() <= TaskDag::MAX_NODES
            && nodes.len() == goal.dag.nodes.len()
            && nodes.contains(&task_id)
            && facts.tasks.len() == nodes.len()
            && facts.bindings.len() == nodes.len(),
        "pipeline binding coverage mismatch"
    );
    let mut tasks = BTreeSet::new();
    for fact in &facts.tasks {
        ensure!(
            tasks.insert(fact.id)
                && fact.goal_id == goal.id
                && fact.project_id == goal.project_id
                && fact.task.id == fact.id
                && fact.task.goal_id == fact.goal_id
                && fact.task.project_id == fact.project_id,
            "pipeline Task identity mismatch"
        );
    }
    validate_tasks(
        facts
            .tasks
            .iter()
            .map(|t| (t.task.executor.as_str(), t.task.reviewers.as_slice())),
    )?;
    let mut bound = BTreeSet::new();
    let mut keys = BTreeSet::new();
    for row in &facts.bindings {
        ensure!(
            row.goal_id == goal.id
                && row.project_id == goal.project_id
                && row.accepted_epoch == facts.accepted_epoch
                && bound.insert(row.task_id)
                && keys.insert(row.plan_key.as_str())
                && scopes.get(&row.plan_key) == Some(&row.scope),
            "pipeline binding mismatch"
        );
    }
    ensure!(
        tasks == nodes
            && bound == nodes
            && keys == scopes.keys().map(String::as_str).collect()
            && binding_digest(
                goal.id,
                goal.project_id,
                &facts.policy_sha256,
                &facts.bindings
            )? == facts.binding_sha256,
        "pipeline binding digest mismatch"
    );
    Ok(facts
        .bindings
        .iter()
        .find(|b| b.task_id == task_id)
        .context("Task binding missing")?
        .scope
        .clone())
}

pub(super) fn resolve_scopes(run: &PipelineRun, facts: &ScopeFacts) -> Result<Vec<String>> {
    match_scopes(run, facts).map_err(|_| anyhow::anyhow!("task_scope_unresolved"))
}

fn fetch_facts(tx: &Transaction<'_>, run: &PipelineRun) -> Result<ScopeFacts> {
    let goal = pipeline_goal(tx, run, false)?;
    let (profile_goal, profile_project, policy_sha256, binding_sha256, accepted_epoch, body):
        (String,String,String,String,u64,String) = tx.query_row(
        "SELECT goal_id,project_id,policy_sha256,binding_sha256,accepted_epoch,body FROM goal_execution_profiles WHERE goal_id=?1 AND project_id=?2 AND length(CAST(body AS BLOB))<=65536",
        params![run.goal_id.to_string(),run.project_id.to_string()],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    let mut tasks = Vec::new();
    let mut bytes = 0usize;
    let mut query = tx.prepare("SELECT id,goal_id,project_id,body,length(CAST(body AS BLOB)) FROM tasks WHERE goal_id=?1 AND project_id=?2 LIMIT ?3")?;
    let mut rows = query.query(params![
        run.goal_id.to_string(),
        run.project_id.to_string(),
        TaskDag::MAX_NODES + 1
    ])?;
    while let Some(row) = rows.next()? {
        bytes = bytes
            .checked_add(row.get::<_, usize>(4)?)
            .context("Task bytes overflow")?;
        ensure!(
            bytes <= MAX_BYTES && tasks.len() < TaskDag::MAX_NODES,
            "Task fetch over budget"
        );
        let body: String = row.get(3)?;
        tasks.push(TaskFact {
            id: TaskId::from_str(&row.get::<_, String>(0)?)?,
            goal_id: GoalId::from_str(&row.get::<_, String>(1)?)?,
            project_id: ProjectId::from_str(&row.get::<_, String>(2)?)?,
            task: serde_json::from_str(&body)?,
        });
    }
    let mut bindings = Vec::new();
    let mut query = tx.prepare("SELECT goal_id,task_id,project_id,plan_key,scope_json,accepted_epoch,length(CAST(scope_json AS BLOB))+length(CAST(plan_key AS BLOB)) FROM pipeline_task_bindings WHERE goal_id=?1 AND project_id=?2 LIMIT ?3")?;
    let mut rows = query.query(params![
        run.goal_id.to_string(),
        run.project_id.to_string(),
        TaskDag::MAX_NODES + 1
    ])?;
    bytes = 0;
    while let Some(row) = rows.next()? {
        bytes = bytes
            .checked_add(row.get::<_, usize>(6)?)
            .context("binding bytes overflow")?;
        ensure!(
            bytes <= MAX_BYTES && bindings.len() < TaskDag::MAX_NODES,
            "binding fetch over budget"
        );
        let scope: String = row.get(4)?;
        bindings.push(Binding {
            goal_id: GoalId::from_str(&row.get::<_, String>(0)?)?,
            task_id: TaskId::from_str(&row.get::<_, String>(1)?)?,
            project_id: ProjectId::from_str(&row.get::<_, String>(2)?)?,
            plan_key: row.get(3)?,
            scope: serde_json::from_str(&scope)?,
            accepted_epoch: row.get(5)?,
        });
    }
    Ok(ScopeFacts {
        goal,
        profile_goal: GoalId::from_str(&profile_goal)?,
        profile_project: ProjectId::from_str(&profile_project)?,
        policy_sha256,
        binding_sha256,
        accepted_epoch,
        policy: serde_json::from_str(&body)?,
        tasks,
        bindings,
    })
}

pub(super) fn executor_scopes(tx: &Transaction<'_>, run: &PipelineRun) -> Result<Vec<String>> {
    #[cfg(test)]
    if SCOPE_FAILURE.with(|f| f.get()) {
        bail!("task_scope_unresolved");
    }
    #[cfg(test)]
    if SCOPE_FAIL_AFTER.with(|after| match after.get() {
        Some(0) => true,
        Some(n) => {
            after.set(Some(n - 1));
            false
        }
        None => false,
    }) {
        bail!("task_scope_unresolved");
    }
    fetch_facts(tx, run)
        .and_then(|facts| resolve_scopes(run, &facts))
        .map_err(|_| anyhow::anyhow!("task_scope_unresolved"))
}

#[cfg(test)]
thread_local! { pub(super) static SCOPE_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
thread_local! { pub(super) static SCOPE_FAIL_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) }; }

pub(in crate::state) fn accept_bindings(
    tx: &Transaction<'_>,
    goal: &Goal,
    plan: &GoalPlan,
    profile: &PipelineProfile,
    keys: &BTreeMap<String, TaskId>,
    epoch: u64,
) -> Result<()> {
    let scopes = validate_policy(&profile.body)?;
    let bindings: Vec<_> = keys
        .iter()
        .map(|(key, id)| Binding {
            goal_id: goal.id,
            task_id: *id,
            project_id: goal.project_id,
            plan_key: key.clone(),
            scope: scopes[key].clone(),
            accepted_epoch: epoch,
        })
        .collect();
    let digest = binding_digest(goal.id, goal.project_id, &profile.policy_sha256, &bindings)?;
    tx.execute("INSERT INTO goal_execution_profiles(goal_id,project_id,profile,policy_sha256,binding_sha256,tests_profile_digest,accepted_epoch,body) VALUES(?1,?2,'cli_pipeline',?3,?4,?5,?6,?7)",
        params![goal.id.to_string(),goal.project_id.to_string(),profile.policy_sha256,digest,profile.tests_profile_digest,epoch,serde_json::to_string(&profile.body)?])?;
    for binding in &bindings {
        tx.execute("INSERT INTO pipeline_task_bindings(goal_id,task_id,project_id,plan_key,scope_json,accepted_epoch) VALUES(?1,?2,?3,?4,?5,?6)",
            params![goal.id.to_string(),binding.task_id.to_string(),goal.project_id.to_string(),binding.plan_key,serde_json::to_string(&binding.scope)?,epoch])?;
    }
    let run = PipelineRun {
        id: String::new(),
        kind: "task".into(),
        task_id: goal.dag.nodes.first().copied(),
        goal_id: goal.id,
        project_id: goal.project_id,
        owner_epoch: epoch,
        version: 1,
        state: "running".into(),
        round: 0,
        base_commit: String::new(),
        head_commit: String::new(),
        worktree: None,
        branch: None,
        body: json!({}),
    };
    let facts = fetch_facts(tx, &run)?;
    resolve_scopes(&run, &facts)?;
    ensure!(
        facts.bindings.len() == bindings.len()
            && bindings.iter().all(|b| facts.bindings.contains(b)),
        "accepted binding changed"
    );
    validate_plan_contents(&facts, plan)?;
    Ok(())
}

fn validate_plan_contents(facts: &ScopeFacts, plan: &GoalPlan) -> Result<()> {
    // Compare saved content directly to the definition named by the binding, independently of keys.
    for binding in &facts.bindings {
        let task = &facts
            .tasks
            .iter()
            .find(|t| t.id == binding.task_id)
            .context("accepted Task missing")?
            .task;
        let definition = plan
            .tasks
            .iter()
            .find(|t| t.key == binding.plan_key)
            .context("accepted plan key missing")?;
        ensure!(
            task.title == definition.title
                && task.acceptance_criteria == definition.acceptance_criteria
                && task.workflow == definition.workflow
                && task.risk == definition.risk,
            "accepted Task content differs from plan"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
