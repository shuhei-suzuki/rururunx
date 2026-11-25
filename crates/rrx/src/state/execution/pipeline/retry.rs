//! Plan a fresh attempt only from a verified terminal retry source.
use super::*;

pub(crate) enum AutomaticRetryEvidence<'a> {
    Verified { agent_diff: Option<&'a [u8]> },
    WorkspaceUnverified,
}

pub(super) fn next_attempt(prior: &PipelineStep) -> PipelineStep {
    let mut next = prior.clone();
    next.attempt += 1;
    next.version = 0;
    next.state = "planned".into();
    next.cookie = None;
    next.pid = None;
    next.birth = None;
    next.result_commit = None;
    next.result_tree = None;
    next.body = json!({});
    for key in [
        "command_id",
        "command_index",
        "implement_nonce",
        "review_nonce",
        "confirm_nonce",
        "review_seq",
        "fix_nonce",
        "fix_input",
        "fix_input_sha256",
        "confirmed_ids",
    ] {
        if let Some(value) = prior.body.get(key) {
            next.body[key] = value.clone();
        }
    }
    next
}

impl Store {
    pub(crate) fn pipeline_plan_automatic_retry(
        &mut self,
        owner: &RuntimeOwner,
        cursor: &PipelineCursor,
        evidence: AutomaticRetryEvidence<'_>,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        pipeline_owner_current(&tx, owner)?;
        let (mut run, prior) = cursor_rows(&tx, owner, cursor, true)?;
        require_last_step(&tx, &prior)?;
        check_wait(&tx, owner, cursor.wait_version)?;
        let retryable = if prior.kind == "prepare" {
            prior.state == "interrupted" && prior.body["reason"] == "prepare_absent"
        } else {
            prior.kind != "release"
                && matches!(prior.state.as_str(), "interrupted" | "limited")
                && prior.body["death_confirmed"] == true
        };
        ensure!(
            run.state == "running" && prior.attempt < 16 && retryable,
            "pipeline retry source changed"
        );
        let mut next = next_attempt(&prior);
        let reason = match evidence {
            AutomaticRetryEvidence::Verified { agent_diff } => {
                match rounds::rebuild_agent_retry(&tx, &run, &prior, &mut next, agent_diff) {
                    Ok(()) => None,
                    Err(error) => {
                        next = next_attempt(&prior);
                        Some(if error.to_string() == "task_scope_unresolved" {
                            "task_scope_unresolved"
                        } else {
                            "retry_input_invalid"
                        })
                    }
                }
            }
            AutomaticRetryEvidence::WorkspaceUnverified => Some("worktree_drift"),
        };
        insert_step(&tx, owner, &next)?;
        if let Some(reason) = reason {
            let mut stored = read_step(&tx, &run.id, next.seq, next.attempt)?;
            if stored.state == "planned" {
                stored.state = "held".into();
                stored.body["reason"] = json!(reason);
                stored.body["death_confirmed"] = json!(true);
                write_step(&tx, owner, &stored)?;
                held(&tx, owner, &mut run, &stored, reason)?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}
