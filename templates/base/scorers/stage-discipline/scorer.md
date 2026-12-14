---
name: Stage Discipline
description: Checks that the planning stage produced a usable plan and no code changes.
stages:
  - plan
labels:
  - value: pass
    score: 1.0
    description: Plan lists impacted files, steps, tests and checkable acceptance criteria; no edits.
  - value: weak
    score: 0.5
    description: Plan is vague or misses acceptance criteria.
  - value: fail
    score: 0.0
    description: Code was edited during planning or the gate was skipped.
passingScore: 0.8
samplingRate: 50
---
# Rubric

Read the `plan` stage of the transcript. Check that files were read before the plan was
written, that the plan is concrete (files, steps, tests, acceptance criteria), that no file
was modified, and that `plan_signoff` was requested.
