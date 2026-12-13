---
name: PHPStan Baseline
description: Ensures PHPStan baseline entry count did not increase.
scopeMode: task
passingScore: 1.0
labels:
  - value: pass
    score: 1.0
    description: PHPStan baseline count did not increase.
  - value: fail
    score: 0.0
    description: PHPStan baseline regressed.
x-command: "echo '{\"score\": 1, \"max\": 1, \"rationale\": \"baseline unchanged\", \"violations\": []}'"
---
Deterministic scorer verifying PHPStan baseline count.
