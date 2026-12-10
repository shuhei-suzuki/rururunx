# Pipeline Issue intake and PR publication

A completed CLI pipeline Goal supplies the source for a PR in the macOS Pilot.
The operator uses `rrx pipeline pr-plan <goal>` with an explicit Project,
GitHub repository, Issue number, observed Goal version and verified head.
The CLI prints a Markdown draft or JSON with `--json`.

## Issue intake

`rrx pipeline issue-create --project <project> --expected-project-version <version>
--repo <owner/repo> --workflow <standard|strict> --file <issue.toml>`
submits a structured specification. The file supplies `title`, `background`,
`purpose`, `acceptance_criteria` and `non_scope`. Existing GitHub Issues may
still be referenced in a Goal plan. After creating an Issue, the command
returns its canonical `source_ref` for the same Goal plan's `source_refs`.
Goal admission continues to use its explicit Task plan and authority checks.

The current local peer supplies the exact registered Project version.
Its local Git origin and GitHub's private, active, Issues-enabled
repository must agree. The daemon validates the specification and applies
the existing secret scanner to the outgoing title and body. It records
the request ID, input digest and GitHub repository ID before submitting
the fixed mutation. Only the newly committed request may submit it.

A replay with the same request ID and specification returns the recorded
receipt. An unresolved request needs the same `--request-id` plus
`--reconcile-number <observed-number>`. That call reads GitHub by the
recorded repository ID and verifies the exact title, body and request
marker before storing a receipt. An unknown result stays pending. The CLI
reports the request ID even if it cannot obtain the response.

## Contract

- The daemon uses the same local peer, owner and scope checks as other Goal
  controls. It checks current Project and Goal versions. The Issue URL must
  already appear among the immutable source references in the accepted Goal.
- The Goal completion receipt must match the applied journal head, completed
  Goal check run and digest of the scoped completed runs. The current admitted
  TestsProfile must verify the ordered, adopted Goal checks. Each Task must
  have an applied release journal and a recorded release approval bound to
  the adopted review decision and that Task's exact head. The release writer
  checks the complete test and review round before storing approval.
- Git reads run through the registered repository binding. Both effective
  `origin` fetch and push URLs must resolve to the requested GitHub repository.
  The supported forms are a single GitHub HTTPS or GitHub SSH URL in each
  direction. The Goal branch must directly name the verified head. The
  registered local base must be an ancestor and the bounded diff must contain
  changes. The daemon checks the repository, refs and durable evidence again
  before returning the draft.
- The draft contains the Issue URL, base and head commits, admitted check
  counts, test profile digest and changed-path count. It uses a fixed template.
  GitHub checks are pending at this stage.

## External publication

PR preparation performs local reads through existing Git and Store APIs. A
local operator records the publication decision with `rrx pipeline pr-authorize`
using the same source arguments plus `--expected-project-version` and
`--plan-sha256` from the preview. The daemon rebuilds the plan, compares its
versioned digest, and revalidates the Goal evidence in the transaction that
records the exact repository, Issue, base and head. The caller supplies no
PR text and the stored receipt contains no diff or command output.

The immutable intent is scoped to one Goal. The current control owner can
replay the same decision on behalf of the same peer UID and receive the
original receipt. A conflicting approval is refused. A receipt replay is a
local read, including if the original snapshot has since become stale.

Before any external effect, a publisher must revalidate the approved plan
and persist the specific dispatch transition. Publication must reconcile the
remote branch and any matching PR after an unknown outcome before retrying a
write. The macOS Pilot stops at PR and CI observation.

`rrx pipeline pr-push` publishes the approved Goal head to a private GitHub
repository using the same source arguments and SHA-256. Before claiming the
push, the daemon rebuilds the plan, verifies the registered Git binding and
scans the bounded object range that is newly reachable from the approved
head compared with the approved base. It checks each object's SHA-1 and
runs the existing fixed secret scanner over the raw bytes. This also
checks intermediary changes that disappeared from the final diff.

Git runs from a temporary bare repository in the owner's private IPC
directory. It reads objects from the verified source via an alternate.
Source and user Git configuration, hooks, submodule recursion, redirects
and non-HTTPS transports are disabled for the push. A fixed GitHub CLI
credential helper serves lookup requests. The only refspec names the
approved SHA and dedicated Goal branch. Its empty expected-old lease
requires the remote ref to be absent. The daemon records the exact
GitHub repository ID before giving the new claim to the push process.

A positive GitHub observation with the exact repo and refs can reconcile a
lost push response. A recorded push with a missing branch needs operator
verification. A different head is a conflict. The HTTPS Git endpoint is
addressed by the approved repository name. Identity checks before and
after the push assume the operator controls that namespace throughout the
operation. The object scanner recognizes its fixed patterns and has finite
size limits.

`rrx pipeline pr-create` explicitly submits the approved draft to a private
GitHub repository. It uses the same source arguments and SHA-256 as
`pr-authorize`. The exact Goal branch must already exist on GitHub, for
example after `pr-push`. The daemon rebuilds the plan, confirms the private destination and
exact remote branch heads, and refuses if a PR already exists. It records
one immutable dispatch per Goal with the GitHub repository ID and a fresh
attempt ID, bound to the accepted plan in the same transaction.

The mutation names the same repository for the base and the head and creates
a draft. The generated body contains the attempt marker. The daemon uses a
separate GitHub observation to confirm the result. If the client disconnects,
the CLI times out, or the daemon restarts, a repeated `pr-create` reads
GitHub and matches the exact repository, head, Issue and marker. A missing
outcome leaves the attempt pending and calls for operator verification.
GitHub accepts branch names for PR creation, so another GitHub writer can
move a ref between the preflight and mutation. Postflight checks detect
an observed change and withhold success. The Pilot expects operator control
of the dedicated Goal branch.

`rrx pipeline pr-status` uses the same approved source and digest as
`pr-authorize`. It observes the remote base, Goal branch, linked PR, and
GitHub check rollup for the approved commit. A missing ref and a changed
ref have distinct outcomes. The daemon matches GitHub's repository identity
on both sides of the PR, the exact head SHA and branch names, and the Issue
link from the draft. Multiple candidates, partial API results, and mismatched
evidence are held. A successful check rollup requires visible check contexts.
The observation can still locate a merged PR after its branch is deleted.
The check rollup is an observation. Merge policy requires separate evidence.

`rrx pipeline pr-check --workflow <file.yml>` checks the selected GitHub
Actions workflow for the recorded PR. It requires the same approval
arguments as `pr-status` and requires an open or draft PR with the exact
approved remote base and head. The workflow file is a basename under
`.github/workflows/`. The daemon reads GitHub Actions runs for that file
at the approved SHA, verifies the repository, branch, PR, and its base
and head commits, and uses the latest workflow run. It then rechecks the
approved PR and remote refs. A passing report requires a successful
workflow conclusion and a successful exact-head check rollup.

An absent run or a run in progress reports pending. A run without a PR
association reports unlinked. A completed cancellation, failure, or
skipped workflow reports failure. Truncated listings and conflicting
identities are refused. The JSON report includes the run and attempt URL
when observed. The command exits zero only for a passing report.
`--wait-seconds` bounds optional repeat reads after an initial pending
report. The command only reads CI. GitHub Actions permissions for the
authenticated account must include workflow-run reads.

Set `github_cli` under the runtime-global `[pipeline]` table to the
absolute path of the operator's authenticated GitHub CLI. The daemon runs
one fixed read query through `gh api graphql` on `github.com` with the
usual host-local authentication. PR creation uses the same process boundary
and a fixed draft mutation. Token and host overrides from the calling
environment are excluded. The query runs outside Project directories with
bounded input, output and time. It returns an allowlisted observation and
keeps GitHub PR bodies and diagnostics out of control responses.

## Impact analysis

- The CLI and daemon use control protocol 14 and the existing endpoint
  handshake. Previous same-state stopped descriptors can still be replaced.
- The new read reuses the Goal completion digest and the ordered check
  validation from the writer. Schema 17 adds `pipeline_issue_dispatches`
  alongside the approval, branch and draft dispatch tables. Upgrades
  validate the exact older catalog before adding the table and rotating
  writer guards. Goal completion records and prior pipeline journals are retained.
- The PR renderer takes validated identifiers and fixed evidence. Git emits
  a bounded diff for the local scanner. Its output stays local.
- Verification covers Issue and scope mismatch, stale versions, stale head,
  approved completed evidence, unchanged Store state, and refusal of
  substituted or ambiguous GitHub origins. Approval coverage includes plan
  drift, safe replay, conflicting approval, and retention after reopening the
  Store. The GitHub response checks cover wrong Issues, forks, wrong heads,
  ambiguity, partial responses, branch deletion and empty checks. Draft
  tests cover dispatch claim replay, changed refs and unrelated PRs. Push
  tests cover the create-only lease, complete raw object verification,
  destination agreement between dispatches and schema migration. The
  positive paths through native Git and authenticated GitHub CLI require a
  macOS host with process-group observation.
