use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use lfactory::ofs::load_factory;
use lfactory::runner::{
    build_claude_args, create_worktree, generate_run_config, prepare_interactive_command,
    remove_worktree, run_branch, run_headless, slugify_branch, GatePolicy,
};
use serde_json::Value;
use tempfile::TempDir;

/// Tests that mutate `PATH` must serialize so fake binaries don't leak across threads.
static PATH_LOCK: Mutex<()> = Mutex::new(());

fn fixture_lamy_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("lamy")
}

fn init_temp_git_repo() -> (TempDir, PathBuf) {
    let tmp = TempDir::new().expect("create tempdir");
    let repo = tmp.path().join("client-repo");
    fs::create_dir_all(&repo).expect("create repo dir");

    run_git(&repo, &["init", "-b", "main"]);
    run_git(&repo, &["config", "user.email", "test@example.com"]);
    run_git(&repo, &["config", "user.name", "Test User"]);

    fs::write(repo.join("README.md"), "# Client Repo\n").expect("write README");
    run_git(&repo, &["add", "README.md"]);
    run_git(&repo, &["commit", "-m", "initial commit"]);

    (tmp, repo)
}

fn run_git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).expect("write script");
    let mut perms = fs::metadata(path).expect("metadata").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).expect("chmod +x");
}

struct PathGuard {
    original: Option<std::ffi::OsString>,
}

impl PathGuard {
    fn prepend(dir: &Path) -> Self {
        let original = std::env::var_os("PATH");
        let new_val = match &original {
            Some(orig) => format!("{}:{}", dir.display(), orig.to_string_lossy()),
            None => dir.display().to_string(),
        };
        std::env::set_var("PATH", new_val);
        Self { original }
    }
}

impl Drop for PathGuard {
    fn drop(&mut self) {
        match &self.original {
            Some(orig) => std::env::set_var("PATH", orig),
            None => std::env::remove_var("PATH"),
        }
    }
}

#[test]
fn m2_worktree_config_plugin_and_interactive_launch_zero_client_writes() {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let factory = load_factory(&fixture_lamy_dir()).expect("load lamy fixture");
    let (_repo_tmp, repo_path) = init_temp_git_repo();
    let work_tmp = TempDir::new().expect("create work tempdir");

    let worktree_dir = work_tmp
        .path()
        .join("worktrees")
        .join("lamy")
        .join("run-42");
    let cache_root = work_tmp.path().join("cache");

    let branch = format!("lfactory/{}", slugify_branch("Migrate billing SQL to ORM"));
    let wt = create_worktree(&repo_path, &worktree_dir, &branch, None).expect("create worktree");
    assert_eq!(wt.path, worktree_dir);
    assert_eq!(wt.branch, branch);
    assert_eq!(wt.base_sha.len(), 40);
    assert!(worktree_dir.join("README.md").is_file());

    // Generate run config (plugin, mcp.json, settings.json, system-prompt.md)
    let lfactory_bin = Path::new("/usr/local/bin/lfactory");
    let session_id = "11111111-2222-4333-8444-555555555555";
    let mut cfg = generate_run_config(&factory, "run-42", session_id, lfactory_bin, &cache_root)
        .expect("generate_run_config");

    // Verify plugin layout
    let plugin_json_path = cfg.plugin_dir.join(".claude-plugin").join("plugin.json");
    assert!(plugin_json_path.is_file());
    let plugin_json: Value =
        serde_json::from_str(&fs::read_to_string(&plugin_json_path).unwrap()).unwrap();
    assert_eq!(plugin_json["name"], "lfactory-lamy");

    // Verify both factory-level and worker-level skills were copied
    assert!(cfg
        .plugin_dir
        .join("skills")
        .join("phpstan-check")
        .join("SKILL.md")
        .is_file());
    assert!(cfg
        .plugin_dir
        .join("skills")
        .join("doctrine-orm")
        .join("SKILL.md")
        .is_file());

    // Verify non-foreman worker agent exists, foreman does NOT
    let impl_agent = cfg.plugin_dir.join("agents").join("implementer.md");
    assert!(impl_agent.is_file());
    assert!(!cfg.plugin_dir.join("agents").join("foreman.md").exists());
    let impl_content = fs::read_to_string(&impl_agent).unwrap();
    assert!(impl_content.contains("workerRole: custom"));
    assert!(impl_content.contains("You are the implementer for the Lamy factory."));

    // Verify mcp.json
    let mcp_json: Value =
        serde_json::from_str(&fs::read_to_string(&cfg.mcp_config).unwrap()).unwrap();
    assert_eq!(mcp_json["mcpServers"]["lfactory"]["type"], "stdio");
    assert_eq!(
        mcp_json["mcpServers"]["lfactory"]["command"],
        "/usr/local/bin/lfactory"
    );
    assert_eq!(
        mcp_json["mcpServers"]["lfactory"]["args"],
        serde_json::json!(["mcp", "--run", "run-42"])
    );
    assert_eq!(mcp_json["mcpServers"]["lfactory"]["timeout"], 3600000);

    // Verify settings.json
    let settings_json: Value =
        serde_json::from_str(&fs::read_to_string(&cfg.settings_file).unwrap()).unwrap();
    assert_eq!(settings_json["env"]["MCP_TOOL_TIMEOUT"], "3600000");
    assert_eq!(settings_json["env"]["MCP_TIMEOUT"], "30000");
    for ev in ["PostToolUse", "Stop", "SubagentStop", "Notification"] {
        assert!(
            settings_json["hooks"].get(ev).is_some(),
            "missing hook {ev}"
        );
    }

    // Verify system-prompt.md
    let sys_prompt = fs::read_to_string(&cfg.system_prompt_file).unwrap();
    assert!(sys_prompt.contains("You are the foreman for the Lamy factory."));
    assert!(sys_prompt.contains("characterize"));
    assert!(sys_prompt.contains("schema_signoff"));
    assert!(sys_prompt.contains("factory_enter_stage"));
    assert!(sys_prompt.contains("factory_request_gate"));

    // Verify build_claude_args includes expected flags
    let args = build_claude_args(&factory, session_id, &cfg, None);
    assert!(args.contains(&"--session-id".to_string()));
    assert!(args.contains(&"--plugin-dir".to_string()));
    assert!(args.contains(&"--mcp-config".to_string()));
    assert!(args.contains(&"--settings".to_string()));
    assert!(args.contains(&"--append-system-prompt-file".to_string()));
    assert!(args.contains(&"--model".to_string()));
    assert!(args.contains(&"claude-sonnet-4-5".to_string()));

    // Validate generated plugin with real `claude plugin validate` if installed
    if let Ok(out) = Command::new("claude")
        .args(["plugin", "validate"])
        .arg(&cfg.plugin_dir)
        .output()
    {
        assert!(
            out.status.success(),
            "claude plugin validate failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Interactive command preparation (standalone, zero external terminal wrapper)
    let cmd = prepare_interactive_command(
        &factory,
        "run-42",
        session_id,
        "Migrate billing repo",
        &worktree_dir,
        &cfg,
    );
    assert!(
        cmd.program == "claude" || cmd.program.ends_with("/claude"),
        "{}",
        cmd.program
    );
    assert_eq!(cmd.cwd, worktree_dir);
    assert!(cmd.args.contains(&"--session-id".to_string()));
    assert!(cmd.args.contains(&session_id.to_string()));
    assert!(cmd.args.contains(&"--plugin-dir".to_string()));
    assert!(cmd.args.contains(&"--mcp-config".to_string()));
    assert!(cmd.args.contains(&"--settings".to_string()));
    assert!(cmd
        .args
        .contains(&"--append-system-prompt-file".to_string()));
    assert_eq!(
        cmd.args.last().map(String::as_str),
        Some("Migrate billing repo")
    );
    assert!(cmd.display_command.contains("cd "));
    assert!(cmd.display_command.contains("claude "));
    assert!(cmd.display_command.contains("--plugin-dir"));
    assert!(cmd.display_command.contains("Migrate billing repo"));
    assert!(cmd.env.is_empty());

    // Other agent CLIs get the factory system prompt, the lfactory MCP server and the profile model.
    cfg.model = Some("test-model".to_string());
    let launch = |cfg: &lfactory::runner::GeneratedConfig, harness: &str| {
        let mut cfg = cfg.clone();
        cfg.env = vec![("LFACTORY_HARNESS".to_string(), harness.to_string())];
        prepare_interactive_command(
            &factory,
            "run-42",
            session_id,
            "Migrate billing repo",
            &worktree_dir,
            &cfg,
        )
    };

    let codex = launch(&cfg, "codex");
    assert!(codex.program.ends_with("codex"), "{}", codex.program);
    assert!(codex
        .args
        .iter()
        .any(|a| a.starts_with("developer_instructions=") && a.contains("Lamy")));
    assert!(codex
        .args
        .contains(&r#"mcp_servers.lfactory.command="/usr/local/bin/lfactory""#.to_string()));
    assert!(codex
        .args
        .contains(&r#"mcp_servers.lfactory.args=["mcp","--run","run-42"]"#.to_string()));
    assert!(codex
        .args
        .windows(2)
        .any(|w| w[0] == "-m" && w[1] == "test-model"));
    assert_eq!(
        codex.args.last().map(String::as_str),
        Some("Migrate billing repo")
    );

    let gemini = launch(&cfg, "gemini");
    assert_eq!(gemini.args[0], "-i");
    assert!(gemini.args[1].contains("You are the foreman for the Lamy factory."));
    assert!(gemini.args[1].ends_with("Migrate billing repo"));
    assert!(gemini.args.contains(&"--skip-trust".to_string()));
    let (key, path) = &gemini.env[0];
    assert_eq!(key, "GEMINI_CLI_SYSTEM_SETTINGS_PATH");
    let gemini_settings: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        gemini_settings["mcpServers"]["lfactory"]["command"],
        "/usr/local/bin/lfactory"
    );
    assert_eq!(gemini_settings["mcpServers"]["lfactory"]["trust"], true);

    let opencode = launch(&cfg, "opencode");
    assert_eq!(
        &opencode.args[..2],
        &["--standalone".to_string(), "--prompt".to_string()]
    );
    let (key, content) = &opencode.env[0];
    assert_eq!(key, "OPENCODE_CONFIG_CONTENT");
    let content: Value = serde_json::from_str(content).unwrap();
    assert_eq!(
        content["mcp"]["lfactory"]["command"],
        serde_json::json!(["/usr/local/bin/lfactory", "mcp", "--run", "run-42"])
    );
    assert_eq!(content["model"], "test-model");

    // HARD CONSTRAINT: zero writes in the target client repo!
    let status_out = run_git(&repo_path, &["status", "--porcelain"]);
    assert!(
        status_out.trim().is_empty(),
        "target repo must have zero writes, got: {status_out}"
    );
    assert!(!repo_path.join(".claude").exists());
    assert!(!repo_path.join("CLAUDE.md").exists());

    // Clean up worktree and confirm target repo is still completely clean
    remove_worktree(&repo_path, &worktree_dir).expect("remove_worktree");
    assert!(!worktree_dir.exists());
    assert!(run_git(&repo_path, &["status", "--porcelain"])
        .trim()
        .is_empty());
}

#[test]
fn m5_headless_runner_walks_lamy_blueprint_and_respects_gate_policy() {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let factory = load_factory(&fixture_lamy_dir()).expect("load lamy fixture");
    let (_repo_tmp, repo_path) = init_temp_git_repo();
    let work_tmp = TempDir::new().expect("create work tempdir");

    let worktree_dir = work_tmp.path().join("wt-headless");
    let cache_root = work_tmp.path().join("cache");
    let fake_bin_dir = work_tmp.path().join("bin");
    fs::create_dir_all(&fake_bin_dir).unwrap();

    create_worktree(&repo_path, &worktree_dir, "lfactory/headless-test", None)
        .expect("create worktree");
    let cfg = generate_run_config(
        &factory,
        "run-headless",
        "aaaa1111-bbbb-4ccc-8ddd-eeeeeeeeeeee",
        Path::new("/usr/local/bin/lfactory"),
        &cache_root,
    )
    .expect("generate_run_config");

    // Fake `claude` script that inspects the stage name in the `-p` prompt,
    // logs invoked flags, and emits realistic stream-json for Lamy's 4 stages:
    // characterize -> migrate -> verify -> handoff -> end
    let calls_log = work_tmp.path().join("claude-calls.log");
    let fake_claude = fake_bin_dir.join("claude");
    write_executable(
        &fake_claude,
        &format!(
            r#"#!/bin/sh
LOG="{}"
PROMPT=""
SESSION_MODE=""
SESSION_VAL=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -p) PROMPT="$2"; shift 2 ;;
    --session-id) SESSION_MODE="session-id"; SESSION_VAL="$2"; shift 2 ;;
    --resume) SESSION_MODE="resume"; SESSION_VAL="$2"; shift 2 ;;
    *) shift ;;
  esac
done

STAGE="unknown"
case "$PROMPT" in
  *"Stage: characterize"*) STAGE="characterize"; NEXT="migrate"; OUT="Added characterization test" ;;
  *"Stage: migrate"*) STAGE="migrate"; NEXT="verify"; OUT="Migrated repository to ORM" ;;
  *"Stage: verify"*) STAGE="verify"; NEXT="handoff"; OUT="PHPStan and tests green" ;;
  *"Stage: handoff"*) STAGE="handoff"; NEXT="end"; OUT="Summary ready" ;;
esac

echo "$STAGE|$SESSION_MODE|$SESSION_VAL" >> "$LOG"

printf '{{"type":"system","subtype":"init","session_id":"%s"}}\n' "$SESSION_VAL"
printf '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Completed %s"}}],"usage":{{"input_tokens":100,"output_tokens":40}}}}}}\n' "$STAGE"
printf '{{"type":"result","subtype":"success","is_error":false,"session_id":"%s","result":"{{\\"outputs\\":\\"%s\\",\\"next\\":\\"%s\\",\\"reason\\":\\"stage ok\\"}}","total_cost_usd":0.025,"usage":{{"input_tokens":100,"output_tokens":40}}}}\n' "$SESSION_VAL" "$OUT" "$NEXT"
"#,
            calls_log.display()
        ),
    );

    let _path = PathGuard::prepend(&fake_bin_dir);

    // 1. GatePolicy::Approve walks all 4 stages to `done`
    let res = run_headless(
        &factory,
        "run-headless",
        "aaaa1111-bbbb-4ccc-8ddd-eeeeeeeeeeee",
        "Migrate BillingRepository to Doctrine ORM",
        &worktree_dir,
        &cfg,
        GatePolicy::Approve,
    )
    .expect("run_headless approve");

    assert_eq!(res.status, "done");
    assert_eq!(res.stage_events.len(), 4);
    let stages: Vec<&str> = res.stage_events.iter().map(|e| e.stage.as_str()).collect();
    assert_eq!(stages, vec!["characterize", "migrate", "verify", "handoff"]);
    assert_eq!(res.stage_events[3].next_stage, "end");
    assert!((res.cost_usd - 0.10).abs() < 1e-6);
    assert_eq!(res.tokens_in, 400);
    assert_eq!(res.tokens_out, 160);

    // Verify session reuse for same worker (`implementer`: characterize, migrate, verify)
    // and fresh session when worker switches to `foreman` on `handoff`
    let log_lines: Vec<String> = fs::read_to_string(&calls_log)
        .unwrap()
        .lines()
        .map(ToString::to_string)
        .collect();
    assert_eq!(log_lines.len(), 4);
    assert!(
        log_lines[0].starts_with("characterize|session-id|aaaa1111-bbbb-4ccc-8ddd-eeeeeeeeeeee")
    );
    assert!(log_lines[1].starts_with("migrate|resume|aaaa1111-bbbb-4ccc-8ddd-eeeeeeeeeeee"));
    assert!(log_lines[2].starts_with("verify|resume|aaaa1111-bbbb-4ccc-8ddd-eeeeeeeeeeee"));
    assert!(log_lines[3].starts_with("handoff|session-id|"));
    assert!(!log_lines[3].ends_with("aaaa1111-bbbb-4ccc-8ddd-eeeeeeeeeeee"));

    // 2. GatePolicy::Fail stops and marks run failed at `migrate` (which defines `schema_signoff` gate)
    let fail_res = run_headless(
        &factory,
        "run-headless-fail",
        "bbbb1111-cccc-4ddd-8eee-ffffffffffff",
        "Migrate BillingRepository to Doctrine ORM",
        &worktree_dir,
        &cfg,
        GatePolicy::Fail,
    )
    .expect("run_headless fail policy");

    assert_eq!(fail_res.status, "failed");
    assert_eq!(fail_res.stage_events.len(), 2);
    assert_eq!(fail_res.stage_events[0].stage, "characterize");
    assert_eq!(fail_res.stage_events[1].stage, "migrate");

    // Client repo remains completely clean
    assert!(run_git(&repo_path, &["status", "--porcelain"])
        .trim()
        .is_empty());

    remove_worktree(&repo_path, &worktree_dir).expect("remove_worktree");
}

#[test]
fn m5_headless_runner_rejects_invalid_transition() {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let factory = load_factory(&fixture_lamy_dir()).expect("load lamy fixture");
    let (_repo_tmp, repo_path) = init_temp_git_repo();
    let work_tmp = TempDir::new().expect("create work tempdir");

    let worktree_dir = work_tmp.path().join("wt-invalid");
    let cache_root = work_tmp.path().join("cache");
    let fake_bin_dir = work_tmp.path().join("bin");
    fs::create_dir_all(&fake_bin_dir).unwrap();

    create_worktree(&repo_path, &worktree_dir, "lfactory/invalid-tr", None)
        .expect("create worktree");
    let cfg = generate_run_config(
        &factory,
        "run-invalid",
        "cccc1111-dddd-4eee-8fff-000000000000",
        Path::new("/usr/local/bin/lfactory"),
        &cache_root,
    )
    .expect("generate_run_config");

    let fake_claude = fake_bin_dir.join("claude");
    write_executable(
        &fake_claude,
        r#"#!/bin/sh
printf '{"type":"result","subtype":"success","is_error":false,"session_id":"s1","result":"{\\"outputs\\":\\"bad\\",\\"next\\":\\"handoff\\",\\"reason\\":\\"skip\\"}","total_cost_usd":0.01,"usage":{"input_tokens":10,"output_tokens":5}}\n'
"#,
    );

    let _path = PathGuard::prepend(&fake_bin_dir);
    let err = run_headless(
        &factory,
        "run-invalid",
        "cccc1111-dddd-4eee-8fff-000000000000",
        "Bad transition test",
        &worktree_dir,
        &cfg,
        GatePolicy::Approve,
    )
    .expect_err("invalid transition characterize -> handoff should fail");

    let msg = format!("{err:#}");
    assert!(
        msg.contains("invalid transition"),
        "unexpected error: {msg}"
    );
    assert!(
        msg.contains("migrate"),
        "should list allowed stage 'migrate': {msg}"
    );

    remove_worktree(&repo_path, &worktree_dir).expect("remove_worktree");
}

#[test]
fn run_branch_uses_prefix_and_default_branch() {
    let (_tmp, repo) = init_temp_git_repo();
    run_git(&repo, &["branch", "staging"]);
    let mut factory = load_factory(&fixture_lamy_dir()).expect("load fixture");
    factory.repositories[0].extensions.insert(
        "x-default-branch".to_string(),
        serde_yaml::Value::String("staging".to_string()),
    );
    let run_id = "abcdef12-0000";

    let (branch, base) = run_branch(&factory, &repo, "Migrate City!", run_id, None, "feat", None);
    assert_eq!(branch, "feat/migrate-city");
    assert_eq!(base.as_deref(), Some("staging"));

    let (_, base) = run_branch(
        &factory,
        &repo,
        "Migrate City",
        run_id,
        Some("main"),
        "feat",
        None,
    );
    assert_eq!(base.as_deref(), Some("main"));

    let (branch, _) = run_branch(
        &factory,
        &repo,
        "ignored",
        run_id,
        None,
        "fix",
        Some("fix/Tri SAP"),
    );
    assert_eq!(branch, "fix/tri-sap");
    run_git(&repo, &["branch", "chore/migrate-city"]);
    let (branch, _) = run_branch(&factory, &repo, "Migrate City", run_id, None, "chore", None);
    assert_eq!(branch, "chore/migrate-city-abcdef12");
}
