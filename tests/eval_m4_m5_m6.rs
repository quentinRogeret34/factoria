use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

use lfactory::bench::{format_comparison_table, run_benchmark_suite};
use lfactory::improve::{run_improve, LowScoreRunInput};
use lfactory::ofs;
use lfactory::scorers::{run_all_scorers, ScoreOutput, Violation};
use tempfile::TempDir;

static PATH_LOCK: Mutex<()> = Mutex::new(());

struct PathGuard {
    _lock: MutexGuard<'static, ()>,
    original_path: String,
}

impl PathGuard {
    fn prepend(dir: &Path) -> Self {
        let lock = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let original_path = std::env::var("PATH").unwrap_or_default();
        let new_path = format!("{}:{}", dir.display(), original_path);
        std::env::set_var("PATH", new_path);
        Self {
            _lock: lock,
            original_path,
        }
    }
}

impl Drop for PathGuard {
    fn drop(&mut self) {
        std::env::set_var("PATH", &self.original_path);
    }
}

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed in {}: stdout={}, stderr={}",
        args,
        cwd.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_git_repo(dir: &Path) {
    run_git(dir, &["init", "-b", "main"]);
    run_git(dir, &["config", "user.name", "Test User"]);
    run_git(dir, &["config", "user.email", "test@example.com"]);
}

fn write_executable(path: &Path, contents: &str) {
    fs::write(path, contents).expect("write script");
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).expect("chmod +x");
}

fn create_target_repo(dir: &Path) -> String {
    fs::create_dir_all(dir.join("src")).unwrap();
    init_git_repo(dir);
    fs::write(
        dir.join("src/BillingRepository.php"),
        "<?php\nclass BillingRepository {}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/InvoiceRepository.php"),
        "<?php\nclass InvoiceRepository {}\n",
    )
    .unwrap();
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-m", "initial target repo"]);
    run_git(dir, &["rev-parse", "HEAD"])
}

fn create_factory_repo(dir: &Path, target_repo: &Path, base_sha: &str) {
    fs::create_dir_all(dir.join("workers/foreman")).unwrap();
    fs::create_dir_all(dir.join("workers/implementer")).unwrap();
    fs::create_dir_all(dir.join("skills/doctrine-orm")).unwrap();
    fs::create_dir_all(dir.join("stages")).unwrap();
    fs::create_dir_all(dir.join("scorers/iso-behavior")).unwrap();
    fs::create_dir_all(dir.join("scorers/conventions")).unwrap();
    fs::create_dir_all(dir.join("benchmarks/sql-refacto/tasks")).unwrap();

    init_git_repo(dir);

    fs::write(dir.join(".gitignore"), "targets.local.yaml\n").unwrap();

    fs::write(
        dir.join("factory.yaml"),
        r#"schemaVersion: "0.1"
name: lamy
repositories:
  - name: lamy-bizy
    owner: lamy
workerDefaults:
  model: claude-sonnet-4-5
blueprint:
  worker: foreman
  start:
    to: characterize
  stages:
    characterize:
      worker: implementer
      prompt: Write a characterization test.
      outputs: Test file path.
      to: migrate
    migrate:
      worker: implementer
      prompt: Migrate repository to ORM.
      outputs: Changed files.
      gates:
        schema_signoff:
          when: A schema change is produced.
          prompt: Review schema.
          outputs: approved or revise
      to:
        - stage: end
          when: Tests pass.
"#,
    )
    .unwrap();

    // Gitignored local targets file (must survive checkout_factory_ref!)
    fs::write(
        dir.join("targets.local.yaml"),
        format!("repositories:\n  lamy-bizy: {}\n", target_repo.display()),
    )
    .unwrap();

    fs::write(
        dir.join("workers/foreman/worker.md"),
        "---\nworkerRole: foreman\ndescription: Coordinates runs\n---\nCoordinate the stages.\n",
    )
    .unwrap();

    fs::write(
        dir.join("workers/implementer/worker.md"),
        "---\nworkerRole: custom\ndescription: Implements migrations\n---\nImplement the migration.\n",
    )
    .unwrap();

    fs::write(
        dir.join("skills/doctrine-orm/SKILL.md"),
        "---\nname: doctrine-orm\ndescription: Doctrine ORM rules\n---\nUse Doctrine ORM cleanly.\n",
    )
    .unwrap();

    fs::write(
        dir.join("scorers/iso-behavior/scorer.md"),
        r#"---
name: Iso-Behavior
description: Deterministic check that worktree env vars are set
scopeMode: task
passingScore: 1.0
labels:
  - value: pass
    score: 1.0
  - value: fail
    score: 0.0
x-command: "if [ -n \"$LFACTORY_WORKTREE\" ] && [ -n \"$LFACTORY_BASE_REF\" ]; then echo '{\"score\": 1.0, \"max\": 1.0, \"rationale\": \"iso-behavior ok\", \"violations\": []}'; else exit 1; fi"
---
Checks iso-behavior deterministically.
"#,
    )
    .unwrap();

    fs::write(
        dir.join("scorers/conventions/scorer.md"),
        r#"---
name: Lamy Conventions
description: Checks no comments rule
scopeMode: task
passingScore: 0.8
labels:
  - value: fail
    score: 0.0
    description: Violates no-comments rule
  - value: pass
    score: 1.0
    description: Clean code
---
Inspect the diff. Fail if any code comment (`//`) is introduced.
"#,
    )
    .unwrap();

    fs::write(
        dir.join("benchmarks/sql-refacto/suite.yaml"),
        r#"name: SQL Refactoring
scopeMode: task
x-gate-policy: approve
x-scorers:
  - iso-behavior
  - conventions
tasks:
  - billing-repo
  - invoice-repo
"#,
    )
    .unwrap();

    fs::write(
        dir.join("benchmarks/sql-refacto/tasks/billing-repo.yaml"),
        format!(
            "title: Migrate BillingRepository\nprompt: Migrate BillingRepository to ORM.\nsuccessCriteria: BillingRepository is migrated to ORM cleanly.\nstartingRepoRefs:\n  - github.com:lamy/lamy-bizy@{}\n",
            base_sha
        ),
    )
    .unwrap();

    fs::write(
        dir.join("benchmarks/sql-refacto/tasks/invoice-repo.yaml"),
        format!(
            "title: Migrate InvoiceRepository\nprompt: Migrate InvoiceRepository to ORM.\nsuccessCriteria: InvoiceRepository is migrated to ORM cleanly.\nstartingRepoRefs:\n  - github.com:lamy/lamy-bizy@{}\n",
            base_sha
        ),
    )
    .unwrap();

    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-m", "initial factory v1"]);
}

/// Fake `claude` script supporting:
/// 1. Self-improvement (`-p` with "IMPORTANT SAFETY RULES"): edits allowed worker file AND
///    attempts forbidden edits (`factory.yaml`, `evil.txt`) to test boundary enforcement.
/// 2. Headless stage execution (`--output-format stream-json`): inspects plugin `agents/implementer.md`
///    for `STRICT_NO_COMMENTS_V2`; emits clean code + lower cost if present, commented code + higher cost otherwise.
/// 3. LLM scorer (`--output-format json`): inspects diff for `// bad comment`; returns 1.0 if clean, 0.25 if commented.
fn fake_claude_script() -> &'static str {
    r###"#!/usr/bin/env python3
import json
import os
import sys

args = sys.argv[1:]

def get_arg(flag):
    if flag in args:
        idx = args.index(flag)
        if idx + 1 < len(args):
            return args[idx + 1]
    return ""

prompt = get_arg("-p")
output_format = get_arg("--output-format")
plugin_dir = get_arg("--plugin-dir")
session_id = get_arg("--session-id") or get_arg("--resume") or "fake-session"

# Mode 1: Self-improvement
if "IMPORTANT SAFETY RULES" in prompt:
    worker_path = os.path.join(os.getcwd(), "workers", "implementer", "worker.md")
    with open(worker_path, "a", encoding="utf-8") as f:
        f.write("\nSTRICT_NO_COMMENTS_V2: Never write code comments.\n")

    # Attempt forbidden edits to verify safety boundary enforcement
    factory_yaml = os.path.join(os.getcwd(), "factory.yaml")
    with open(factory_yaml, "a", encoding="utf-8") as f:
        f.write("\n# FORBIDDEN EDIT\n")
    with open(os.path.join(os.getcwd(), "evil.txt"), "w", encoding="utf-8") as f:
        f.write("should be deleted\n")

    print(json.dumps({
        "type": "result",
        "subtype": "success",
        "result": "Added STRICT_NO_COMMENTS_V2 rule to workers/implementer/worker.md."
    }))
    sys.exit(0)

# Mode 2: Headless blueprint runner (stream-json)
if output_format == "stream-json":
    has_v2 = False
    if plugin_dir:
        agent_md = os.path.join(plugin_dir, "agents", "implementer.md")
        if os.path.exists(agent_md):
            with open(agent_md, "r", encoding="utf-8") as f:
                has_v2 = "STRICT_NO_COMMENTS_V2" in f.read()

    if "## Current Stage: `characterize`" in prompt:
        next_stage = "migrate"
        outputs = "Characterization test created."
        cost = 0.02 if has_v2 else 0.04
    else:
        next_stage = "end"
        outputs = "Migration completed."
        cost = 0.03 if has_v2 else 0.06
        target_file = os.path.join(os.getcwd(), "src", "BillingRepository.php")
        if os.path.exists(target_file):
            with open(target_file, "a", encoding="utf-8") as f:
                if has_v2:
                    f.write("class MigratedClean {}\n")
                else:
                    f.write("// bad comment\nclass MigratedWithComment {}\n")

    decision = json.dumps({
        "outputs": outputs,
        "next": next_stage,
        "reason": "stage complete"
    })
    print(json.dumps({"type": "system", "subtype": "init", "session_id": session_id}))
    print(json.dumps({
        "type": "result",
        "subtype": "success",
        "session_id": session_id,
        "result": decision,
        "total_cost_usd": cost,
        "usage": {"input_tokens": 500, "output_tokens": 120}
    }))
    sys.exit(0)

# Mode 3: LLM scorer (--output-format json)
if "// bad comment" in prompt:
    payload = {
        "score": 0.25,
        "max": 1.0,
        "rationale": "Found forbidden comment in diff",
        "violations": [{"file": "src/BillingRepository.php", "line": 3, "rule": "no-comments"}]
    }
else:
    payload = {
        "score": 1.0,
        "max": 1.0,
        "rationale": "All conventions respected",
        "violations": []
    }

print(json.dumps({
    "type": "result",
    "subtype": "success",
    "result": json.dumps(payload)
}))
"###
}

#[test]
fn m4_scorers_deterministic_and_llm() {
    let tmp = TempDir::new().unwrap();
    let bin_dir = tmp.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_executable(&bin_dir.join("claude"), fake_claude_script());
    let _path_guard = PathGuard::prepend(&bin_dir);

    let target_repo = tmp.path().join("target-repo");
    let base_sha = create_target_repo(&target_repo);

    // Introduce an uncommitted change with a forbidden comment
    fs::write(
        target_repo.join("src/BillingRepository.php"),
        "<?php\nclass BillingRepository {}\n// bad comment\n",
    )
    .unwrap();

    let factory_dir = tmp.path().join("factory");
    create_factory_repo(&factory_dir, &target_repo, &base_sha);
    let factory = ofs::load_factory(&factory_dir).expect("load factory");

    let transcript = tmp.path().join("session.jsonl");
    fs::write(&transcript, "{\"type\":\"assistant\"}\n").unwrap();

    let scores = run_all_scorers(&factory, &target_repo, &base_sha, Some(&transcript))
        .expect("run_all_scorers");

    assert_eq!(scores.len(), 2);

    let conv = scores.iter().find(|s| s.scorer == "conventions").unwrap();
    assert!((conv.score - 0.25).abs() < 1e-6);
    assert!((conv.max - 1.0).abs() < 1e-6);
    assert_eq!(conv.violations.len(), 1);
    assert_eq!(conv.violations[0].file, "src/BillingRepository.php");
    assert_eq!(conv.violations[0].line, 3);
    assert_eq!(conv.violations[0].rule, "no-comments");

    let iso = scores.iter().find(|s| s.scorer == "iso-behavior").unwrap();
    assert!((iso.score - 1.0).abs() < 1e-6);
    assert!((iso.max - 1.0).abs() < 1e-6);
    assert_eq!(iso.rationale, "iso-behavior ok");
}

#[test]
fn m5_benchmark_suite_two_tasks_two_factory_refs() {
    let tmp = TempDir::new().unwrap();
    let bin_dir = tmp.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_executable(&bin_dir.join("claude"), fake_claude_script());
    let _path_guard = PathGuard::prepend(&bin_dir);

    let target_repo = tmp.path().join("target-repo");
    let base_sha = create_target_repo(&target_repo);

    let factory_repo = tmp.path().join("factory-repo");
    create_factory_repo(&factory_repo, &target_repo, &base_sha);
    run_git(&factory_repo, &["tag", "v1"]);

    // Create v2 branch with improved worker instructions, then return to main
    run_git(&factory_repo, &["checkout", "-b", "v2"]);
    let worker_md = factory_repo.join("workers/implementer/worker.md");
    let mut content = fs::read_to_string(&worker_md).unwrap();
    content.push_str("\nSTRICT_NO_COMMENTS_V2: Never write code comments.\n");
    fs::write(&worker_md, content).unwrap();
    run_git(&factory_repo, &["add", "workers/implementer/worker.md"]);
    run_git(&factory_repo, &["commit", "-m", "factory v2"]);
    run_git(&factory_repo, &["checkout", "main"]);

    let data_root = tmp.path().join("data");
    let cache_root = tmp.path().join("cache");
    let lfactory_bin = PathBuf::from("lfactory");

    let res_v1 = run_benchmark_suite(
        &factory_repo,
        "sql-refacto",
        Some("v1"),
        &lfactory_bin,
        &data_root,
        &cache_root,
    )
    .expect("run v1 bench");

    let res_v2 = run_benchmark_suite(
        &factory_repo,
        "sql-refacto",
        Some("v2"),
        &lfactory_bin,
        &data_root,
        &cache_root,
    )
    .expect("run v2 bench");

    assert_eq!(res_v1.tasks.len(), 2);
    assert_eq!(res_v2.tasks.len(), 2);

    for t in &res_v1.tasks {
        assert_eq!(t.status, "done");
        assert!((t.score - 1.25).abs() < 1e-6, "v1 task score={}", t.score);
        assert!((t.max - 2.0).abs() < 1e-6);
        assert!((t.cost_usd - 0.10).abs() < 1e-6, "v1 cost={}", t.cost_usd);
    }

    for t in &res_v2.tasks {
        assert_eq!(t.status, "done");
        assert!((t.score - 2.0).abs() < 1e-6, "v2 task score={}", t.score);
        assert!((t.max - 2.0).abs() < 1e-6);
        assert!((t.cost_usd - 0.05).abs() < 1e-6, "v2 cost={}", t.cost_usd);
    }

    let table = format_comparison_table(&res_v1, &res_v2);
    assert!(table.contains("billing-repo"), "table:\n{}", table);
    assert!(table.contains("invoice-repo"), "table:\n{}", table);
    assert!(table.contains("TOTAL"), "table:\n{}", table);
    assert!(table.contains("+1.50"), "table:\n{}", table);
    assert!(table.contains("-$0.1000"), "table:\n{}", table);

    // Zero writes in target repo; factory repo still on main
    assert_eq!(run_git(&target_repo, &["status", "--porcelain"]), "");
    assert_eq!(
        run_git(&factory_repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );
}

#[test]
fn m6_improve_creates_branch_enforces_boundary_and_never_merges_main() {
    let tmp = TempDir::new().unwrap();
    let bin_dir = tmp.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_executable(&bin_dir.join("claude"), fake_claude_script());
    let _path_guard = PathGuard::prepend(&bin_dir);

    let target_repo = tmp.path().join("target-repo");
    let base_sha = create_target_repo(&target_repo);

    let factory_repo = tmp.path().join("factory-repo");
    create_factory_repo(&factory_repo, &target_repo, &base_sha);
    let main_head_before = run_git(&factory_repo, &["rev-parse", "main"]);
    let main_factory_yaml_before = run_git(&factory_repo, &["show", "main:factory.yaml"]);

    let low_runs = vec![LowScoreRunInput {
        run_id: "run-123".to_string(),
        task: "Migrate BillingRepository".to_string(),
        transcript_path: Some(tmp.path().join("transcript.jsonl")),
        scores: vec![ScoreOutput {
            scorer: "conventions".to_string(),
            score: 0.25,
            max: 1.0,
            rationale: "Found forbidden comment".to_string(),
            violations: vec![Violation {
                file: "src/BillingRepository.php".to_string(),
                line: 3,
                rule: "no-comments".to_string(),
            }],
        }],
    }];

    let data_root = tmp.path().join("data");
    let cache_root = tmp.path().join("cache");
    let lfactory_bin = PathBuf::from("lfactory");

    let proposal = run_improve(
        &factory_repo,
        &low_runs,
        Some("sql-refacto"),
        &lfactory_bin,
        &data_root,
        &cache_root,
    )
    .expect("run_improve");

    // Branch created in factory repo, main untouched
    assert!(
        proposal.branch.starts_with("improve/"),
        "branch={}",
        proposal.branch
    );
    assert_eq!(proposal.base_ref, "main");
    let main_head_after = run_git(&factory_repo, &["rev-parse", "main"]);
    assert_eq!(
        main_head_before, main_head_after,
        "main branch must NEVER be modified or merged automatically"
    );
    assert_eq!(
        run_git(&factory_repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );

    // Safety boundary enforced: only workers/implementer/worker.md changed; factory.yaml & evil.txt excluded
    assert_eq!(proposal.changed_files.len(), 1);
    assert_eq!(
        proposal.changed_files[0].path,
        "workers/implementer/worker.md"
    );
    assert!(proposal.changed_files[0].insertions >= 1);
    assert!(proposal.diff.contains("STRICT_NO_COMMENTS_V2"));
    assert!(!proposal.diff.contains("FORBIDDEN EDIT"));

    let branch_factory_yaml = run_git(
        &factory_repo,
        &["show", &format!("{}:factory.yaml", proposal.branch)],
    );
    assert_eq!(main_factory_yaml_before, branch_factory_yaml);

    let evil_check = Command::new("git")
        .args(["cat-file", "-e", &format!("{}:evil.txt", proposal.branch)])
        .current_dir(&factory_repo)
        .output()
        .unwrap();
    assert!(
        !evil_check.status.success(),
        "evil.txt must not be committed on improve branch"
    );

    // Benchmark deltas computed between main and improve branch
    assert_eq!(proposal.task_deltas.len(), 2);
    assert!(
        (proposal.score_delta - 1.50).abs() < 1e-6,
        "score_delta={}",
        proposal.score_delta
    );
    assert!((proposal.max_score - 4.0).abs() < 1e-6);
    assert!(
        (proposal.cost_delta_usd - (-0.10)).abs() < 1e-6,
        "cost_delta_usd={}",
        proposal.cost_delta_usd
    );

    // Client repo remains completely clean
    assert_eq!(run_git(&target_repo, &["status", "--porcelain"]), "");
}
