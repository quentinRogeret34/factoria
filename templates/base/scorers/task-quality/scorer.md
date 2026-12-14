---
name: Task Quality
description: Judges whether the whole run produced a merge-ready, verified, in-scope diff.
scopeMode: task
labels:
  - value: approve
    score: 1.0
    description: Diff meets the acceptance criteria, stays in scope, and checks pass.
  - value: insufficient_evidence
    score: 0.5
    description: Change looks right but tests or verification output are missing.
  - value: block
    score: 0.0
    description: Bug, failing checks, out-of-scope changes, or a house rule broken.
passingScore: 0.8
---
# Rubric

Evaluate the run as a strict maintainer, using the transcript and `git diff` from the base:

1. The diff addresses the approved plan's acceptance criteria, without unrelated churn.
2. New behavior is covered by tests; the transcript shows tests, linter and type-check passing.
3. House rules hold: no commit or push by the agent, no narrative comments, no files written
   outside the task scope.

Return `approve` only if the branch could be merged without follow-up fixes.
