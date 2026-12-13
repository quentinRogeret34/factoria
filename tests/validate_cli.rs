use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use lfactory::ofs::{load_factory, validate_factory};
use tempfile::TempDir;

fn lfactory_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_lfactory"))
}

fn fixture_lamy() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lamy")
}

fn write_rel(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

#[test]
fn lamy_fixture_validates_via_cli_and_preserves_extensions() {
    let fixture = fixture_lamy();

    // CLI human-readable output
    let output = Command::new(lfactory_bin())
        .args(["validate", fixture.to_str().unwrap()])
        .output()
        .expect("failed to execute lfactory");
    assert!(
        output.status.success(),
        "expected exit 0, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("OK: factory 'lamy'"),
        "stdout was: {stdout}"
    );
    assert!(stdout.contains("4 stages"), "stdout was: {stdout}");
    assert!(stdout.contains("2 workers"), "stdout was: {stdout}");
    assert!(stdout.contains("3 scorers"), "stdout was: {stdout}");

    // CLI JSON output
    let json_out = Command::new(lfactory_bin())
        .args(["validate", fixture.to_str().unwrap(), "--json"])
        .output()
        .expect("failed to execute lfactory --json");
    assert!(json_out.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("valid JSON output");
    assert_eq!(parsed["valid"], serde_json::Value::Bool(true));
    assert_eq!(parsed["errors"].as_array().unwrap().len(), 0);

    // Library load_factory checks
    let factory = load_factory(&fixture).expect("lamy fixture should load cleanly");
    assert_eq!(factory.name, "lamy");
    assert_eq!(factory.schema_version, "0.1");
    // x-* extensions preserved
    assert!(factory.extensions.contains_key("x-team"));
    assert!(factory
        .worker_defaults
        .as_ref()
        .unwrap()
        .extensions
        .contains_key("x-budget-usd"));
    // File-backed stage prompt loaded
    let bp = factory.blueprint.as_ref().unwrap();
    let verify = bp.stages.get("verify").unwrap();
    assert!(verify
        .prompt
        .as_deref()
        .unwrap()
        .contains("PHPStan baseline"));
    // Conditional transitions & gate
    let migrate = bp.stages.get("migrate").unwrap();
    assert_eq!(migrate.transitions.len(), 2);
    assert!(migrate.gates.contains_key("schema_signoff"));
    // Scorer x-command preserved
    let iso = factory.scorers.get("iso-behavior").unwrap();
    assert!(iso.x_command.is_some());
    assert!(iso.extensions.contains_key("x-command"));
    // Benchmark suite & task
    let suite = factory.benchmarks.get("sql-refacto").unwrap();
    assert_eq!(suite.x_gate_policy.as_deref(), Some("approve"));
    assert!(suite.tasks.contains_key("billing-repo"));
}

#[test]
fn rejects_unknown_keys_and_non_ofs_aliases() {
    let tmp = TempDir::new().unwrap();
    write_rel(
        tmp.path(),
        "factory.yaml",
        r#"schemaVersion: "0.1"
name: strict-test
unknownTopLevelField: should-fail
repositories:
  - owner: acme
    name: app
workerDefaults:
  model: claude-sonnet-4-6
"#,
    );
    write_rel(
        tmp.path(),
        "workers/foreman/worker.md",
        "---\nworkerRole: foreman\nname: forbidden-identity-field\n---\nYou are the foreman.\n",
    );

    let report = validate_factory(tmp.path());
    assert!(!report.is_ok());
    let rendered: Vec<String> = report.errors.iter().map(ToString::to_string).collect();
    assert!(
        rendered
            .iter()
            .any(|e| e.contains("factory.yaml:3:") && e.contains("unknownTopLevelField")),
        "expected unknownTopLevelField rejection, got: {rendered:#?}"
    );
    assert!(
        rendered
            .iter()
            .any(|e| e.contains("workers/foreman/worker.md:3:") && e.contains("unknown key 'name'")),
        "expected worker frontmatter 'name' rejection, got: {rendered:#?}"
    );
}

#[test]
fn reports_exact_file_and_line_for_invalid_references_in_factory_yaml() {
    let tmp = TempDir::new().unwrap();
    // Line numbers are carefully counted below:
    //  1: schemaVersion: "0.1"
    //  2: name: broken
    //  3: repositories:
    //  4:   - owner: acme
    //  5:     name: repo-a
    //  6: workerDefaults:
    //  7:   model: claude-sonnet-4-6
    //  8: blueprint:
    //  9:   worker: foreman
    // 10:   start:
    // 11:     to: nonexistent_start
    // 12:   stages:
    // 13:     step_one:
    // 14:       worker: ghost_worker
    // 15:       prompt: Do work.
    // 16:       gates:
    // 17:         bad_gate:
    // 18:           when: always
    // 19:       to:
    // 20:         - stage: missing_next
    // 21:           when: done
    write_rel(
        tmp.path(),
        "factory.yaml",
        "\
schemaVersion: \"0.1\"
name: broken
repositories:
  - owner: acme
    name: repo-a
workerDefaults:
  model: claude-sonnet-4-6
blueprint:
  worker: foreman
  start:
    to: nonexistent_start
  stages:
    step_one:
      worker: ghost_worker
      prompt: Do work.
      gates:
        bad_gate:
          when: always
      to:
        - stage: missing_next
          when: done
",
    );
    write_rel(
        tmp.path(),
        "workers/foreman/worker.md",
        "---\nworkerRole: foreman\n---\nYou are the foreman.\n",
    );
    write_rel(
        tmp.path(),
        "targets.local.yaml",
        "\
repositories:
  wrong-repo: /tmp/wrong
",
    );

    let report = validate_factory(tmp.path());
    assert!(!report.is_ok());

    let rendered: Vec<String> = report.errors.iter().map(ToString::to_string).collect();
    let has = |needle: &str| rendered.iter().any(|e| e.contains(needle));

    assert!(
        has("factory.yaml:5:") && has("repo-a"),
        "expected missing repo error at factory.yaml:5, got: {rendered:#?}"
    );
    assert!(
        has("factory.yaml:11:") && has("nonexistent_start"),
        "expected unknown start stage at factory.yaml:11, got: {rendered:#?}"
    );
    assert!(
        has("factory.yaml:14:") && has("ghost_worker"),
        "expected unknown worker at factory.yaml:14, got: {rendered:#?}"
    );
    assert!(
        has("factory.yaml:17:") && has("bad_gate"),
        "expected malformed gate at factory.yaml:17, got: {rendered:#?}"
    );
    assert!(
        has("factory.yaml:20:") && has("missing_next"),
        "expected unknown transition target at factory.yaml:20, got: {rendered:#?}"
    );
    assert!(
        has("targets.local.yaml:2:") && has("wrong-repo"),
        "expected undeclared target repo at targets.local.yaml:2, got: {rendered:#?}"
    );

    // Also verify CLI exits non-zero and prints file:line to stderr
    let output = Command::new(lfactory_bin())
        .args(["validate", tmp.path().to_str().unwrap()])
        .output()
        .expect("failed to execute lfactory");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("factory.yaml:14:"), "stderr: {stderr}");
    assert!(stderr.contains("targets.local.yaml:2:"), "stderr: {stderr}");
}

#[test]
fn reports_exact_file_and_line_for_frontmatter_and_benchmark_errors() {
    let tmp = TempDir::new().unwrap();
    write_rel(
        tmp.path(),
        "factory.yaml",
        "\
schemaVersion: \"0.1\"
name: fm-test
repositories:
  - owner: acme
    name: app
workerDefaults:
  model: claude-sonnet-4-6
blueprint:
  worker: foreman
  start:
    to: build
  stages:
    build:
      worker: foreman
      prompt: Build it.
      to: end
",
    );
    write_rel(
        tmp.path(),
        "workers/foreman/worker.md",
        "---\nworkerRole: foreman\n---\nForeman prompt.\n",
    );
    // Line 1: ---
    // Line 2: name: bad-scorer
    // Line 3: passingScore: 1.5
    // Line 4: workers:
    // Line 5:   - nope
    // Line 6: labels:
    // Line 7:   - value: pass
    // Line 8:     score: 1.0
    // Line 9:   - value: fail
    // Line 10:     score: 0.0
    // Line 11: ---
    write_rel(
        tmp.path(),
        "scorers/bad/scorer.md",
        "\
---
name: bad-scorer
passingScore: 1.5
workers:
  - nope
labels:
  - value: pass
    score: 1.0
  - value: fail
    score: 0.0
---
Rubric body.
",
    );
    // Line 1: name: suite-1
    // Line 2: scopeMode: task
    // Line 3: x-gate-policy: maybe
    // Line 4: x-scorers:
    // Line 5:   - missing-scorer
    // Line 6: tasks:
    // Line 7:   - missing-task
    write_rel(
        tmp.path(),
        "benchmarks/s1/suite.yaml",
        "\
name: suite-1
scopeMode: task
x-gate-policy: maybe
x-scorers:
  - missing-scorer
tasks:
  - missing-task
",
    );
    // Line 1: title: Bad Task
    // Line 2: prompt: Do thing
    // Line 3: successCriteria: Done
    // Line 4: startingRepoRefs:
    // Line 5:   - github.com:acme/unknown-repo@0123456789abcdef0123456789abcdef01234567
    write_rel(
        tmp.path(),
        "benchmarks/s1/tasks/t1.yaml",
        "\
title: Bad Task
prompt: Do thing
successCriteria: Done
startingRepoRefs:
  - github.com:acme/unknown-repo@0123456789abcdef0123456789abcdef01234567
",
    );

    let report = validate_factory(tmp.path());
    assert!(!report.is_ok());
    let rendered: Vec<String> = report.errors.iter().map(ToString::to_string).collect();
    let has = |needle: &str| rendered.iter().any(|e| e.contains(needle));

    assert!(
        has("scorers/bad/scorer.md:3:") && has("passingScore"),
        "got: {rendered:#?}"
    );
    assert!(
        has("scorers/bad/scorer.md:5:") && has("nope"),
        "got: {rendered:#?}"
    );
    assert!(
        has("benchmarks/s1/suite.yaml:3:") && has("x-gate-policy"),
        "got: {rendered:#?}"
    );
    assert!(
        has("benchmarks/s1/suite.yaml:5:") && has("missing-scorer"),
        "got: {rendered:#?}"
    );
    assert!(
        has("benchmarks/s1/suite.yaml:7:") && has("missing-task"),
        "got: {rendered:#?}"
    );
    assert!(
        has("tasks/t1.yaml") && has("not listed in suite.yaml"),
        "expected task bijection error, got: {rendered:#?}"
    );
    assert!(
        has("benchmarks/s1/tasks/t1.yaml:5:") && has("unknown-repo"),
        "got: {rendered:#?}"
    );
}

#[test]
fn validates_full_ofs_v0_1_features_automations_runners_webhooks_mcp_and_harness_objects() {
    let tmp = TempDir::new().unwrap();
    write_rel(
        tmp.path(),
        "factory.yaml",
        r#"schemaVersion: "0.1"
name: acme-engineering
description: Full OFS v0.1 showcase factory.
codeForges:
  - github
repositories:
  - owner: acme-eng
    name: storefront
  - owner: acme-eng
    name: payments-api
    deferred: true
secrets:
  - NPM_READ_TOKEN
  - SENTRY_AUTH_TOKEN
mcpServers:
  linear:
    url: https://mcp.linear.app/sse
  sentry:
    command: npx
    args: ["-y", "@sentry/mcp-server"]
    env:
      SENTRY_AUTH_TOKEN: "${SENTRY_AUTH_TOKEN}"
integrations:
  - type: slack
  - type: linear
workerDefaults:
  harness:
    type: claude-code
    model: claude-sonnet-4-6
    reasoningLevel: high
    auth:
      source: environment
  runner: linux-standard
  secrets:
    - NPM_READ_TOKEN
scorerDefaults:
  model: claude-haiku-4-5
  runner: linux-standard
blueprint:
  worker: foreman
  start:
    to: triage
  stages:
    triage:
      worker: foreman
      prompt: Assess scope.
      to:
        - stage: impl_scope
          when: Code change needed.
        - stage: end
          when: Simple question answered.
    impl_scope:
      worker: implementer
      start:
        to: code
      stages:
        code:
          worker: implementer
          prompt: Implement fix.
          to: end
      to: end
"#,
    );
    write_rel(
        tmp.path(),
        "runners/linux-standard.yaml",
        r#"description: Standard Linux sandbox
instanceShape:
  vcpus: 4
  memoryGb: 8
platform:
  os: linux
  arch: x86_64
  linux:
    dockerImage: ubuntu:24.04
"#,
    );
    write_rel(
        tmp.path(),
        "webhooks/sentry-alerts.yaml",
        r#"authMode: signature
signatureScheme: sentry
secretName: SENTRY_WEBHOOK_SECRET
deliveryIdHeader: Sentry-Hook-Resource
enabled: true
"#,
    );
    write_rel(
        tmp.path(),
        "workers/foreman/worker.md",
        r#"---
workerRole: foreman
description: Orchestrates factory tasks.
---
Route work through the blueprint.
"#,
    );
    write_rel(
        tmp.path(),
        "workers/implementer/worker.md",
        r#"---
workerRole: implement
description: Implements changes.
requiredRepos:
  - owner: acme-eng
    name: payments-api
harness:
  reasoningLevel: null
---
Implement cleanly with tests.
"#,
    );
    write_rel(
        tmp.path(),
        "automations/daily-digest/automation.md",
        r#"---
displayName: Daily Sentry Digest
enabled: true
triggers:
  - provider: schedule
    event: cron_fired
    schedule:
      cron: "0 9 * * *"
---
Compile a daily summary of new Sentry issues.
"#,
    );
    write_rel(
        tmp.path(),
        "scorers/code-quality/scorer.md",
        r#"---
name: Code Quality
stages:
  - code
labels:
  - value: approve
    score: 1.0
  - value: block
    score: 0.0
passingScore: 0.8
samplingRate: 100
---
Verify diff quality and passing tests.
"#,
    );
    write_rel(
        tmp.path(),
        "benchmarks/regression/suite.yaml",
        r#"name: Regression Suite
scopeMode: task
correctnessScorer:
  model: claude-haiku-4-5
  runner: linux-standard
configurations:
  - name: sonnet
    workers:
      - worker: implementer
        model: claude-sonnet-4-6
  - name: codex
    workers:
      - worker: implementer
        harness:
          type: codex
          model: gpt-5-codex
tasks:
  - fix-checkout
"#,
    );
    write_rel(
        tmp.path(),
        "benchmarks/regression/tasks/fix-checkout.yaml",
        r#"title: Fix checkout tax rounding
prompt: Fix tax rounding in checkout total calculation.
successCriteria: Rounding matches banker's rounding with unit test coverage.
startingRepoRefs:
  - codeForge: github
    owner: acme-eng
    repo: storefront
    ref: 4b825dc642cb6eb9a060e54bf8d69288fbee4904
"#,
    );

    let report = validate_factory(tmp.path());
    assert!(report.is_ok(), "unexpected errors: {:#?}", report.errors);
    assert_eq!(report.summary.automations, 1);
    assert_eq!(report.summary.runners, 1);
    assert_eq!(report.summary.webhooks, 1);
    assert_eq!(report.summary.stages, 3);

    let factory = load_factory(tmp.path()).unwrap();
    let schedules = factory.schedules().unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0].name, "daily-digest");
    assert!(schedules[0].utc);
    assert_eq!(factory.effective_mcp_servers(None).len(), 2);
}

#[test]
fn enforces_foreman_uniqueness_scorer_thresholds_and_blueprint_reachability() {
    let tmp = TempDir::new().unwrap();
    write_rel(
        tmp.path(),
        "factory.yaml",
        r#"schemaVersion: "0.1"
name: bad-invariants
repositories:
  - owner: acme
    name: app
workerDefaults:
  model: claude-sonnet-4-6
blueprint:
  worker: foreman
  start:
    to: loop_a
  stages:
    loop_a:
      worker: foreman
      prompt: Infinite loop.
      to: loop_a
"#,
    );
    write_rel(
        tmp.path(),
        "workers/foreman/worker.md",
        "---\nworkerRole: foreman\n---\nForeman 1.\n",
    );
    write_rel(
        tmp.path(),
        "workers/foreman2/worker.md",
        "---\nworkerRole: foreman\n---\nForeman 2.\n",
    );
    write_rel(
        tmp.path(),
        "scorers/bad-threshold/scorer.md",
        r#"---
name: All Passing Labels
scopeMode: task
passingScore: 0.5
labels:
  - value: good
    score: 0.8
  - value: great
    score: 1.0
---
Missing a failing label below passingScore.
"#,
    );
    write_rel(
        tmp.path(),
        "webhooks/bad-hook.yaml",
        r#"authMode: signature
secretName: MY_SECRET
deliveryIdHeader: Authorization
"#,
    );

    let report = validate_factory(tmp.path());
    assert!(!report.is_ok());
    let msgs: Vec<String> = report.errors.iter().map(ToString::to_string).collect();
    assert!(
        msgs.iter().any(|m| m.contains("multiple foreman")),
        "expected multiple foreman error: {msgs:#?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("not reachable")),
        "expected unreachable end error: {msgs:#?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("score < passingScore")),
        "expected missing failing label error: {msgs:#?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("signatureScheme")),
        "expected missing signatureScheme error: {msgs:#?}"
    );
    assert!(
        msgs.iter().any(|m| m.contains("credential-bearing header")),
        "expected credential header error: {msgs:#?}"
    );
}

#[test]
fn help_lists_all_cli_subcommands() {
    let output = Command::new(lfactory_bin())
        .arg("--help")
        .output()
        .expect("failed to execute lfactory --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    for cmd in [
        "validate", "server", "api", "gate", "mcp", "hook", "run", "score", "bench", "improve",
    ] {
        assert!(stdout.contains(cmd), "missing subcommand '{cmd}' in help");
    }
}

#[test]
fn x_blueprints_load_and_keep_their_stage_files() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("workers/foreman")).unwrap();
    std::fs::create_dir_all(root.join("stages")).unwrap();
    std::fs::write(
        root.join("workers/foreman/worker.md"),
        "---\nworkerRole: foreman\n---\nForeman.\n",
    )
    .unwrap();
    std::fs::write(root.join("stages/extract.md"), "Extract the SQL.\n").unwrap();
    std::fs::write(
        root.join("factory.yaml"),
        r#"schemaVersion: "0.1"
name: multi
repositories:
  - owner: acme
    name: repo
workerDefaults:
  model: claude-sonnet-4-6
blueprint:
  worker: foreman
  start:
    to: migrate
  stages:
    migrate:
      worker: foreman
      prompt: Migrate.
      to: end
x-blueprints:
  sql:
    worker: foreman
    start:
      to: extract
    stages:
      extract:
        worker: foreman
        prompt:
          file: stages/extract.md
        to: end
"#,
    )
    .unwrap();

    let factory = lfactory::ofs::load_factory(root).expect("factory loads");
    assert_eq!(factory.blueprint_names(), vec!["default", "sql"]);
    let main = factory.blueprint.as_ref().unwrap();
    assert!(main.stages.contains_key("migrate"));
    assert!(
        !main.stages.contains_key("extract"),
        "sql stage file leaked into the main blueprint"
    );
    let sql = factory.with_blueprint(Some("sql")).unwrap();
    assert_eq!(sql.blueprint.unwrap().start.as_deref(), Some("extract"));
    assert!(factory.with_blueprint(Some("nope")).is_err());
}
