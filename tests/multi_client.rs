use std::fs;
use std::process::Command;

use lfactory::ofs::{discover_factories, load_factory, validate_factory};
use lfactory::runner::AgentHarness;

#[test]
fn x_extends_inherits_template_and_detects_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Shared template under _templates/base
    let tmpl = root.join("_templates/base");
    fs::create_dir_all(tmpl.join("workers/foreman")).unwrap();
    fs::create_dir_all(tmpl.join("workers/implementer")).unwrap();
    fs::create_dir_all(tmpl.join("skills/git-hygiene")).unwrap();
    fs::write(
        tmpl.join("factory.yaml"),
        r#"schemaVersion: "0.1"
name: base-template
repositories: []
workerDefaults:
  harness:
    type: claude-code
    model: claude-sonnet-4-5
  x-budget-usd: 4.5
x-branch:
  kinds: [feat, fix, refacto]
blueprint:
  worker: foreman
  start:
    to: work
  stages:
    work:
      worker: implementer
      prompt: Do the work.
      outputs: Diff and tests.
      to: end
"#,
    )
    .unwrap();
    fs::write(
        tmpl.join("workers/foreman/worker.md"),
        "---\nworkerRole: foreman\n---\nLead the run.\n",
    )
    .unwrap();
    fs::write(
        tmpl.join("workers/implementer/worker.md"),
        "---\nworkerRole: implement\n---\nImplement changes.\n",
    )
    .unwrap();
    fs::write(
        tmpl.join("skills/git-hygiene/SKILL.md"),
        "---\nname: git-hygiene\ndescription: Keep commits clean\n---\nNever force push.\n",
    )
    .unwrap();

    // Child client factory extending _templates/base
    let client_proj = root.join("acme/api");
    fs::create_dir_all(&client_proj).unwrap();
    fs::write(
        client_proj.join("factory.yaml"),
        r#"schemaVersion: "0.1"
name: acme-api
x-client: acme
x-profile: acme-prod
x-extends: ../../_templates/base
repositories:
  - owner: acme
    name: api
    x-default-branch: develop
  - owner: acme
    name: worker
    x-default-branch: main
"#,
    )
    .unwrap();
    fs::write(
        client_proj.join("targets.local.yaml"),
        "repositories:\n  api: /tmp/acme-api\n  worker: /tmp/acme-worker\n",
    )
    .unwrap();

    let factory =
        load_factory(&client_proj).expect("child factory inheriting template should validate");
    assert_eq!(factory.client(), Some("acme"));
    assert_eq!(factory.default_profile(), Some("acme-prod"));
    assert_eq!(factory.budget_usd(), Some(4.5));
    assert_eq!(factory.branch_kinds(), vec!["feat", "fix", "refacto"]);
    assert!(factory.skills.contains_key("git-hygiene"));
    assert!(factory.skills["git-hygiene"].source_file.is_absolute());
    assert!(factory.workers.contains_key("implementer"));
    assert!(factory.blueprint.is_some());
    assert_eq!(factory.repo_names(), vec!["api", "worker"]);
    assert_eq!(factory.repo_default_branch(Some("api")), Some("develop"));
    assert_eq!(factory.repo_default_branch(Some("worker")), Some("main"));
    assert_eq!(
        AgentHarness::resolve(&factory, None, None),
        AgentHarness::ClaudeCode
    );
    assert_eq!(
        AgentHarness::resolve(&factory, None, Some("claude")),
        AgentHarness::ClaudeCode
    );
    assert_eq!(
        AgentHarness::resolve(&factory, None, Some("agy")),
        AgentHarness::Antigravity
    );

    // Discovery skips `_templates` and finds `acme/api`
    let discovered = discover_factories(root);
    assert_eq!(discovered.len(), 1);
    assert!(discovered[0].ends_with("acme/api"));

    // Cycle detection
    let cyc_a = root.join("cyc-a");
    let cyc_b = root.join("cyc-b");
    fs::create_dir_all(&cyc_a).unwrap();
    fs::create_dir_all(&cyc_b).unwrap();
    fs::write(
        cyc_a.join("factory.yaml"),
        "schemaVersion: \"0.1\"\nname: a\nx-extends: ../cyc-b\n",
    )
    .unwrap();
    fs::write(
        cyc_b.join("factory.yaml"),
        "schemaVersion: \"0.1\"\nname: b\nx-extends: ../cyc-a\n",
    )
    .unwrap();
    let report = validate_factory(&cyc_a);
    assert!(!report.is_ok());
    assert!(report
        .errors
        .iter()
        .any(|e| e.message.contains("cyclic x-extends")));
}

#[test]
fn cli_init_sync_report_and_gc_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let cache_dir = dir.path().join("cache");
    let runtime_dir = dir.path().join("runtime");
    let workspace = dir.path().join("factories");
    let proj_dir = workspace.join("globex/billing");

    let bin = env!("CARGO_BIN_EXE_lfactory");
    let run_cli = |args: &[&str]| {
        Command::new(bin)
            .args(args)
            .env("LFACTORY_DATA_DIR", &data_dir)
            .env("LFACTORY_CACHE_DIR", &cache_dir)
            .env("LFACTORY_RUNTIME_DIR", &runtime_dir)
            .output()
            .expect("spawn lfactory")
    };

    let init_out = run_cli(&[
        "init",
        proj_dir.to_str().unwrap(),
        "--client",
        "globex",
        "--repo",
        "billing=/tmp/globex-billing",
        "--budget",
        "3.5",
    ]);
    assert!(
        init_out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&init_out.stderr)
    );
    assert!(proj_dir.join("factory.yaml").is_file());
    assert!(proj_dir.join("targets.local.yaml").is_file());

    let sync_out = run_cli(&["sync", workspace.to_str().unwrap()]);
    assert!(
        sync_out.status.success(),
        "sync failed: {}",
        String::from_utf8_lossy(&sync_out.stderr)
    );
    let sync_json: serde_json::Value = serde_json::from_slice(&sync_out.stdout).unwrap();
    assert_eq!(sync_json["registered"].as_u64(), Some(1));

    let report_out = run_cli(&["report", "--format", "json"]);
    assert!(report_out.status.success());

    let gc_out = run_cli(&["gc", "--days", "0", "--dry-run"]);
    assert!(gc_out.status.success());
    let gc_json: serde_json::Value = serde_json::from_slice(&gc_out.stdout).unwrap();
    assert_eq!(gc_json["dry_run"].as_bool(), Some(true));
}
