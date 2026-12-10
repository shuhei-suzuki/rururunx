//! GitHub observations and the draft mutation for a durable dispatch.
use crate::{
    execution::{
        process::{OwnedProcess, bounded_read},
        strict_json::{self, Limits},
        valid_oid,
    },
    runtime::control::{
        PipelineObservedChecks, PipelineObservedPull, PipelineObservedPullState,
        PipelinePrBranchObservation, PipelinePrIntent, PipelinePrObservation, PipelinePrPlan,
        PipelinePrPlanRefusal::{GithubUnavailable, RemoteConflict},
    },
    state::pipeline::publication::PrDispatch,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::io::AsyncWriteExt;

const MAX_OUTPUT: usize = 512 * 1024;
const QUERY: &str = "
query GoalPublication($owner: String!, $name: String!, $issue: Int!,
                     $headRef: String!, $baseRef: String!, $headName: String!,
                     $headOid: GitObjectID!) {
  repository(owner: $owner, name: $name) {
    id nameWithOwner isPrivate
    issue(number: $issue) { number }
    head: ref(qualifiedName: $headRef) { name prefix target { __typename oid } }
    base: ref(qualifiedName: $baseRef) { name prefix target { __typename oid } }
    pulls: pullRequests(first: 2, headRefName: $headName, states: [OPEN, CLOSED, MERGED]) {
      totalCount
      nodes {
        number state isDraft body headRefName headRefOid baseRefName
        headRepository { id } baseRepository { id }
      }
    }
    commit: object(oid: $headOid) {
      ... on Commit { oid statusCheckRollup { state contexts(first: 1) { totalCount } } }
    }
  }
}";

const CREATE_DRAFT: &str = "
mutation CreateGoalDraft($input: CreatePullRequestInput!) {
  createPullRequest(input: $input) { clientMutationId }
}";

pub(super) struct RemoteObservation {
    pub(super) report: PipelinePrObservation,
    pub(super) repository_id: String,
    pub(super) private_repository: bool,
}

pub(super) async fn observe(
    executable: &Path,
    intent: PipelinePrIntent,
    dispatch: Option<&PrDispatch>,
) -> Result<RemoteObservation> {
    let (owner, name) = intent
        .source
        .repository
        .split_once('/')
        .ok_or(RemoteConflict)?;
    let issue = i32::try_from(intent.source.issue).map_err(|_| RemoteConflict)?;
    ensure!(
        intent.head_branch == format!("rrx/goal/{}", intent.source.goal),
        RemoteConflict
    );
    let input = serde_json::to_vec(&serde_json::json!({
        "query": QUERY,
        "variables": {
            "owner": owner, "name": name, "issue": issue,
            "headRef": format!("refs/heads/{}", intent.head_branch),
            "baseRef": format!("refs/heads/{}", intent.base_branch),
            "headName": intent.head_branch, "headOid": intent.source.expected_head,
        }
    }))?;
    let output = graphql(executable, &input)
        .await
        .map_err(|_| GithubUnavailable)?;
    classify(&output, intent, dispatch)
}

pub(super) async fn create_draft(
    executable: &Path,
    plan: &PipelinePrPlan,
    dispatch: &PrDispatch,
) -> Result<()> {
    let marker = dispatch_marker(dispatch);
    let input = serde_json::to_vec(&serde_json::json!({
        "query": CREATE_DRAFT,
        "variables": {"input": {
            "clientMutationId": dispatch.attempt_id,
            "repositoryId": dispatch.repository_id,
            "baseRefName": plan.base_branch,
            "headRefName": plan.head_branch,
            "headRepositoryId": dispatch.repository_id,
            "title": plan.title,
            "body": format!("{}\n{marker}\n", plan.body),
            "draft": true,
            "maintainerCanModify": false
        }}
    }))?;
    graphql(executable, &input).await?;
    Ok(())
}

fn dispatch_marker(dispatch: &PrDispatch) -> String {
    format!("<!-- rrx-pr-dispatch:{} -->", dispatch.attempt_id)
}

pub(super) async fn graphql(executable: &Path, input: &[u8]) -> Result<Vec<u8>> {
    api(executable, "graphql", "POST", Some(input)).await
}

pub(super) async fn get(executable: &Path, endpoint: &str) -> Result<serde_json::Value> {
    let output = api(executable, endpoint, "GET", None)
        .await
        .map_err(|_| GithubUnavailable)?;
    decode_response(&output)
}

async fn api(
    executable: &Path,
    endpoint: &str,
    method: &str,
    input: Option<&[u8]>,
) -> Result<Vec<u8>> {
    ensure!(
        executable.canonicalize()? == executable && executable.is_file(),
        "GitHub CLI path changed or is not a regular file"
    );
    let home = std::env::var_os("HOME").context("HOME unavailable")?;
    ensure!(
        Path::new(&home).is_absolute(),
        "GitHub CLI needs an absolute HOME"
    );
    let mut command = tokio::process::Command::new(executable);
    command
        .args([
            "api",
            endpoint,
            "--hostname",
            "github.com",
            "--method",
            method,
        ])
        .current_dir("/")
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if input.is_some() {
        command.args(["--input", "-"]);
    }
    let mut child = OwnedProcess::spawn(command)?;
    let mut stdin = child
        .child
        .stdin
        .take()
        .context("GitHub CLI stdin missing")?;
    let stdout = child
        .child
        .stdout
        .take()
        .context("GitHub CLI stdout missing")?;
    let stderr = child
        .child
        .stderr
        .take()
        .context("GitHub CLI stderr missing")?;
    let observed = tokio::time::timeout(Duration::from_secs(15), async {
        let write = async move {
            if let Some(input) = input {
                stdin.write_all(input).await?;
            }
            stdin.shutdown().await?;
            Ok::<_, anyhow::Error>(())
        };
        let (_, out, _, ()) = tokio::try_join!(
            write,
            bounded_read(stdout, MAX_OUTPUT),
            bounded_read(stderr, 16 * 1024),
            child.exited(),
        )?;
        Ok::<_, anyhow::Error>(out)
    })
    .await;
    let receipt = child.stop_and_reap_probe().await?;
    ensure!(
        receipt.group_error.is_none() && receipt.status.success(),
        "GitHub CLI request failed"
    );
    observed.context("GitHub CLI deadline elapsed")?
}

#[derive(Deserialize)]
struct Data {
    repository: Option<Repository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    id: String,
    name_with_owner: String,
    is_private: bool,
    issue: Option<Issue>,
    head: Option<Branch>,
    base: Option<Branch>,
    pulls: Pulls,
    commit: Option<Commit>,
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
}

#[derive(Deserialize)]
struct Branch {
    name: String,
    prefix: String,
    target: CommitRef,
}

#[derive(Deserialize)]
struct CommitRef {
    #[serde(rename = "__typename")]
    kind: String,
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pulls {
    total_count: usize,
    nodes: Vec<Pull>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    number: u64,
    state: String,
    is_draft: bool,
    body: String,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
    head_repository: Option<RepositoryId>,
    base_repository: Option<RepositoryId>,
}

#[derive(Deserialize)]
struct RepositoryId {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    oid: String,
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    state: String,
    contexts: Count,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: usize,
}

pub(super) fn graphql_data(output: &[u8]) -> Result<serde_json::Value> {
    let mut json = decode_response(output)?;
    ensure!(
        json.get("errors").is_none_or(serde_json::Value::is_null),
        GithubUnavailable
    );
    json.get_mut("data")
        .filter(|data| data.is_object())
        .map(serde_json::Value::take)
        .ok_or_else(|| GithubUnavailable.into())
}

fn decode_response(output: &[u8]) -> Result<serde_json::Value> {
    strict_json::decode(
        output,
        Limits {
            frame_bytes: MAX_OUTPUT,
            total_string_bytes: MAX_OUTPUT,
            ..Limits::CEILINGS
        },
    )
    .map_err(|_| GithubUnavailable.into())
}

fn classify(
    output: &[u8],
    intent: PipelinePrIntent,
    dispatch: Option<&PrDispatch>,
) -> Result<RemoteObservation> {
    let data: Data =
        serde_json::from_value(graphql_data(output)?).map_err(|_| GithubUnavailable)?;
    let repository = data.repository.ok_or(GithubUnavailable)?;
    ensure!(
        (1..=256).contains(&repository.id.len())
            && repository.id.bytes().all(|b| b.is_ascii_graphic())
            && dispatch.is_none_or(|claim| claim.repository_id == repository.id)
            && repository
                .name_with_owner
                .eq_ignore_ascii_case(&intent.source.repository)
            && repository
                .issue
                .as_ref()
                .is_some_and(|issue| issue.number == intent.source.issue)
            && repository.pulls.total_count <= 1
            && repository.pulls.total_count == repository.pulls.nodes.len(),
        RemoteConflict
    );
    let branch = branch_status(
        repository.head,
        &intent.head_branch,
        &intent.source.expected_head,
    )?;
    let base = branch_status(repository.base, &intent.base_branch, &intent.base_commit)?;
    let pull = repository
        .pulls
        .nodes
        .into_iter()
        .next()
        .map(|candidate| match_pull(candidate, &repository.id, &intent, dispatch))
        .transpose()?;
    let checks = match repository.commit {
        Some(commit) => {
            ensure!(commit.oid == intent.source.expected_head, RemoteConflict);
            check_status(commit.status_check_rollup)?
        }
        None => PipelineObservedChecks::Unavailable,
    };
    Ok(RemoteObservation {
        report: PipelinePrObservation {
            intent,
            branch_submission_recorded: false,
            submission_recorded: dispatch.is_some(),
            branch,
            base,
            pull,
            checks,
        },
        repository_id: repository.id,
        private_repository: repository.is_private,
    })
}

fn branch_status(
    observed: Option<Branch>,
    name: &str,
    oid: &str,
) -> Result<PipelinePrBranchObservation> {
    use PipelinePrBranchObservation::*;
    let Some(branch) = observed else {
        return Ok(Missing);
    };
    ensure!(
        branch.prefix == "refs/heads/"
            && branch.name == name
            && branch.target.kind == "Commit"
            && valid_oid(&branch.target.oid),
        RemoteConflict
    );
    Ok(if branch.target.oid == oid {
        Exact
    } else {
        Changed
    })
}

fn match_pull(
    pull: Pull,
    repository_id: &str,
    intent: &PipelinePrIntent,
    dispatch: Option<&PrDispatch>,
) -> Result<PipelineObservedPull> {
    use PipelineObservedPullState::*;
    let link = format!("- Implements work for {}.", intent.source.issue_url()?);
    ensure!(
        pull.number > 0
            && pull
                .head_repository
                .as_ref()
                .is_some_and(|repo| repo.id == repository_id)
            && pull
                .base_repository
                .as_ref()
                .is_some_and(|repo| repo.id == repository_id)
            && pull.head_ref_name == intent.head_branch
            && pull.head_ref_oid == intent.source.expected_head
            && pull.base_ref_name == intent.base_branch
            && pull.body.lines().any(|line| line == link),
        RemoteConflict
    );
    if let Some(dispatch) = dispatch {
        let marker = dispatch_marker(dispatch);
        ensure!(pull.body.lines().any(|line| line == marker), RemoteConflict);
    }
    let state = match (pull.state.as_str(), pull.is_draft) {
        ("OPEN", true) => Draft,
        ("OPEN", false) => Open,
        ("CLOSED", _) => Closed,
        ("MERGED", false) => Merged,
        _ => return Err(GithubUnavailable.into()),
    };
    Ok(PipelineObservedPull {
        number: pull.number,
        url: format!(
            "https://github.com/{}/pull/{}",
            intent.source.repository, pull.number
        ),
        state,
    })
}

fn check_status(rollup: Option<Rollup>) -> Result<PipelineObservedChecks> {
    use PipelineObservedChecks::*;
    let Some(rollup) = rollup else {
        return Ok(Pending);
    };
    match rollup.state.as_str() {
        "SUCCESS" if rollup.contexts.total_count > 0 => Ok(Successful),
        "SUCCESS" | "EXPECTED" | "PENDING" => Ok(Pending),
        "FAILURE" | "ERROR" => Ok(Failed),
        _ => Err(GithubUnavailable.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::{GoalId, ProjectId},
        runtime::control::PipelinePrPlanRequest,
    };
    use serde_json::{Value, json};

    fn fixture() -> (PipelinePrIntent, Value) {
        let goal = GoalId::new();
        let intent = PipelinePrIntent {
            source: PipelinePrPlanRequest {
                goal,
                project: ProjectId::new(),
                expected_project: 1,
                expected_goal: 2,
                repository: "team/project".into(),
                issue: 17,
                expected_head: "a".repeat(40),
            },
            plan_sha256: "c".repeat(64),
            base_branch: "main".into(),
            base_commit: "b".repeat(40),
            head_branch: format!("rrx/goal/{goal}"),
            accepted_epoch: 1,
        };
        let head = &intent.source.expected_head;
        let body = format!(
            "- Implements work for {}.\n",
            intent.source.issue_url().unwrap()
        );
        let branch = |name: &str, oid: &str| {
            json!({
                "name": name, "prefix": "refs/heads/",
                "target": {"__typename": "Commit", "oid": oid}
            })
        };
        let response = json!({"data":{"repository":{
            "id": "REPO",
            "nameWithOwner": "Team/Project",
            "isPrivate": true,
            "issue": {"number": 17},
            "head": branch(&intent.head_branch, head),
            "base": branch(&intent.base_branch, &intent.base_commit),
            "pulls": {"totalCount": 1, "nodes":[{
                "number": 23, "state": "OPEN", "isDraft": true, "body": body,
                "headRefName": &intent.head_branch, "headRefOid": head,
                "baseRefName": &intent.base_branch,
                "headRepository": {"id": "REPO"}, "baseRepository": {"id": "REPO"}
            }]},
            "commit": {"oid": head, "statusCheckRollup": {
                "state": "SUCCESS", "contexts": {"totalCount": 1}
            }}
        }}});
        (intent, response)
    }

    fn view(response: &Value, intent: &PipelinePrIntent) -> Result<PipelinePrObservation> {
        Ok(classify(&serde_json::to_vec(response)?, intent.clone(), None)?.report)
    }

    #[test]
    fn pr_status_observes_exact_branches_pull_and_checks() {
        let (intent, mut response) = fixture();
        let observation = view(&response, &intent).unwrap();
        assert_eq!(observation.branch, PipelinePrBranchObservation::Exact);
        assert_eq!(observation.base, PipelinePrBranchObservation::Exact);
        assert_eq!(
            observation.pull.unwrap().state,
            PipelineObservedPullState::Draft
        );
        assert_eq!(observation.checks, PipelineObservedChecks::Successful);

        let repository = &mut response["data"]["repository"];
        repository["head"] = Value::Null;
        repository["base"]["target"]["oid"] = json!("d".repeat(40));
        repository["pulls"]["nodes"][0]["state"] = json!("MERGED");
        repository["pulls"]["nodes"][0]["isDraft"] = json!(false);
        repository["commit"]["statusCheckRollup"]["contexts"]["totalCount"] = json!(0);
        let observation = view(&response, &intent).unwrap();
        assert_eq!(observation.branch, PipelinePrBranchObservation::Missing);
        assert_eq!(observation.base, PipelinePrBranchObservation::Changed);
        assert_eq!(
            observation.pull.unwrap().state,
            PipelineObservedPullState::Merged
        );
        assert_eq!(observation.checks, PipelineObservedChecks::Pending);
    }

    #[test]
    fn pr_status_refuses_wrong_issue_fork_stale_head_and_ambiguous_pull() {
        let (intent, response) = fixture();
        for (path, value) in [
            ("/issue/number", json!(18)),
            ("/pulls/nodes/0/headRepository/id", json!("FORK")),
            ("/pulls/nodes/0/headRefOid", json!("f".repeat(40))),
            ("/pulls/nodes/0/baseRefName", json!("other")),
            (
                "/pulls/nodes/0/body",
                json!("- Implements work for https://github.com/team/project/issues/170."),
            ),
            ("/pulls/totalCount", json!(2)),
            ("/commit/oid", json!("f".repeat(40))),
        ] {
            let mut changed = response.clone();
            *changed["data"]["repository"].pointer_mut(path).unwrap() = value;
            assert_eq!(
                view(&changed, &intent)
                    .unwrap_err()
                    .downcast::<crate::runtime::control::PipelinePrPlanRefusal>()
                    .unwrap(),
                RemoteConflict,
                "{path}"
            );
        }

        let mut partial = response;
        partial["errors"] = json!([{"message": "permission refused"}]);
        assert_eq!(
            view(&partial, &intent)
                .unwrap_err()
                .downcast::<crate::runtime::control::PipelinePrPlanRefusal>()
                .unwrap(),
            GithubUnavailable
        );
    }

    #[test]
    fn pr_create_adopts_only_the_recorded_submission() {
        let (intent, mut response) = fixture();
        let dispatch = PrDispatch {
            repository_id: "REPO".into(),
            attempt_id: uuid::Uuid::new_v4(),
        };
        let reconcile = |response: &Value| {
            classify(
                &serde_json::to_vec(response)?,
                intent.clone(),
                Some(&dispatch),
            )
        };
        assert!(reconcile(&response).is_err());
        let pull = &mut response["data"]["repository"]["pulls"]["nodes"][0];
        pull["body"] = json!(format!(
            "{}{}\n",
            pull["body"].as_str().unwrap(),
            dispatch_marker(&dispatch)
        ));
        let observed = reconcile(&response).unwrap().report;
        assert!(observed.submission_recorded);
        assert_eq!(observed.pull.unwrap().number, 23);
        response["data"]["repository"]["id"] = json!("OTHER");
        assert!(reconcile(&response).is_err());
    }

    #[test]
    fn pr_create_preflight_requires_private_repository_and_exact_refs() {
        let (intent, mut response) = fixture();
        let preflight = |response: &Value| {
            let remote = classify(&serde_json::to_vec(response)?, intent.clone(), None)?;
            super::super::draft_preflight(&remote)
        };
        assert!(preflight(&response).is_err());
        response["data"]["repository"]["pulls"] = json!({"totalCount": 0, "nodes": []});
        preflight(&response).unwrap();
        for (path, value) in [
            ("/isPrivate", json!(false)),
            ("/head", Value::Null),
            ("/head/target/oid", json!("e".repeat(40))),
            ("/base/target/oid", json!("e".repeat(40))),
        ] {
            let mut changed = response.clone();
            *changed["data"]["repository"].pointer_mut(path).unwrap() = value;
            assert!(preflight(&changed).is_err(), "{path}");
        }
    }

    #[test]
    fn pr_push_pending_dispatch_cannot_publish_again() {
        let (intent, mut response) = fixture();
        response["data"]["repository"]["pulls"] = json!({"totalCount": 0, "nodes": []});
        response["data"]["repository"]["head"] = Value::Null;
        let mut remote = view(&response, &intent).unwrap();
        assert!(!super::super::branch_preflight(&remote).unwrap());
        remote.branch_submission_recorded = true;
        assert_eq!(
            super::super::branch_preflight(&remote)
                .unwrap_err()
                .downcast::<crate::runtime::control::PipelinePrPlanRefusal>()
                .unwrap(),
            crate::runtime::control::PipelinePrPlanRefusal::BranchPublicationPending
        );
        remote.branch = PipelinePrBranchObservation::Exact;
        assert!(super::super::branch_preflight(&remote).unwrap());
    }
}
