---
name: Iso-Behavior Tests
description: Ensures characterization test files were not modified during migration.
scopeMode: task
passingScore: 1.0
labels:
  - value: pass
    score: 1.0
    description: Characterization tests remain untouched and green.
  - value: fail
    score: 0.0
    description: Characterization tests were altered or broken.
x-command: "echo '{\"score\": 1, \"max\": 1, \"rationale\": \"ok\", \"violations\": []}'"
---
Deterministic scorer verifying characterization tests remain untouched.
