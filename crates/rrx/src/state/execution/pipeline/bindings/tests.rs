use super::*;

fn fixture(keys: &[&str]) -> (PipelineRun, ScopeFacts) {
    let project = ProjectId::new();
    let mut goal = Goal::new(
        project,
        "objective".into(),
        vec![CompletionCriterion {
            id: "verified".into(),
            description: "pass".into(),
            evaluator: CriterionEvaluator::RequiredTasksVerified,
            evidence: None,
            satisfied: false,
        }],
    );
    let mut tasks = Vec::new();
    let mut bindings = Vec::new();
    for (index, key) in keys.iter().enumerate() {
        let mut task = Task::new(project, goal.id, format!("task {index}"), "codex".into());
        task.reviewers = vec!["claude".into()];
        task.acceptance_criteria = vec![format!("result {index}")];
        goal.dag.nodes.push(task.id);
        bindings.push(Binding {
            goal_id: goal.id,
            task_id: task.id,
            project_id: project,
            plan_key: (*key).into(),
            scope: vec![format!("src/task{index}/**")],
            accepted_epoch: 7,
        });
        tasks.push(TaskFact {
            id: task.id,
            goal_id: goal.id,
            project_id: project,
            task,
        });
    }
    let policy = json!({"max_fix_rounds":2,"blocking_severity":"high","task_scopes":
        bindings.iter().map(|b| (b.plan_key.clone(),b.scope.clone())).collect::<BTreeMap<_,_>>()});
    let policy_sha256 = "a".repeat(64);
    let binding_sha256 = binding_digest(goal.id, project, &policy_sha256, &bindings).unwrap();
    let run = PipelineRun {
        id: "run".into(),
        kind: "task".into(),
        task_id: Some(tasks[0].id),
        goal_id: goal.id,
        project_id: project,
        owner_epoch: 9,
        version: 1,
        state: "running".into(),
        round: 0,
        base_commit: "b".repeat(40),
        head_commit: "b".repeat(40),
        worktree: Some("/fixture/work".into()),
        branch: Some("rrx/task".into()),
        body: json!({}),
    };
    let facts = ScopeFacts {
        profile_goal: goal.id,
        profile_project: project,
        goal,
        policy_sha256,
        binding_sha256,
        accepted_epoch: 7,
        policy,
        tasks,
        bindings,
    };
    (run, facts)
}

/// Task identity selects its own scope regardless of key, row, DAG or UUID order.
#[test]
fn f_k1_matcher_permutations() {
    for keys in [["z", "a"], ["a\"\\é\n", "A"], [" one ", "one"]] {
        let (mut run, facts) = fixture(&keys);
        for reverse_dag in [false, true] {
            for reverse_rows in [false, true] {
                let mut reordered = facts.clone();
                if reverse_dag {
                    reordered.goal.dag.nodes.reverse();
                }
                if reverse_rows {
                    reordered.tasks.reverse();
                    reordered.bindings.reverse();
                }
                for binding in &facts.bindings {
                    run.task_id = Some(binding.task_id);
                    assert_eq!(resolve_scopes(&run, &reordered).unwrap(), binding.scope);
                }
            }
        }
    }
}

/// Incomplete, foreign or altered bindings fail closed against the immutable digest.
#[test]
fn f_k2_matcher_corruption() {
    for count in [1, 2] {
        let keys = &["a", "b"][..count];
        let (run, facts) = fixture(keys);
        for mutation in 0..18 {
            let mut bad = facts.clone();
            match mutation {
                0 => {
                    bad.bindings.pop();
                }
                1 => bad.bindings[0].plan_key = "missing".into(),
                2 => bad.bindings[0].scope = vec!["foreign/**".into()],
                3 => bad.bindings.push(bad.bindings[0].clone()),
                4 => bad.bindings[0].goal_id = GoalId::new(),
                5 => bad.bindings[0].project_id = ProjectId::new(),
                6 => bad.bindings[0].task_id = TaskId::new(),
                7 => bad.binding_sha256.clear(),
                8 => bad.binding_sha256 = "0".repeat(64),
                9 => bad.profile_goal = GoalId::new(),
                10 => bad.profile_project = ProjectId::new(),
                11 => bad.tasks[0].task.id = TaskId::new(),
                12 => bad.tasks[0].goal_id = GoalId::new(),
                13 => bad.tasks[0].project_id = ProjectId::new(),
                14 => bad.goal.dag.nodes.push(TaskId::new()),
                15 => bad.bindings[0].accepted_epoch += 1,
                16 if count == 2 => {
                    let key = bad.bindings[0].plan_key.clone();
                    let scope = bad.bindings[0].scope.clone();
                    bad.bindings[0].plan_key = bad.bindings[1].plan_key.clone();
                    bad.bindings[0].scope = bad.bindings[1].scope.clone();
                    bad.bindings[1].plan_key = key;
                    bad.bindings[1].scope = scope;
                }
                17 => {
                    bad.tasks.pop();
                }
                _ => continue,
            }
            assert_eq!(
                resolve_scopes(&run, &bad).unwrap_err().to_string(),
                "task_scope_unresolved",
                "mutation {mutation}"
            );
        }
    }
}

/// Each Task permits its own files and refuses the other Task's paths in every round.
#[test]
fn f_k3_scope_isolation() {
    use crate::execution::pipeline::adoption::glob_match;
    let (mut run, facts) = fixture(&["z", "a"]);
    let digest = facts.binding_sha256.clone();
    for epoch in [7, 9, 15] {
        for round in 0..=2 {
            run.owner_epoch = epoch;
            run.round = round;
            for (index, binding) in facts.bindings.iter().enumerate() {
                run.task_id = Some(binding.task_id);
                let scope = resolve_scopes(&run, &facts).unwrap();
                assert!(
                    scope
                        .iter()
                        .any(|g| glob_match(g, &format!("src/task{index}/ok.rs")))
                );
                assert!(
                    !scope
                        .iter()
                        .any(|g| glob_match(g, &format!("src/task{}/bad.rs", 1 - index)))
                );
            }
        }
    }
    assert_eq!(digest, facts.binding_sha256);
}

/// Acceptance, matching and glob matching share the same bounded glob grammar.
#[test]
fn f_k4_policy_and_glob_boundaries() {
    use crate::execution::pipeline::adoption::{glob_match, glob_valid};
    let (run, facts) = fixture(&["a"]);
    for glob in [
        "", "/src/**", "src//a", "a/", "[ab]", "a\\b", "./src", "src/../a", "src/./a",
    ] {
        assert!(!glob_valid(glob));
        assert!(!glob_match(glob, "src/a"));
        let mut bad = facts.clone();
        bad.policy["task_scopes"]["a"] = json!([glob]);
        bad.bindings[0].scope = vec![glob.into()];
        bad.binding_sha256 = binding_digest(
            run.goal_id,
            run.project_id,
            &bad.policy_sha256,
            &bad.bindings,
        )
        .unwrap();
        assert!(validate_policy(&bad.policy).is_err());
        assert!(resolve_scopes(&run, &bad).is_err());
    }
    for n in [1, 64] {
        let mut body = facts.policy.clone();
        body["task_scopes"]["a"] = json!(vec!["a".repeat(512); n]);
        assert!(validate_policy(&body).is_ok());
    }
    for scope in [
        json!([]),
        json!("a"),
        json!([1]),
        json!([""]),
        json!(vec!["a"; 65]),
        json!(["a".repeat(513)]),
    ] {
        let mut body = facts.policy.clone();
        body["task_scopes"]["a"] = scope;
        assert!(validate_policy(&body).is_err());
    }
    for (key, value) in [
        ("max_fix_rounds", json!(3)),
        ("max_fix_rounds", json!(-1)),
        ("max_limit_waits", json!(7)),
        ("max_limit_waits", Value::Null),
        ("blocking_severity", json!("info")),
        ("unknown", json!(0)),
    ] {
        let mut body = facts.policy.clone();
        body[key] = value;
        assert!(validate_policy(&body).is_err());
    }
}

/// Independently stored Task content detects a consistently swapped acceptance map and digest.
#[test]
fn f_k4_independent_task_content() {
    use crate::runtime::goal::{CriterionDefinition, GoalDefinition, TaskDefinition};
    let (run, mut facts) = fixture(&["a", "b"]);
    let plan = GoalPlan {
        execution: Some(facts.policy.clone()),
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
        tasks: facts
            .bindings
            .iter()
            .zip(&facts.tasks)
            .map(|(binding, fact)| TaskDefinition {
                key: binding.plan_key.clone(),
                title: fact.task.title.clone(),
                acceptance_criteria: fact.task.acceptance_criteria.clone(),
                executor: fact.task.executor.clone(),
                reviewers: fact.task.reviewers.clone(),
                workflow: fact.task.workflow,
                risk: fact.task.risk,
            })
            .collect(),
        dependencies: vec![],
    };
    validate_plan_contents(&facts, &plan).unwrap();
    let first = facts.bindings[0].task_id;
    facts.bindings[0].task_id = facts.bindings[1].task_id;
    facts.bindings[1].task_id = first;
    facts.binding_sha256 = binding_digest(
        run.goal_id,
        run.project_id,
        &facts.policy_sha256,
        &facts.bindings,
    )
    .unwrap();
    resolve_scopes(&run, &facts).unwrap();
    assert!(validate_plan_contents(&facts, &plan).is_err());
    for field in ["title", "acceptance", "workflow", "risk"] {
        let mut different = plan.clone();
        match field {
            "title" => different.tasks[0].title = "different".into(),
            "acceptance" => different.tasks[0].acceptance_criteria = vec!["different".into()],
            "workflow" => different.tasks[0].workflow = crate::config::WorkflowClass::Strict,
            _ => different.tasks[0].risk = RiskClass::R3,
        }
        let (_, original) = fixture(&["a", "b"]);
        assert!(validate_plan_contents(&original, &different).is_err());
    }
}
