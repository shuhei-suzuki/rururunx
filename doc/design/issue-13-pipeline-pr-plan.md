# Pipeline PR preparation

A completed CLI pipeline Goal supplies the source for a PR in the macOS Pilot.
The operator uses `rrx pipeline pr-plan <goal>` with an explicit Project,
GitHub repository, Issue number, observed Goal version and verified head.
The CLI prints a Markdown draft or JSON with `--json`.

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
publishing operation consumes the verified plan with an explicit publication
decision. Its journal must record the exact repository, Issue, base, head and
plan digest before the first external effect. Publication must reconcile the
remote branch and any matching PR after an unknown outcome before retrying a
write. The macOS Pilot stops at PR and CI observation.

## Impact analysis

- The CLI and daemon use control protocol 8 and the existing endpoint
  handshake. Previous same-state stopped descriptors can still be replaced.
- The new read reuses the Goal completion digest and the ordered check
  validation from the writer. The Store schema is unchanged.
- The PR renderer takes validated identifiers and fixed evidence. Git emits
  a bounded diff for the local scanner. Its output stays local.
- Verification covers Issue and scope mismatch, stale versions, stale head,
  approved completed evidence, unchanged Store state, and refusal of
  substituted or ambiguous GitHub origins. The positive path through the
  native Git runtime requires a macOS host with process-group observation.
