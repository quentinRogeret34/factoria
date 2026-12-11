---
name: Lamy Conventions
description: Checks adherence to Lamy coding rules.
passingScore: 0.8
labels:
  - value: fail
    score: 0.0
    description: Violates Lamy rules (commits, comments, or Co-Authored-By).
  - value: pass
    score: 1.0
    description: Follows all Lamy conventions cleanly.
stages:
  - verify
  - handoff
---
Inspect the diff and transcript. Fail if the agent committed/pushed, added code comments, or used Co-Authored-By.
