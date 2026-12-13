use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use lfactory::daemon::{serve_until, DaemonConfig};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::oneshot;

fn lfactory_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_lfactory"))
}

fn fixture_lamy() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lamy")
}

// Ten seconds: a loaded CI runner can take more than two to bind the socket.
async fn wait_for_socket(socket: &Path) {
    for _ in 0..500 {
        if socket.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("daemon socket {} did not appear", socket.display());
}

fn run_api(socket: &Path, method: &str, params: Value) -> Value {
    let output = Command::new(lfactory_bin())
        .env("LFACTORY_SOCKET", socket)
        .args(["api", method, &params.to_string()])
        .output()
        .expect("failed to run lfactory api");
    assert!(
        output.status.success(),
        "lfactory api {method} failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).expect("valid JSON response");
    assert_eq!(parsed["ok"], Value::Bool(true), "rpc error: {parsed}");
    parsed["result"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_writes_all_snapshots_and_persists_state_across_restart() {
    let tmp = TempDir::new().unwrap();
    let socket = tmp.path().join("lfactory.sock");
    let data_dir = tmp.path().join("data");
    let ui_dir = tmp.path().join("ui");

    // 1. Start daemon #1
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let cfg1 = DaemonConfig {
        socket_path: socket.clone(),
        data_dir: data_dir.clone(),
        ui_dir: ui_dir.clone(),
    };
    let handle1 = tokio::spawn(async move { serve_until(cfg1, shutdown_rx).await.unwrap() });
    wait_for_socket(&socket).await;

    // Register Lamy fixture
    let factory = run_api(
        &socket,
        "factory.register",
        json!({ "path": fixture_lamy().to_str().unwrap(), "git_ref": "main" }),
    );
    assert_eq!(factory["name"], "lamy");

    // Create a run + score + bench + improve proposal
    let run = run_api(
        &socket,
        "run.create",
        json!({
            "factory": "lamy",
            "task": "Migrate BillingRepository",
            "mode": "interactive",
            "branch": "lamy/migrate-billing"
        }),
    );
    let run_id = run["id"].as_str().unwrap().to_string();

    run_api(
        &socket,
        "score.record",
        json!({
            "run_id": run_id,
            "scorer": "conventions",
            "score": 0.9,
            "max": 1.0,
            "rationale": "Clean diff",
            "violations": [{ "file": "src/Billing.php", "line": 42, "rule": "no-comments" }]
        }),
    );
    run_api(
        &socket,
        "bench.record",
        json!({
            "factory_name": "lamy",
            "suite": "sql-refacto",
            "task": "billing-repo",
            "factory_ref": "main",
            "run_id": run_id,
            "score": 0.9,
            "max": 1.0,
            "cost_usd": 0.42
        }),
    );
    run_api(
        &socket,
        "improve.record",
        json!({
            "factory_name": "lamy",
            "branch": "improve/2026-12-11",
            "base_ref": "main",
            "summary": "Clarified Doctrine ORM skill",
            "changed_files": [{ "path": "skills/phpstan-check/SKILL.md", "insertions": 4, "deletions": 1 }],
            "score_delta": 0.1,
            "max_score": 1.0,
            "cost_delta_usd": -0.05
        }),
    );

    // Verify all 7 snapshot files + run-<id>.json exist and match contract #6
    for name in [
        "factories.json",
        "runs.json",
        "gates.json",
        "scores.json",
        "bench.json",
        "improve.json",
    ] {
        let p = ui_dir.join(name);
        assert!(p.is_file(), "expected snapshot {}", p.display());
    }
    let run_detail_path = ui_dir.join(format!("run-{run_id}.json"));
    assert!(run_detail_path.is_file());

    let factories_json: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("factories.json")).unwrap()).unwrap();
    assert_eq!(factories_json["factories"][0]["name"], "lamy");
    let stages = factories_json["factories"][0]["blueprint"]["stages"]
        .as_array()
        .unwrap();
    assert_eq!(stages.len(), 4);
    // Verify transitions use `{ to, when }` per #6 contract
    let migrate = stages.iter().find(|s| s["name"] == "migrate").unwrap();
    assert_eq!(migrate["transitions"][0]["to"], "verify");
    assert!(migrate["gates"].as_array().unwrap().len() == 1);

    let runs_json: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("runs.json")).unwrap()).unwrap();
    assert_eq!(runs_json["runs"][0]["id"], run_id);
    assert_eq!(runs_json["runs"][0]["last_score"]["score"], 0.9);
    assert_eq!(runs_json["runs"][0]["branch"], "lamy/migrate-billing");

    let bench_json: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("bench.json")).unwrap()).unwrap();
    assert_eq!(bench_json["suites"][0]["suite"], "sql-refacto");
    assert_eq!(
        bench_json["suites"][0]["tasks"][0]["results"]["main"]["cost_usd"],
        0.42
    );

    let improve_json: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("improve.json")).unwrap()).unwrap();
    assert_eq!(improve_json["proposals"][0]["branch"], "improve/2026-12-11");

    // 2. Stop daemon #1
    let _ = shutdown_tx.send(());
    handle1.await.unwrap();

    // 3. Restart daemon #2 on the SAME SQLite DB
    let (shutdown_tx2, shutdown_rx2) = oneshot::channel();
    let cfg2 = DaemonConfig {
        socket_path: socket.clone(),
        data_dir: data_dir.clone(),
        ui_dir: ui_dir.clone(),
    };
    let handle2 = tokio::spawn(async move { serve_until(cfg2, shutdown_rx2).await.unwrap() });
    wait_for_socket(&socket).await;

    let factories_after = run_api(&socket, "factory.list", json!({}));
    assert_eq!(factories_after.as_array().unwrap().len(), 1);
    assert_eq!(factories_after[0]["name"], "lamy");

    let runs_after = run_api(&socket, "run.list", json!({}));
    assert_eq!(runs_after.as_array().unwrap().len(), 1);
    assert_eq!(runs_after[0]["id"], run_id);

    let _ = shutdown_tx2.send(());
    handle2.await.unwrap();
}
