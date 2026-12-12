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
    // Unknown key ignored, x-* preserved
    assert!(factory.extensions.contains_key("x-team"));
    assert!(!factory.extensions.contains_key("unknownTopLevelField"));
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
fn plan_section_12_shorthand_validates_cleanly() {
    let tmp = TempDir::new().unwrap();
    write_rel(
        tmp.path(),
        "factory.yaml",
        r#"version: "0.1"
repositories:
  - name: lamy-bizy
defaults:
  model: claude-sonnet-4-5
blueprint:
  worker: foreman
  start:
    to: characterize
  stages:
    characterize:
      worker: implementer
      prompt: Write tests.
      to: end
"#,
    );
    write_rel(
        tmp.path(),
        "workers/foreman/worker.md",
        "You are the foreman.\n",
    );
    write_rel(
        tmp.path(),
        "workers/implementer/worker.md",
        "You are the implementer.\n",
    );

    let report = validate_factory(tmp.path());
    assert!(report.is_ok(), "unexpected errors: {:?}", report.errors);
}

#[test]
fn reports_exact_file_and_line_for_invalid_references_in_factory_yaml() {
    let tmp = TempDir::new().unwrap();
    // Line numbers are carefully counted below:
    //  1: schemaVersion: "0.1"
    //  2: name: broken
    //  3: repositories:
    //  4:   - name: repo-a
    //  5: blueprint:
    //  6:   worker: foreman
    //  7:   start:
    //  8:     to: nonexistent_start
    //  9:   stages:
    // 10:     step_one:
    // 11:       worker: ghost_worker
    // 12:       prompt: Do work.
    // 13:       gates:
    // 14:         bad_gate:
    // 15:           when: always
    // 16:       to:
    // 17:         - stage: missing_next
    // 18:           when: done
    write_rel(
        tmp.path(),
        "factory.yaml",
        "\
schemaVersion: \"0.1\"
name: broken
repositories:
  - name: repo-a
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
        "You are the foreman.\n",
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
        has("factory.yaml:4:") && has("repo-a"),
        "expected missing repo error at factory.yaml:4, got: {rendered:#?}"
    );
    assert!(
        has("factory.yaml:8:") && has("nonexistent_start"),
        "expected unknown start stage at factory.yaml:8, got: {rendered:#?}"
    );
    assert!(
        has("factory.yaml:11:") && has("ghost_worker"),
        "expected unknown worker at factory.yaml:11, got: {rendered:#?}"
    );
    assert!(
        has("factory.yaml:14:") && has("bad_gate"),
        "expected malformed gate at factory.yaml:14, got: {rendered:#?}"
    );
    assert!(
        has("factory.yaml:17:") && has("missing_next"),
        "expected unknown transition target at factory.yaml:17, got: {rendered:#?}"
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
    assert!(stderr.contains("factory.yaml:11:"), "stderr: {stderr}");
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
  - name: app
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
    write_rel(tmp.path(), "workers/foreman/worker.md", "Foreman prompt.\n");
    // Line 1: ---
    // Line 2: name: bad-scorer
    // Line 3: passingScore: 1.5
    // Line 4: workers:
    // Line 5:   - nope
    // Line 6: ---
    // Line 7: Rubric body.
    write_rel(
        tmp.path(),
        "scorers/bad/scorer.md",
        "\
---
name: bad-scorer
passingScore: 1.5
workers:
  - nope
---
Rubric body.
",
    );
    // Line 1: name: suite-1
    // Line 2: x-gate-policy: maybe
    // Line 3: scorers:
    // Line 4:   - missing-scorer
    // Line 5: tasks:
    // Line 6:   - missing-task
    write_rel(
        tmp.path(),
        "benchmarks/s1/suite.yaml",
        "\
name: suite-1
x-gate-policy: maybe
scorers:
  - missing-scorer
tasks:
  - missing-task
",
    );
    // Line 1: repository: unknown-repo
    // Line 2: base_sha: abc
    // Line 3: prompt: Do thing
    write_rel(
        tmp.path(),
        "benchmarks/s1/tasks/t1.yaml",
        "\
repository: unknown-repo
base_sha: abc
prompt: Do thing
",
    );
    // Standalone stage file with invalid transition on line 4
    // Line 1: ---
    // Line 2: worker: foreman
    // Line 3: to:
    // Line 4:   - stage: ghost_stage
    // Line 5: ---
    // Line 6: Extra stage body.
    write_rel(
        tmp.path(),
        "stages/extra.md",
        "\
---
worker: foreman
to:
  - stage: ghost_stage
---
Extra stage body.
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
        has("benchmarks/s1/suite.yaml:2:") && has("x-gate-policy"),
        "got: {rendered:#?}"
    );
    assert!(
        has("benchmarks/s1/suite.yaml:4:") && has("missing-scorer"),
        "got: {rendered:#?}"
    );
    assert!(
        has("benchmarks/s1/suite.yaml:6:") && has("missing-task"),
        "got: {rendered:#?}"
    );
    assert!(
        has("benchmarks/s1/tasks/t1.yaml:1:") && has("unknown-repo"),
        "got: {rendered:#?}"
    );
    assert!(
        has("stages/extra.md:4:") && has("ghost_stage"),
        "got: {rendered:#?}"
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
  - repo
blueprint:
  worker: foreman
  start:
    to: migrate
  stages:
    migrate:
      prompt: Migrate.
      to: end
x-blueprints:
  sql:
    worker: foreman
    start:
      to: extract
    stages:
      extract:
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
