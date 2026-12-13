use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

fn lfactory_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_lfactory"))
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("git {:?} failed: {e}", args));
    assert!(
        out.status.success(),
        "git {:?} failed: stderr={}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_git_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "test@local-factory.dev"]);
    git(dir, &["config", "user.name", "Test User"]);
}

fn write_file(path: &Path, content: &str) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, content).unwrap();
}

/// Fake `claude` CLI on `PATH` handling:
/// - `--output-format stream-json`: headless blueprint stage execution
/// - `--output-format json`: LLM scorer judge
/// - `improve` prompt (no `--output-format json` / `stream-json` or edits `skills/`): edits a skill file
fn install_fake_claude(bin_dir: &Path) {
    fs::create_dir_all(bin_dir).unwrap();
    let script_path = bin_dir.join("claude");
    let script = r#"#!/usr/bin/env bash
set -euo pipefail

ARGS="$*"

# Headless blueprint runner (`--output-format stream-json`)
if [[ "$ARGS" == *"stream-json"* ]]; then
  NEXT="end"
  if [[ "$ARGS" == *"Write characterization tests."* ]]; then
    NEXT="migrate"
  elif [[ "$ARGS" == *"Migrate to ORM."* ]]; then
    NEXT="verify"
  elif [[ "$ARGS" == *"Run phpstan and tests."* ]]; then
    NEXT="handoff"
  elif [[ "$ARGS" == *"Summarize without committing."* ]]; then
    NEXT="end"
  fi
  echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Working..."}]}}'
  echo "{\"type\":\"result\",\"subtype\":\"success\",\"total_cost_usd\":0.05,\"usage\":{\"input_tokens\":100,\"output_tokens\":40},\"result\":\"{\\\"outputs\\\": \\\"stage ok\\\", \\\"next\\\": \\\"$NEXT\\\", \\\"reason\\\": \\\"green\\\"}\"}"
  exit 0
fi

# LLM scorer (`--output-format json`)
if [[ "$ARGS" == *"--output-format json"* ]]; then
  echo '{"type":"result","result":"{\"score\": 0.85, \"max\": 1.0, \"rationale\": \"good conventions\", \"violations\": []}"}'
  exit 0
fi

# Self-improvement loop (`claude -p ...` inside factory worktree)
if [[ -f "skills/phpstan-check/SKILL.md" ]]; then
  printf "\nAlways check phpstan baseline count.\n" >> skills/phpstan-check/SKILL.md
fi
echo "Proposed improvement to skills/phpstan-check/SKILL.md"
"#;
    fs::write(&script_path, script).unwrap();
    let mut perms = fs::metadata(&script_path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script_path, perms).unwrap();
}

#[test]
fn e2e_cli_run_score_bench_and_improve_update_snapshots_and_keep_client_repo_clean() {
    let tmp = TempDir::new().unwrap();
    let bin_dir = tmp.path().join("bin");
    install_fake_claude(&bin_dir);
    let path_env = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let data_dir = tmp.path().join("data");
    let cache_dir = tmp.path().join("cache");
    let ui_dir = tmp.path().join("ui");
    let socket = tmp.path().join("lfactory.sock");

    // 1. Create a target client git repository
    let target_repo = tmp.path().join("client-repo");
    init_git_repo(&target_repo);
    write_file(&target_repo.join("README.md"), "# Client Repo\n");
    git(&target_repo, &["add", "."]);
    git(&target_repo, &["commit", "-m", "initial"]);
    let base_sha = git(&target_repo, &["rev-parse", "HEAD"]);

    // 2. Create a factory git repository (modeled on Lamy, pointing to target_repo)
    let factory_repo = tmp.path().join("factory-lamy");
    init_git_repo(&factory_repo);
    write_file(
        &factory_repo.join("factory.yaml"),
        r#"schemaVersion: "0.1"
name: lamy
repositories:
  - owner: lamy
    name: client-repo
workerDefaults:
  model: claude-sonnet-4-5
blueprint:
  worker: foreman
  start:
    to: characterize
  stages:
    characterize:
      worker: implementer
      prompt: Write characterization tests.
      to: migrate
    migrate:
      worker: implementer
      prompt: Migrate to ORM.
      to: verify
    verify:
      worker: implementer
      prompt: Run phpstan and tests.
      to: handoff
    handoff:
      worker: foreman
      prompt: Summarize without committing.
      to: end
"#,
    );
    write_file(
        &factory_repo.join("workers/foreman/worker.md"),
        "---\nworkerRole: foreman\n---\nYou are the foreman.\n",
    );
    write_file(
        &factory_repo.join("workers/implementer/worker.md"),
        "---\nworkerRole: custom\n---\nYou are the implementer.\n",
    );
    write_file(
        &factory_repo.join("skills/phpstan-check/SKILL.md"),
        "---\nname: phpstan-check\n---\nRun phpstan.\n",
    );
    write_file(
        &factory_repo.join("scorers/conventions/scorer.md"),
        "---\nname: conventions\nscopeMode: task\npassingScore: 0.8\nlabels:\n  - value: pass\n    score: 1.0\n  - value: fail\n    score: 0.0\n---\nCheck conventions.\n",
    );
    write_file(
        &factory_repo.join("scorers/iso-behavior/scorer.md"),
        "---\nname: iso-behavior\nscopeMode: task\npassingScore: 1.0\nlabels:\n  - value: pass\n    score: 1.0\n  - value: fail\n    score: 0.0\nx-command: \"echo '{\\\"score\\\": 1, \\\"max\\\": 1, \\\"rationale\\\": \\\"ok\\\", \\\"violations\\\": []}'\"\n---\nCheck tests.\n",
    );
    write_file(
        &factory_repo.join("benchmarks/sql-refacto/suite.yaml"),
        "name: sql-refacto\nscopeMode: task\nx-gate-policy: approve\nx-scorers:\n  - conventions\n  - iso-behavior\ntasks:\n  - billing-repo\n",
    );
    write_file(
        &factory_repo.join("benchmarks/sql-refacto/tasks/billing-repo.yaml"),
        &format!(
            "title: Billing Repo\nprompt: Migrate billing.\nsuccessCriteria: Billing repository migrated with green tests.\nstartingRepoRefs:\n  - github.com:lamy/client-repo@{base_sha}\n"
        ),
    );
    write_file(&factory_repo.join(".gitignore"), "targets.local.yaml\n");
    git(&factory_repo, &["add", "."]);
    git(&factory_repo, &["commit", "-m", "init factory"]);
    let main_head_before = git(&factory_repo, &["rev-parse", "main"]);

    // Write gitignored targets.local.yaml
    write_file(
        &factory_repo.join("targets.local.yaml"),
        &format!("repositories:\n  client-repo: {}\n", target_repo.display()),
    );

    let run_cli = |args: &[&str]| {
        Command::new(lfactory_bin())
            .env("PATH", &path_env)
            .env("LFACTORY_DATA_DIR", &data_dir)
            .env("LFACTORY_CACHE_DIR", &cache_dir)
            .env("LFACTORY_UI_DIR", &ui_dir)
            .env("LFACTORY_SOCKET", &socket)
            .args(args)
            .output()
            .expect("failed to execute lfactory")
    };

    // 3. `lfactory run <factory> "<task>" --mode headless`
    let run_out = run_cli(&[
        "run",
        factory_repo.to_str().unwrap(),
        "Migrate BillingRepository",
        "--mode",
        "headless",
    ]);
    assert!(
        run_out.status.success(),
        "lfactory run failed: stderr={}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_json: Value = serde_json::from_slice(&run_out.stdout).expect("valid run JSON");
    let run_id = run_json["run_id"].as_str().unwrap().to_string();
    assert_eq!(run_json["status"], "done");
    assert_eq!(run_json["stages"], 4);

    // Verify runs.json snapshot exists
    let runs_snap: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("runs.json")).unwrap()).unwrap();
    assert_eq!(runs_snap["runs"][0]["id"], run_id);

    // 4. `lfactory score <run_id>`
    let score_out = run_cli(&["score", &run_id]);
    assert!(
        score_out.status.success(),
        "lfactory score failed: stderr={}",
        String::from_utf8_lossy(&score_out.stderr)
    );
    let score_json: Value = serde_json::from_slice(&score_out.stdout).expect("valid score JSON");
    assert_eq!(score_json.as_array().unwrap().len(), 2);

    let scores_snap: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("scores.json")).unwrap()).unwrap();
    assert_eq!(scores_snap["scores"].as_array().unwrap().len(), 2);

    // 5. `lfactory bench <factory> sql-refacto --ref main`
    let bench_out = run_cli(&[
        "bench",
        factory_repo.to_str().unwrap(),
        "sql-refacto",
        "--ref",
        "main",
    ]);
    assert!(
        bench_out.status.success(),
        "lfactory bench failed: stderr={}",
        String::from_utf8_lossy(&bench_out.stderr)
    );
    let bench_snap: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("bench.json")).unwrap()).unwrap();
    assert_eq!(bench_snap["suites"][0]["suite"], "sql-refacto");

    // 6. `lfactory improve <factory> --suite sql-refacto`
    let improve_out = run_cli(&[
        "improve",
        factory_repo.to_str().unwrap(),
        "--suite",
        "sql-refacto",
    ]);
    assert!(
        improve_out.status.success(),
        "lfactory improve failed: stderr={}",
        String::from_utf8_lossy(&improve_out.stderr)
    );
    let improve_snap: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("improve.json")).unwrap()).unwrap();
    assert_eq!(improve_snap["proposals"].as_array().unwrap().len(), 1);
    let branch = improve_snap["proposals"][0]["branch"].as_str().unwrap();
    assert!(branch.starts_with("improve/"));

    // Human keeps control: main branch HEAD untouched
    let main_head_after = git(&factory_repo, &["rev-parse", "main"]);
    assert_eq!(main_head_before, main_head_after);

    // Hard constraint: zero writes in target client repo
    let client_status = git(&target_repo, &["status", "--porcelain"]);
    assert!(
        client_status.is_empty(),
        "client repo must remain completely clean, got: {client_status}"
    );
}
